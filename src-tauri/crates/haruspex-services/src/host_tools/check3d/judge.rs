//! The 3D models job's judge (`judgeModel`) with no window: the core's
//! [`ModelJudge`], on the page `check_3d` runs on.
//!
//! The page (`static/helpers/check3d-runner.js`) has `window.__hxJudgeModel`
//! beside `__hxCheck3d`. It builds the model with Three.js as `check_3d`
//! does, checks it and holds it against its spec entry, and gives back the
//! verdict with the GLB in base64 ([`haruspex_core::model_judge::verdict_of`]).
//!
//! One judge serves one run, which judges many times (each batch that ran
//! `check_3d`, each turn's end), so the browser it starts on its first call
//! is kept for the calls after it. It is closed when the judge is dropped,
//! when a call is stopped (the run's cancel token, or the call's future
//! dropped), and after a call the browser itself failed, so the next call
//! starts a fresh one. Its server only reads: the judge writes nothing, the
//! job writes what it returns.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use haruspex_core::inference::CancellationToken;
use haruspex_core::model_judge::{
    judge_input, verdict_of, JudgeError, ModelEntry, ModelFiles, ModelJudge, ModelJudgeHost,
    ModelSource, ModelStage, ModelVerdict,
};
use serde_json::json;

use super::server::{Check3dServer, HelperAssets, ServerConfig};
use super::{chrome, open_ready, HeadlessCheck3d, Page, PageRunner};

/// How long one judgement may take: a build, its check and, once animated,
/// a motion sheet per clip, each drawn on the CPU.
const JUDGE_TIMEOUT: Duration = Duration::from_secs(8 * 60);

impl ModelJudgeHost for HeadlessCheck3d {
    fn model_judge(
        &self,
        workdir: &Path,
        cancel: CancellationToken,
    ) -> Option<Arc<dyn ModelJudge>> {
        let browser = self.browser()?;
        Some(Arc::new(HeadlessModelJudge::new(
            workdir.to_path_buf(),
            cancel,
            Box::new(chrome::ChromeRunner::new(browser)),
            self.assets.clone(),
        )))
    }
}

/// The page and its server, kept between calls.
struct Session {
    server: Check3dServer,
    page: Option<Box<dyn Page>>,
}

impl Session {
    async fn close(mut self) {
        if let Some(page) = self.page.take() {
            page.close().await;
        }
    }
}

impl Drop for Session {
    /// Dropped without [`Session::close`] (a call's future was dropped, or
    /// the judge was): close the browser on the runtime, since only a
    /// graceful close takes Chrome's whole process tree down.
    fn drop(&mut self) {
        if let Some(page) = self.page.take() {
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(page.close());
            }
        }
    }
}

/// [`ModelJudge`] in a headless browser, for one run's working folder.
pub struct HeadlessModelJudge {
    workdir: PathBuf,
    cancel: CancellationToken,
    runner: Box<dyn PageRunner>,
    assets: Arc<dyn HelperAssets>,
    /// The browser, once a call started it; one call at a time.
    session: tokio::sync::Mutex<Option<Session>>,
}

impl HeadlessModelJudge {
    pub fn new(
        workdir: PathBuf,
        cancel: CancellationToken,
        runner: Box<dyn PageRunner>,
        assets: Arc<dyn HelperAssets>,
    ) -> Self {
        Self {
            workdir,
            cancel,
            runner,
            assets,
            session: tokio::sync::Mutex::new(None),
        }
    }

    /// Serve the page and open it in a fresh browser.
    async fn start(&self) -> Result<Session, String> {
        let server = Check3dServer::start(ServerConfig {
            workdir: Some(self.workdir.clone()),
            read_only: true,
            assets: self.assets.clone(),
            progress: None,
        })
        .await?;
        let page = self
            .runner
            .start()
            .await
            .map_err(|e| format!("could not start the browser: {e}"))?;
        let mut session = Session {
            server,
            page: Some(page),
        };
        let url = session.server.page_url();
        let page = session.page.as_mut().expect("just set");
        open_ready(page.as_mut(), &url).await?;
        Ok(session)
    }

    /// One call on `session`'s page: `Err` when the browser failed it, and
    /// the session should go.
    async fn call(
        session: &mut Session,
        expression: &str,
    ) -> Result<Result<ModelVerdict, JudgeError>, String> {
        let page = session.page.as_mut().ok_or("the browser is closed")?;
        let value = page.evaluate(expression, JUDGE_TIMEOUT).await?;
        session.server.clear_frames();
        Ok(verdict_of(&value))
    }

