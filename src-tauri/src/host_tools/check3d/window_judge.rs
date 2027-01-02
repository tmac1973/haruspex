//! The 3D models job's judge in the main window, when it is open.
//!
//! The judge (`judgeModel`) needs a browser to build a model with Three.js.
//! The main window is one, so while it listens (`src/lib/sandbox/windowJudge.ts`)
//! a run asks it, over `core://model-judge-request`, and it answers with
//! `model_judge_reply`. Only with no window does a run start the headless
//! browser ([`super::judge`]), so a machine with no Chromium-family browser
//! can still run the 3D models job while the app is open.
//!
//! The window answers as the headless page does (`runJudgeHeadless`'s
//! `SerializedVerdict`), read by [`verdict_of`]. A window that closes during
//! a call fails it, and the call moves to the headless browser if there is
//! one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use haruspex_core::inference::CancellationToken;
use haruspex_core::model_judge::{
    judge_input, verdict_of, JudgeError, ModelEntry, ModelFiles, ModelJudge, ModelJudgeHost,
    ModelSource, ModelStage, ModelVerdict,
};
use serde_json::{json, Value};
use tokio::sync::oneshot;

use crate::sync_util::LockExt;

/// How long the window may take over one judgement, as the headless page may.
const WINDOW_JUDGE_TIMEOUT: Duration = Duration::from_secs(8 * 60);

/// The window the judge runs in.
const MAIN: &str = "main";

/// Why a call to the window failed.
#[derive(Debug, PartialEq)]
enum WindowFailure {
    /// No window listens, or it closed: ask the headless browser.
    Gone,
    /// The window answered, or ran out of time; that stands.
    Failed(String),
    Cancelled,
}

/// Sends a judgement to the window and takes its answer.
pub trait JudgeWindow: Send + Sync {
    /// Ask the window to judge; `false` when it can't be reached.
    fn send(&self, request_id: &str, input: &Value, cwd: &str) -> bool;
    /// Tell the window to stop judging `request_id`.
    fn cancel(&self, request_id: &str);
}

/// The window over Tauri events.
pub struct TauriJudgeWindow(pub tauri::AppHandle);

impl JudgeWindow for TauriJudgeWindow {
    fn send(&self, request_id: &str, input: &Value, cwd: &str) -> bool {
        use tauri::Emitter;
        self.0
            .emit_to(
                MAIN,
                "core://model-judge-request",
                json!({ "requestId": request_id, "input": input, "cwd": cwd }),
            )
            .is_ok()
    }

    fn cancel(&self, request_id: &str) {
        use tauri::Emitter;
        let _ = self.0.emit_to(
            MAIN,
            "core://model-judge-cancel",
            json!({ "requestId": request_id }),
        );
    }
}

/// The calls waiting on the window, and whether it listens.
pub struct WindowJudges {
    window: Box<dyn JudgeWindow>,
    listening: Mutex<bool>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, WindowFailure>>>>,
}

impl WindowJudges {
    pub fn new(window: Box<dyn JudgeWindow>) -> Self {
        Self {
            window,
            listening: Mutex::new(false),
            pending: Mutex::new(HashMap::new()),
        }
    }

    /// The main window listens for judgements now.
    pub fn attach(&self) {
        *self.listening.lock_or_recover() = true;
    }

    /// The main window is gone: fail what it was judging, so each call moves
    /// to the headless browser.
    pub fn detach(&self) {
        *self.listening.lock_or_recover() = false;
        let gone: Vec<_> = self.pending.lock_or_recover().drain().collect();
        for (_, reply) in gone {
            let _ = reply.send(Err(WindowFailure::Gone));
        }
    }

    pub fn listening(&self) -> bool {
        *self.listening.lock_or_recover()
    }

    /// The window's answer to `request_id`; `false` when nothing waits on it.
    pub fn resolve(&self, request_id: &str, verdict: Value) -> bool {
        match self.pending.lock_or_recover().remove(request_id) {
            Some(reply) => reply.send(Ok(verdict)).is_ok(),
            None => false,
        }
    }

    async fn judge(
        &self,
        input: &Value,
        cwd: &str,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> Result<Value, WindowFailure> {
        if !self.listening() {
            return Err(WindowFailure::Gone);
        }
        let request_id = format!("judge-{}", uuid::Uuid::new_v4());
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock_or_recover()
            .insert(request_id.clone(), tx);
        if !self.window.send(&request_id, input, cwd) {
            self.pending.lock_or_recover().remove(&request_id);
            return Err(WindowFailure::Gone);
        }
        let forget = || {
            self.pending.lock_or_recover().remove(&request_id);
            self.window.cancel(&request_id);
        };
        tokio::select! {
            reply = rx => reply.unwrap_or(Err(WindowFailure::Gone)),
            _ = cancel.cancelled() => {
                forget();
                Err(WindowFailure::Cancelled)
            }
            _ = tokio::time::sleep(timeout) => {
                forget();
                Err(WindowFailure::Failed("the window took too long to judge the model".into()))
            }
        }
    }
}

/// `check_3d` for a turn the main window didn't start, run in that window
/// while it is attached, over the window's tool channel.
pub struct MainWindowCheck3d {
    judges: Arc<WindowJudges>,
    external: Arc<crate::webview_delegates::WebViewExternalToolDelegate>,
}

impl MainWindowCheck3d {
    pub fn new(
        judges: Arc<WindowJudges>,
        external: Arc<crate::webview_delegates::WebViewExternalToolDelegate>,
    ) -> Self {
        Self { judges, external }
    }
}

#[async_trait]
impl super::Check3dWindow for MainWindowCheck3d {
    fn open(&self) -> bool {
        // The main window attaches its judge and its tool delegate together
        // (`core_attach_webview`).
        self.judges.listening()
    }