    async fn judge_now(&self, expression: &str) -> Result<ModelVerdict, JudgeError> {
        let mut slot = self.session.lock().await;
        let mut session = match slot.take() {
            Some(session) => session,
            None => self.start().await.map_err(JudgeError::Failed)?,
        };
        match Self::call(&mut session, expression).await {
            Ok(verdict) => {
                *slot = Some(session);
                verdict
            }
            Err(e) => {
                session.close().await;
                Err(JudgeError::Failed(e))
            }
        }
    }
}

#[async_trait]
impl ModelJudge for HeadlessModelJudge {
    async fn judge(
        &self,
        entry: &ModelEntry,
        files: &ModelFiles,
        stage: ModelStage,
        source: &ModelSource,
    ) -> Result<ModelVerdict, JudgeError> {
        if self.cancel.is_cancelled() {
            return Err(JudgeError::Cancelled);
        }
        let input = judge_input(entry, files, stage, source);
        let opts = json!({ "cwd": self.workdir.to_string_lossy() });
        let expression = format!("window.__hxJudgeModel({input}, {opts})");
        tokio::select! {
            verdict = self.judge_now(&expression) => verdict,
            // Dropping the call drops the session it held, which closes it.
            _ = self.cancel.cancelled() => Err(JudgeError::Cancelled),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync_util::LockExt;
    use base64::Engine;
    use haruspex_core::model_judge::ModelClip;
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct NoAssets;

    impl HelperAssets for NoAssets {
        fn get(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
    }

    /// What the fake browser saw, and how it answers.
    #[derive(Default)]
    struct Script {
        /// Each judge call's answer, in turn; past the end, the call hangs.
        answers: Mutex<Vec<Result<Value, String>>>,
        started: AtomicUsize,
        closed: AtomicUsize,
        calls: Mutex<Vec<String>>,
    }

    struct FakePage(Arc<Script>);

    #[async_trait]
    impl Page for FakePage {
        async fn open(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }

        async fn evaluate(&mut self, expression: &str, _: Duration) -> Result<Value, String> {
            if expression.contains("__hxCheck3dReady") {
                return Ok(Value::Bool(true));
            }
            self.0.calls.lock_or_recover().push(expression.to_string());
            let answer = {
                let mut answers = self.0.answers.lock_or_recover();
                (!answers.is_empty()).then(|| answers.remove(0))
            };
            match answer {
                Some(answer) => answer,
                None => std::future::pending().await,
            }
        }

        async fn close(self: Box<Self>) {
            self.0.closed.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct FakeRunner(Arc<Script>);

    #[async_trait]
    impl PageRunner for FakeRunner {
        async fn start(&self) -> Result<Box<dyn Page>, String> {
            self.0.started.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(FakePage(self.0.clone())))
        }
    }

    fn entry() -> ModelEntry {
        ModelEntry {
            id: "crate".into(),
            title: "Crate".into(),
            description: "A crate.".into(),
            height_m: 1.0,
            parts: vec!["Lid".into()],
            clips: Vec::new(),
            dir: "assets/generated/model/crate/".into(),
            ..ModelEntry::default()
        }
    }

    fn files() -> ModelFiles {
        ModelFiles {
            dir: "assets/generated/model/crate/".into(),
            build: "assets/generated/model/crate/crate.js".into(),
            anim: "assets/generated/model/crate/crate.anim.js".into(),
            glb: "assets/generated/model/crate/crate.glb".into(),
            sheet: "assets/generated/model/crate/sheet.png".into(),
        }
    }

    fn done() -> Value {
        json!({
            "done": true, "problems": [], "warnings": [], "text": "Wrote it.",
            "sheetPng": "data:image/png;base64,AAAA", "clipSheets": {}, "glb": "Z2xURg=="
        })
    }

    fn judge(
        script: &Arc<Script>,
        cancel: CancellationToken,
    ) -> (tempfile::TempDir, HeadlessModelJudge) {
        let dir = tempfile::tempdir().unwrap();
        let judge = HeadlessModelJudge::new(
            dir.path().into(),
            cancel,
            Box::new(FakeRunner(script.clone())),
            Arc::new(NoAssets),
        );
        (dir, judge)
    }

    async fn settle() {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn one_browser_judges_a_run_and_closes_when_the_judge_goes() {
        let script = Arc::new(Script {
            answers: Mutex::new(vec![Ok(done()), Ok(json!({ "error": "No such file" }))]),
            ..Script::default()
        });
        let (dir, judge) = judge(&script, CancellationToken::new());
        let v = judge
            .judge(&entry(), &files(), ModelStage::Create, &ModelSource::Module)
            .await
            .unwrap();
        assert!(v.done);
        assert_eq!(v.glb.as_deref(), Some(&b"glTF"[..]));
        assert_eq!(v.sheet_png.as_deref(), Some("data:image/png;base64,AAAA"));
        // The page's own error is a failed judge, and the browser stays.
        let failed = judge
            .judge(
                &entry(),
                &files(),
                ModelStage::Animate,
                &ModelSource::Module,
            )
            .await;
        assert_eq!(failed, Err(JudgeError::Failed("No such file".into())));
        assert_eq!(script.started.load(Ordering::SeqCst), 1);
        assert_eq!(script.closed.load(Ordering::SeqCst), 0);
        let calls = script.calls.lock_or_recover().clone();
        assert!(
            calls[0].starts_with("window.__hxJudgeModel({"),
            "{}",
            calls[0]
        );
        assert!(calls[0].contains(r#""stage":"create""#), "{}", calls[0]);
        assert!(calls[1].contains(r#""stage":"animate""#), "{}", calls[1]);
        let cwd = serde_json::to_string(&dir.path().to_string_lossy()).unwrap();
        assert!(calls[0].contains(&cwd), "{}", calls[0]);
        drop(judge);
        settle().await;
        assert_eq!(script.closed.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_browser_that_fails_a_call_is_replaced() {
        let script = Arc::new(Script {
            answers: Mutex::new(vec![Err("CDP connection closed".into()), Ok(done())]),
            ..Script::default()
        });
        let (_dir, judge) = judge(&script, CancellationToken::new());
        let failed = judge
            .judge(&entry(), &files(), ModelStage::Create, &ModelSource::Module)
            .await;
        assert_eq!(
            failed,
            Err(JudgeError::Failed("CDP connection closed".into()))
        );
        assert_eq!(script.closed.load(Ordering::SeqCst), 1);
        assert!(judge
            .judge(&entry(), &files(), ModelStage::Create, &ModelSource::Module)
            .await
            .is_ok());
        assert_eq!(script.started.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn stopping_the_run_closes_the_browser() {
        let script = Arc::new(Script::default()); // never answers
        let cancel = CancellationToken::new();
        let (_dir, judge) = judge(&script, cancel.clone());
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            stop.cancel();
        });
        let out = judge
            .judge(&entry(), &files(), ModelStage::Create, &ModelSource::Module)
            .await;
        assert_eq!(out, Err(JudgeError::Cancelled));
        settle().await;
        assert_eq!(script.closed.load(Ordering::SeqCst), 1);
        // A stopped run starts no browser again.
        let again = judge
            .judge(&entry(), &files(), ModelStage::Create, &ModelSource::Module)
            .await;
        assert_eq!(again, Err(JudgeError::Cancelled));
        assert_eq!(script.started.load(Ordering::SeqCst), 1);
    }

    /// A judge on the browser the user has, with the scripts built in
    /// `static/helpers/`.
    fn live_judge(workdir: &Path) -> HeadlessModelJudge {
        let static_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../static/helpers");
        for name in super::super::server::HELPER_SCRIPTS {
            assert!(
                static_dir.join(name).exists(),
                "{name} is not built in static/helpers"
            );
        }
        let browser = crate::proxy::browser::detect(None).expect("a Chromium-family browser");
        struct DiskAssets(PathBuf);
        impl HelperAssets for DiskAssets {
            fn get(&self, name: &str) -> Option<Vec<u8>> {
                std::fs::read(self.0.join(name)).ok()
            }
        }
        HeadlessModelJudge::new(
            workdir.into(),
            CancellationToken::new(),
            Box::new(chrome::ChromeRunner::new(browser)),
            Arc::new(DiskAssets(static_dir)),
        )
    }

    /// A real judgement: a one-metre crate with one named part, built in the
    /// browser the user has, with `npm run build:three-kit` and
    /// `npm run build:check3d-runner` put in `static/helpers/`. Judged twice
    /// on one browser.
    ///
    /// ```text
    /// cargo test -p haruspex --lib judge_live -- --ignored --nocapture
    /// ```
    #[tokio::test]
    #[ignore]
    async fn check3d_judge_live_judges_a_box() {
        let dir = tempfile::tempdir().unwrap();
        let entry = ModelEntry {
            id: "crate".into(),
            title: "Crate".into(),
            description: "A grey crate.".into(),
            height_m: 1.0,
            parts: vec!["Lid".into()],
            clips: Vec::new(),
            dir: "assets/generated/model/crate/".into(),
            ..ModelEntry::default()
        };
        let files = files();
        std::fs::create_dir_all(dir.path().join(&files.dir)).unwrap();
        std::fs::write(
            dir.path().join(&files.build),
            "export default function build(THREE) {\n\
             const grey = new THREE.MeshStandardMaterial({ color: 0x888888, name: 'Grey' });\n\
             const body = new THREE.Mesh(new THREE.BoxGeometry(1, 0.9, 1), grey);\n\
             body.name = 'Body'; body.position.y = 0.45;\n\
             const lid = new THREE.Group(); lid.name = 'Lid'; lid.position.y = 0.9;\n\
             const top = new THREE.Mesh(new THREE.BoxGeometry(1, 0.1, 1), grey);\n\
             top.name = 'Top'; top.position.y = 0.05; lid.add(top);\n\
             const g = new THREE.Group(); g.name = 'Crate'; g.add(body); g.add(lid); return g;\n}\n",
        )
        .unwrap();
        let judge = live_judge(dir.path());
        for round in 1..=2 {
            let started = std::time::Instant::now();
            let v = judge
                .judge(&entry, &files, ModelStage::Create, &ModelSource::Module)
                .await
                .expect("a verdict");
            println!(
                "round {round} in {:?}: done={} problems={:?} warnings={:?}\n{}",
                started.elapsed(),
                v.done,
                v.problems,
                v.warnings,
                v.text
            );
            assert!(v
                .sheet_png
                .as_deref()
                .is_some_and(|p| p.starts_with("data:image/png")));
            let glb = v.glb.expect("GLB bytes");
            assert_eq!(&glb[..4], b"glTF");
            assert!(v.done, "{:?}", v.problems);
        }
        assert!(
            !dir.path().join(&files.glb).exists(),
            "the judge writes nothing"
        );
        drop(judge);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    /// A real judgement of finished GLBs: a rigged human-like model sized and
    /// bent, then given the clips of an animation module.
    ///
    /// ```text
    /// JUDGE_RIGGED=elf.rigged.glb JUDGE_ANIM=elf.anim.js JUDGE_CLIPS=Idle,Walk \
    ///   JUDGE_HEIGHT=1.9 cargo test -p haruspex-services --lib judge_live_takes -- --ignored --nocapture
    /// ```
    #[tokio::test]
    #[ignore]
    async fn check3d_judge_live_takes_a_rigged_glb() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
        let dir = tempfile::tempdir().unwrap();
        let (entry, files) = (
            ModelEntry {
                height_m: var("JUDGE_HEIGHT").parse().unwrap(),
                parts: Vec::new(),
                clips: var("JUDGE_CLIPS")
                    .split(',')
                    .map(|name| ModelClip {
                        name: name.into(),
                        seconds: 1.0,
                        looping: matches!(name, "Idle" | "Walk" | "Run"),
                        airborne: None,
                        action: String::new(),
                    })
                    .collect(),
                ..entry()
            },
            files(),
        );
        std::fs::create_dir_all(dir.path().join(&files.dir)).unwrap();
        let made = format!("{}crate.made.glb", files.dir);
        let rigged = format!("{}crate.rigged.glb", files.dir);
        std::fs::copy(var("JUDGE_RIGGED"), dir.path().join(&made)).unwrap();
        std::fs::copy(var("JUDGE_ANIM"), dir.path().join(&files.anim)).unwrap();
        let judge = live_judge(dir.path());

        let v = judge
            .judge(
                &entry,
                &files,
                ModelStage::Create,
                &ModelSource::Glb(made.clone()),
            )
            .await
            .expect("a verdict");
        println!("{}\n{:?}\n{:?}", v.text, v.problems, v.bend);
        assert!(v.done, "{:?}", v.problems);
        let bend = v.bend.expect("a bend test");
        assert!(bend.humanoid && !bend.poses.is_empty());
        let out = std::env::var("JUDGE_OUT").ok().map(PathBuf::from);
        let keep = |name: &str, url: &str| {
            let (_, b64) = url.split_once("base64,").expect("a data URL");
            let png = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .unwrap();
            if let Some(out) = &out {
                std::fs::write(out.join(format!("{name}.png")), png).unwrap();
            }
        };
        keep("sheet", v.sheet_png.as_deref().expect("a sheet"));
        keep("bend", v.bend_png.as_deref().expect("a bend sheet"));
        std::fs::write(dir.path().join(&rigged), v.glb.expect("GLB bytes")).unwrap();

        let v = judge
            .judge(
                &entry,
                &files,
                ModelStage::Animate,
                &ModelSource::Glb(rigged),
            )
            .await
            .expect("a verdict");
        println!("{}\n{:?}", v.text, v.problems);
        assert!(v.done, "{:?}", v.problems);
        assert_eq!(v.clip_sheets.len(), entry.clips.len());
        for (name, url) in &v.clip_sheets {
            keep(name, url);
        }
        drop(judge);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}