    async fn run(
        &self,
        session_id: &str,
        args: &Value,
        workdir: &str,
        cancel: CancellationToken,
    ) -> Result<haruspex_core::tools::ToolOutput, String> {
        let mut args = args.clone();
        if let Some(obj) = args.as_object_mut() {
            obj.insert(
                haruspex_core::tools::registry::FORWARDED_WORKDIR_ARG.into(),
                Value::String(workdir.to_string()),
            );
        }
        let call = crate::webview_delegates::ExternalToolEventPayload {
            request_id: format!("ext-{}", uuid::Uuid::new_v4()),
            session_id: session_id.to_string(),
            tool_name: super::TOOL.to_string(),
            args,
        };
        self.external
            .run_in_window(MAIN, call, cancel, Some(super::CALL_TIMEOUT))
            .await
    }
}

/// The host's judges: the window while it listens, else the headless browser.
pub struct PreferWindowJudges {
    window: Arc<WindowJudges>,
    headless: Option<Arc<dyn ModelJudgeHost>>,
}

impl PreferWindowJudges {
    pub fn new(window: Arc<WindowJudges>, headless: Option<Arc<dyn ModelJudgeHost>>) -> Self {
        Self { window, headless }
    }
}

impl ModelJudgeHost for PreferWindowJudges {
    fn model_judge(
        &self,
        workdir: &Path,
        cancel: CancellationToken,
    ) -> Option<Arc<dyn ModelJudge>> {
        // The browser is looked for only when the window can't judge.
        let headless = self
            .headless
            .as_ref()
            .and_then(|h| h.model_judge(workdir, cancel.clone()));
        if headless.is_none() && !self.window.listening() {
            return None;
        }
        Some(Arc::new(WindowOrHeadlessJudge {
            window: self.window.clone(),
            headless,
            workdir: workdir.to_path_buf(),
            cancel,
            timeout: WINDOW_JUDGE_TIMEOUT,
        }))
    }
}

/// One run's judge: each call goes to the window if it listens then.
struct WindowOrHeadlessJudge {
    window: Arc<WindowJudges>,
    headless: Option<Arc<dyn ModelJudge>>,
    workdir: PathBuf,
    cancel: CancellationToken,
    timeout: Duration,
}

#[async_trait]
impl ModelJudge for WindowOrHeadlessJudge {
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
        let cwd = self.workdir.to_string_lossy();
        match self
            .window
            .judge(&input, &cwd, &self.cancel, self.timeout)
            .await
        {
            Ok(value) => return verdict_of(&value),
            Err(WindowFailure::Cancelled) => return Err(JudgeError::Cancelled),
            Err(WindowFailure::Failed(why)) => return Err(JudgeError::Failed(why)),
            Err(WindowFailure::Gone) => {}
        }
        match &self.headless {
            Some(headless) => headless.judge(entry, files, stage, source).await,
            None => Err(JudgeError::Failed(
                "The 3D judge needs the Haruspex window open, or Chrome, Chromium or Edge installed."
                    .into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::model_judge::ModelFiles;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A window that records what it was asked.
    #[derive(Default)]
    struct FakeWindow {
        sent: Mutex<Vec<(String, Value, String)>>,
        cancelled: Mutex<Vec<String>>,
        unreachable: bool,
    }

    impl JudgeWindow for Arc<FakeWindow> {
        fn send(&self, request_id: &str, input: &Value, cwd: &str) -> bool {
            if self.unreachable {
                return false;
            }
            self.sent.lock_or_recover().push((
                request_id.to_string(),
                input.clone(),
                cwd.to_string(),
            ));
            true
        }

        fn cancel(&self, request_id: &str) {
            self.cancelled
                .lock_or_recover()
                .push(request_id.to_string());
        }
    }

    struct CountingJudge(AtomicUsize);

    #[async_trait]
    impl ModelJudge for CountingJudge {
        async fn judge(
            &self,
            _: &ModelEntry,
            _: &ModelFiles,
            _: ModelStage,
            _: &ModelSource,
        ) -> Result<ModelVerdict, JudgeError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(JudgeError::Failed("headless".into()))
        }
    }

    struct Headless(Arc<CountingJudge>);

    impl ModelJudgeHost for Headless {
        fn model_judge(&self, _: &Path, _: CancellationToken) -> Option<Arc<dyn ModelJudge>> {
            Some(self.0.clone())
        }
    }

    fn entry() -> (ModelEntry, ModelFiles) {
        let entry = ModelEntry {
            id: "crate".into(),
            title: "Crate".into(),
            description: "A wooden crate".into(),
            height_m: 1.0,
            parts: vec![],
            clips: vec![],
            dir: "assets/generated/model/crate/".into(),
            ..ModelEntry::default()
        };
        let files = ModelFiles {
            dir: entry.dir.clone(),
            build: format!("{}build.js", entry.dir),
            anim: format!("{}anim.js", entry.dir),
            glb: format!("{}crate.glb", entry.dir),
            sheet: format!("{}sheet.png", entry.dir),
        };
        (entry, files)
    }

    fn verdict() -> Value {
        json!({ "done": true, "problems": [], "warnings": [], "text": "ok",
                "sheetPng": null, "clipSheets": {}, "glb": null })
    }

    fn setup(
        fake: Arc<FakeWindow>,
        headless: bool,
    ) -> (Arc<WindowJudges>, PreferWindowJudges, Arc<CountingJudge>) {
        let window = Arc::new(WindowJudges::new(Box::new(fake)));
        let counting = Arc::new(CountingJudge(AtomicUsize::new(0)));
        let host = PreferWindowJudges::new(
            window.clone(),
            headless.then(|| Arc::new(Headless(counting.clone())) as Arc<dyn ModelJudgeHost>),
        );
        (window, host, counting)
    }

    /// Answer the window's first request with `answer`, once it is sent.
    async fn answer_when_sent(fake: Arc<FakeWindow>, window: Arc<WindowJudges>, answer: Value) {
        loop {
            let first = fake.sent.lock_or_recover().first().map(|s| s.0.clone());
            if let Some(id) = first {
                assert!(window.resolve(&id, answer));
                return;
            }
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn an_open_window_judges_and_the_browser_is_never_asked() {
        let fake = Arc::new(FakeWindow::default());
        let (window, host, counting) = setup(fake.clone(), true);
        window.attach();
        let judge = host
            .model_judge(Path::new("/proj"), CancellationToken::new())
            .unwrap();
        let (e, f) = entry();
        let answering = tokio::spawn(answer_when_sent(fake.clone(), window.clone(), verdict()));
        let got = judge
            .judge(&e, &f, ModelStage::Create, &ModelSource::Module)
            .await
            .unwrap();
        answering.await.unwrap();
        assert!(got.done);
        assert_eq!(counting.0.load(Ordering::SeqCst), 0);
        let sent = fake.sent.lock_or_recover();
        assert_eq!(sent[0].2, "/proj");
        assert_eq!(sent[0].1["entry"]["id"], "crate");
    }

    #[tokio::test]
    async fn with_no_window_it_uses_the_browser() {
        let fake = Arc::new(FakeWindow::default());
        let (_window, host, counting) = setup(fake.clone(), true);
        let judge = host
            .model_judge(Path::new("/proj"), CancellationToken::new())
            .unwrap();
        let (e, f) = entry();
        let _ = judge
            .judge(&e, &f, ModelStage::Create, &ModelSource::Module)
            .await;
        assert_eq!(counting.0.load(Ordering::SeqCst), 1);
        assert!(fake.sent.lock_or_recover().is_empty());
    }

    #[tokio::test]
    async fn a_window_that_closes_mid_call_hands_it_to_the_browser() {
        let fake = Arc::new(FakeWindow::default());
        let (window, host, counting) = setup(fake.clone(), true);
        window.attach();
        let judge = host
            .model_judge(Path::new("/proj"), CancellationToken::new())
            .unwrap();
        let (e, f) = entry();
        let closing = {
            let (fake, window) = (fake.clone(), window.clone());
            tokio::spawn(async move {
                while fake.sent.lock_or_recover().is_empty() {
                    tokio::task::yield_now().await;
                }
                window.detach();
            })
        };
        let _ = judge
            .judge(&e, &f, ModelStage::Create, &ModelSource::Module)
            .await;
        closing.await.unwrap();
        assert_eq!(counting.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn no_window_and_no_browser_is_no_judge() {
        let fake = Arc::new(FakeWindow::default());
        let (window, host, _) = setup(fake, false);
        assert!(host
            .model_judge(Path::new("/proj"), CancellationToken::new())
            .is_none());
        window.attach();
        assert!(host
            .model_judge(Path::new("/proj"), CancellationToken::new())
            .is_some());
    }

    #[tokio::test]
    async fn a_window_with_no_browser_behind_it_says_what_it_needs_once_closed() {
        let fake = Arc::new(FakeWindow::default());
        let (window, host, _) = setup(fake, false);
        window.attach();
        let judge = host
            .model_judge(Path::new("/proj"), CancellationToken::new())
            .unwrap();
        window.detach();
        let (e, f) = entry();
        let err = judge
            .judge(&e, &f, ModelStage::Create, &ModelSource::Module)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, JudgeError::Failed(why) if why.contains("window open")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn a_cancelled_run_tells_the_window_to_stop() {
        let fake = Arc::new(FakeWindow::default());
        let (window, host, counting) = setup(fake.clone(), true);
        window.attach();
        let cancel = CancellationToken::new();
        let judge = host
            .model_judge(Path::new("/proj"), cancel.clone())
            .unwrap();
        let (e, f) = entry();
        let stopping = {
            let fake = fake.clone();
            tokio::spawn(async move {
                while fake.sent.lock_or_recover().is_empty() {
                    tokio::task::yield_now().await;
                }
                cancel.cancel();
            })
        };
        let err = judge
            .judge(&e, &f, ModelStage::Create, &ModelSource::Module)
            .await
            .unwrap_err();
        stopping.await.unwrap();
        assert!(matches!(err, JudgeError::Cancelled), "{err:?}");
        assert_eq!(fake.cancelled.lock_or_recover().len(), 1);
        assert_eq!(counting.0.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn an_unreachable_window_falls_back() {
        let fake = Arc::new(FakeWindow {
            unreachable: true,
            ..Default::default()
        });
        let (window, host, counting) = setup(fake, true);
        window.attach();
        let judge = host
            .model_judge(Path::new("/proj"), CancellationToken::new())
            .unwrap();
        let (e, f) = entry();
        let _ = judge
            .judge(&e, &f, ModelStage::Create, &ModelSource::Module)
            .await;
        assert_eq!(counting.0.load(Ordering::SeqCst), 1);
    }
}
