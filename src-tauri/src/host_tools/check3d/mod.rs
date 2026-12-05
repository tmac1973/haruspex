//! `check_3d` with no window open.
//!
//! The window runs `check_3d` itself (`src/lib/agent/tools/check-3d.ts`),
//! and while one is attached to a turn it still does. With none (a Code turn
//! from another device, a job, the app in the tray) the same TypeScript runs
//! in a headless Chromium-family browser the user already has (see
//! `proxy::browser`): the app serves it a page ([`server`]), opens the page,
//! waits for `window.__hxCheck3dReady`, and calls `window.__hxCheck3d`.
//!
//! One browser runs for one call, and is closed when the call ends or the
//! turn is stopped. None is kept warm: a call already takes seconds, and an
//! idle browser holds hundreds of MB.
//!
//! The tool is offered only when a browser is found. Without one, a call
//! says the window or a browser is needed.

mod chrome;
pub(crate) mod server;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use haruspex_core::db::Database;
use haruspex_core::tools::{ToolDefinition, ToolExecContext, ToolMeta, ToolOutput};
use serde_json::{json, Value};

use crate::proxy::browser::DetectedBrowser;
use crate::sync_util::LockExt;
use server::{Check3dServer, HelperAssets, ServerConfig, READ_ONLY_REFUSAL};

pub(crate) const TOOL: &str = "check_3d";

/// The schema the window's tool has.
const SCHEMA: &str = include_str!("../../../../src/lib/helpers/three/check3dTool.json");

/// How long the page may take to load its scripts and say it is ready.
const READY_TIMEOUT: Duration = Duration::from_secs(30);

/// How long one call may take once it starts. A build alone may take 45 s
/// (`runModule.ts`), and the sheets are drawn on the CPU after it.
const CALL_TIMEOUT: Duration = Duration::from_secs(4 * 60);

/// How long a tab may take to open.
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// What a call says when it can't run here.
const NO_BROWSER: &str = "Error: check_3d needs the Haruspex window open, or a Chromium-family browser (Chrome, Chromium, Brave or Edge) installed.";

/// Whether the model is given the sheet. Always: the turn loop drops the
/// picture for a model that can't see (`agent::iteration`), as it does for
/// the window's tool, which also attaches it unless told otherwise.
const CAN_SEE: bool = true;

/// A page in a browser that runs scripts.
#[async_trait]
pub(crate) trait Page: Send {
    /// Load `url`.
    async fn open(&mut self, url: &str) -> Result<(), String>;
    /// Evaluate `expression`, waiting for the promise it returns; its value.
    async fn evaluate(&mut self, expression: &str, timeout: Duration) -> Result<Value, String>;
    /// Close the page and the browser.
    async fn close(self: Box<Self>);
}

/// Starts a browser for one call.
#[async_trait]
pub(crate) trait PageRunner: Send + Sync {
    async fn start(&self) -> Result<Box<dyn Page>, String>;
}

/// The app's helper scripts: from the built frontend, or in a dev build from
/// `static/helpers/`, which `npm run dev` rebuilds (in dev, Tauri's asset
/// resolver reads `build/`, which may be old or missing).
struct AppAssets {
    app: tauri::AppHandle,
}

impl HelperAssets for AppAssets {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        if cfg!(debug_assertions) {
            let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../static/helpers")
                .join(name);
            if let Ok(bytes) = std::fs::read(dev) {
                return Some(bytes);
            }
        }
        self.app
            .asset_resolver()
            .get(format!("/helpers/{name}"))
            .map(|asset| asset.bytes)
    }
}

/// `check_3d` for turns with no window.
/// The 3D helper's id in Settings → Code → Helpers (`src/lib/helpers/three/helper.ts`).
const HELPER_ID: &str = "3d";

/// Whether Settings → Code → Helpers has the 3D helper on (`helperOn`): off
/// unless the user switched it on, as the window offers it.
fn helper_on(code_helpers: Option<&Value>) -> bool {
    code_helpers
        .and_then(|helpers| helpers.get(HELPER_ID))
        .and_then(Value::as_bool)
        == Some(true)
}

pub struct HeadlessCheck3d {
    db: Database,
    assets: Arc<dyn HelperAssets>,
    /// The browser found, by the override it was looked for with.
    found: Mutex<Option<(String, Option<DetectedBrowser>)>>,
}

impl HeadlessCheck3d {
    pub fn new(app: tauri::AppHandle, db: Database) -> Self {
        Self {
            db,
            assets: Arc::new(AppAssets { app }),
            found: Mutex::new(None),
        }
    }

    /// The browser to run, looked for again only when Settings → Network's
    /// browser path changes.
    pub(crate) fn browser(&self) -> Option<DetectedBrowser> {
        let path = super::media::text_setting(&self.db, "browserPath");
        let mut found = self.found.lock_or_recover();
        if let Some((key, browser)) = found.as_ref() {
            if *key == path {
                return browser.clone();
            }
        }
        let override_path = (!path.is_empty()).then_some(path.as_str());
        let browser = crate::proxy::browser::detect(override_path).ok();
        *found = Some((path, browser.clone()));
        browser
    }

    /// The schema, while a browser is there to run it.
    pub fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        if !helper_on(crate::host_tools::media::setting(&self.db, "codeHelpers").as_ref())
            || self.browser().is_none()
        {
            return Vec::new();
        }
        vec![definition()]
    }

    /// Run `check_3d` here, or `None` to leave it to an attached window.
    pub async fn execute(
        &self,
        name: &str,
        args: &Value,
        ctx: &ToolExecContext,
    ) -> Option<ToolOutput> {
        if name != TOOL {
            return None;
        }
        if window_runs_it(ctx) {
            return None;
        }
        let Some(browser) = self.browser() else {
            return Some(ToolOutput::err(NO_BROWSER));
        };
        let runner = chrome::ChromeRunner::new(browser);
        Some(run(args, ctx, &runner, self.assets.clone()).await)
    }
}

/// Whether a window attached to the turn runs `check_3d`: it does, with
/// its own settings and limits, whenever it can.
fn window_runs_it(ctx: &ToolExecContext) -> bool {
    ctx.external.as_ref().is_some_and(|ext| ext.supports(TOOL))
}

/// The tool's schema and metadata: a Code helper, so Code and job turns only.
pub(crate) fn definition() -> (ToolDefinition, ToolMeta) {
    let schema: Value = serde_json::from_str(SCHEMA).expect("check3dTool.json is JSON");
    let description = schema["description"].as_str().unwrap_or_default();
    (
        ToolDefinition::function(TOOL, description, schema["parameters"].clone()),
        ToolMeta {
            name: TOOL.into(),
            family: haruspex_core::tools::CODE_HELPER_FAMILY.into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        },
    )
}

/// One call: serve the page, run it in a browser from `runner`, and turn its
/// answer into the tool's output.
pub(crate) async fn run(
    args: &Value,
    ctx: &ToolExecContext,
    runner: &dyn PageRunner,
    assets: Arc<dyn HelperAssets>,
) -> ToolOutput {
    if ctx.read_only {
        return ToolOutput::err(format!("Error: {READ_ONLY_REFUSAL}"));
    }
    let Some(workdir) = ctx.workdir.clone() else {
        return ToolOutput::err("Error: check_3d needs a working folder.");
    };
    let cwd = workdir.to_string_lossy().into_owned();
    let server = match Check3dServer::start(ServerConfig {
        workdir: Some(workdir),
        read_only: false,
        assets,
        // A core turn has no progress card to show the stages on.
        progress: Some(Arc::new(|stage: &str| log::debug!("check_3d: {stage}"))),
    })
    .await
    {
        Ok(s) => s,
        Err(e) => return ToolOutput::err(format!("Error: {e}")),
    };

    let cancel = ctx.cancel.clone();
    let url = server.page_url();
    let mut page = tokio::select! {
        page = runner.start() => match page {
            Ok(page) => page,
            Err(e) => return ToolOutput::err(format!("Error: could not start the browser: {e}")),
        },
        _ = cancel.cancelled() => return cancelled(),
    };
    let answer = tokio::select! {
        answer = drive(page.as_mut(), &url, args, &cwd) => Some(answer),
        _ = cancel.cancelled() => None,
    };
    page.close().await;
    drop(server);
    match answer {
        Some(Ok(value)) => output_of(value, &sheet_label(args), CAN_SEE),
        Some(Err(e)) => ToolOutput::err(format!("Error: {e}")),
        None => cancelled(),
    }
}

fn cancelled() -> ToolOutput {
    ToolOutput::err("Error: check_3d was stopped.")
}

/// Open the page, wait for it to be ready and make the call.
async fn drive(page: &mut dyn Page, url: &str, args: &Value, cwd: &str) -> Result<Value, String> {
    page.open(url).await?;
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        let ready = page
            .evaluate("window.__hxCheck3dReady === true", Duration::from_secs(5))
            .await;
        if matches!(ready, Ok(Value::Bool(true))) {
            break;
        }
        if Instant::now() >= deadline {
            return Err("the 3D page did not start in the headless browser.".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let opts = json!({ "cwd": cwd, "canSee": CAN_SEE });
    let expression = format!("window.__hxCheck3d({args}, {opts})");
    page.evaluate(&expression, CALL_TIMEOUT).await
}

/// What the sheet is listed under for the model: the file the call checked
/// (`check3dFile` in `src/lib/helpers/three/output.ts`, near enough).
fn sheet_label(args: &Value) -> String {
    let text = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim);
    text("out")
        .filter(|o| !o.is_empty())
        .or_else(|| text("path"))
        .unwrap_or(TOOL)
        .to_string()
}

/// The page's answer as the tool's output: `{ error }`, or the report with
/// the sheet on the step, and for a model that can see, attached for it.
fn output_of(value: Value, label: &str, can_see: bool) -> ToolOutput {
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return ToolOutput::err(format!("Error: {error}"));
    }
    let Some(text) = value.get("text").and_then(Value::as_str) else {
        return ToolOutput::err("Error: the 3D page gave no report.");
    };
    let png = value
        .get("png")
        .and_then(Value::as_str)
        .filter(|p| p.starts_with("data:image/"));
    match png {
        Some(png) if can_see => ToolOutput::with_picture(text, label, png),
        Some(png) => ToolOutput {
            images: vec![png.to_string()],
            ..ToolOutput::ok(text)
        },
        None => ToolOutput::ok(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::events::EventBus;
    use haruspex_core::inference::CancellationToken;
    use haruspex_core::secrets::SecretRedactor;
    use haruspex_core::tools::{
        ExternalToolDelegate, HeadlessInteractionDelegate, NoopScreenCaptureService,
        ToolModeProfile,
    };
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct NoAssets;

    impl HelperAssets for NoAssets {
        fn get(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
    }

    fn ctx(workdir: Option<PathBuf>) -> ToolExecContext {
        ToolExecContext {
            session_id: "s".into(),
            turn_id: "t".into(),
            profile: ToolModeProfile::Code,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir,
            db: None,
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            screen: Arc::new(NoopScreenCaptureService),
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            cancel: CancellationToken::new(),
        }
    }

    /// What the fake page saw and does.
    #[derive(Default)]
    struct Script {
        /// Polls answered "not ready" before "ready".
        not_ready_for: usize,
        /// The call's answer; `None` never answers.
        answer: Option<Result<Value, String>>,
        opened: Mutex<Option<String>>,
        polls: AtomicUsize,
        call: Mutex<Option<String>>,
        closed: AtomicBool,
        started: AtomicBool,
    }

    struct FakePage(Arc<Script>);

    #[async_trait]
    impl Page for FakePage {
        async fn open(&mut self, url: &str) -> Result<(), String> {
            *self.0.opened.lock_or_recover() = Some(url.to_string());
            Ok(())
        }

        async fn evaluate(&mut self, expression: &str, _: Duration) -> Result<Value, String> {
            if expression.contains("__hxCheck3dReady") {
                let n = self.0.polls.fetch_add(1, Ordering::SeqCst);
                return Ok(Value::Bool(n >= self.0.not_ready_for));
            }
            *self.0.call.lock_or_recover() = Some(expression.to_string());
            match &self.0.answer {
                Some(answer) => answer.clone(),
                None => std::future::pending().await,
            }
        }

        async fn close(self: Box<Self>) {
            self.0.closed.store(true, Ordering::SeqCst);
        }
    }

    struct FakeRunner(Arc<Script>);

    #[async_trait]
    impl PageRunner for FakeRunner {
        async fn start(&self) -> Result<Box<dyn Page>, String> {
            self.0.started.store(true, Ordering::SeqCst);
            Ok(Box::new(FakePage(self.0.clone())))
        }
    }

    async fn call(script: Arc<Script>, ctx: &ToolExecContext) -> ToolOutput {
        let args = json!({ "path": "box.js" });
        run(&args, ctx, &FakeRunner(script), Arc::new(NoAssets)).await
    }

    #[tokio::test]
    async fn a_report_with_a_sheet_comes_back_with_the_picture_attached() {
        let dir = tempfile::tempdir().unwrap();
        let script = Arc::new(Script {
            not_ready_for: 3,
            answer: Some(Ok(json!({
                "text": "Wrote box.glb.",
                "ok": true,
                "problems": [],
                "png": "data:image/png;base64,AAAA"
            }))),
            ..Script::default()
        });
        let out = call(script.clone(), &ctx(Some(dir.path().into()))).await;
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(out.content, "Wrote box.glb.");
        assert_eq!(out.images, ["data:image/png;base64,AAAA"]);
        assert_eq!(out.model_images.len(), 1);
        assert_eq!(out.model_images[0].label, "box.js");
        // It waited for the page, then called it with the arguments and the folder.
        assert_eq!(script.polls.load(Ordering::SeqCst), 4);
        let opened = script.opened.lock_or_recover().clone().unwrap();
        assert!(opened.contains("/check3d?t="), "{opened}");
        let call = script.call.lock_or_recover().clone().unwrap();
        assert!(
            call.starts_with(r#"window.__hxCheck3d({"path":"box.js"}, "#),
            "{call}"
        );
        assert!(call.contains(r#""canSee":true"#), "{call}");
        let cwd = serde_json::to_string(&dir.path().to_string_lossy()).unwrap();
        assert!(call.contains(&cwd), "{call}");
        assert!(script.closed.load(Ordering::SeqCst));
    }

    #[test]
    fn answers_map_to_outputs() {
        let err = output_of(json!({ "error": "No such file: box.js" }), "box.js", true);
        assert!(err.is_error);
        assert_eq!(err.content, "Error: No such file: box.js");
        let failed = output_of(
            json!({ "text": "Build failed.", "ok": false, "problems": ["- x"] }),
            "box.js",
            true,
        );
        assert!(
            !failed.is_error,
            "a failed build is a report, as in the window"
        );
        assert!(failed.images.is_empty() && failed.model_images.is_empty());
        // A model that can't see: the sheet stays on the step only.
        let blind = output_of(
            json!({ "text": "ok", "png": "data:image/png;base64,AA" }),
            "box.js",
            false,
        );
        assert_eq!(blind.images.len(), 1);
        assert!(blind.model_images.is_empty());
        assert!(output_of(Value::Null, "box.js", true).is_error);
    }

    #[tokio::test]
    async fn a_thrown_call_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let script = Arc::new(Script {
            answer: Some(Err("TypeError: boom".into())),
            ..Script::default()
        });
        let out = call(script.clone(), &ctx(Some(dir.path().into()))).await;
        assert!(out.is_error);
        assert_eq!(out.content, "Error: TypeError: boom");
        assert!(script.closed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn stopping_the_turn_closes_the_browser() {
        let dir = tempfile::tempdir().unwrap();
        let script = Arc::new(Script::default()); // never answers
        let c = ctx(Some(dir.path().into()));
        let cancel = c.cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            cancel.cancel();
        });
        let out = call(script.clone(), &c).await;
        assert!(out.is_error);
        assert!(out.content.contains("stopped"), "{}", out.content);
        assert!(script.closed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn a_read_only_session_or_one_with_no_folder_starts_no_browser() {
        let dir = tempfile::tempdir().unwrap();
        let mut read_only = ctx(Some(dir.path().into()));
        read_only.read_only = true;
        let script = Arc::new(Script::default());
        let out = call(script.clone(), &read_only).await;
        assert!(out.is_error);
        assert!(out.content.contains(READ_ONLY_REFUSAL), "{}", out.content);
        let out = call(script.clone(), &ctx(None)).await;
        assert!(out.is_error);
        assert!(!script.started.load(Ordering::SeqCst));
    }

    struct Window;

    #[async_trait]
    impl ExternalToolDelegate for Window {
        fn supports(&self, tool_name: &str) -> bool {
            tool_name == TOOL
        }

        async fn execute(
            &self,
            _: &str,
            _: &str,
            _: Value,
            _: CancellationToken,
        ) -> Result<ToolOutput, String> {
            Ok(ToolOutput::ok("window"))
        }
    }

    #[test]
    fn the_schema_is_the_windows_and_only_code_turns_get_it() {
        let (def, meta) = definition();
        assert_eq!(def.function.name, TOOL);
        assert!(def.function.description.contains("Three.js"));
        assert!(def.function.parameters["properties"]["path"].is_object());
        assert_eq!(meta.family, haruspex_core::tools::CODE_HELPER_FAMILY);
    }

    #[test]
    fn an_attached_window_runs_it() {
        let mut c = ctx(None);
        assert!(!window_runs_it(&c));
        c.external = Some(Arc::new(Window));
        assert!(window_runs_it(&c));
    }

    /// A real call: a box, built in the browser the user has, with the
    /// bundle `npm run build:three-kit` and the runner's build put in
    /// `static/helpers/`.
    ///
    /// ```text
    /// cargo test -p haruspex --lib check3d_live -- --ignored --nocapture
    /// ```
    #[tokio::test]
    #[ignore]
    async fn check3d_live_builds_a_box() {
        let static_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../static/helpers");
        for name in server::HELPER_SCRIPTS {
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
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("box.js"),
            "export default function build(THREE) {\n\
             const box = new THREE.Mesh(new THREE.BoxGeometry(1, 1, 1),\n\
             new THREE.MeshStandardMaterial({ color: 0x888888, name: 'Grey' }));\n\
             box.name = 'Box';\n box.position.y = 0.5;\n\
             const g = new THREE.Group(); g.name = 'Crate'; g.add(box); return g;\n}\n",
        )
        .unwrap();
        let out = run(
            &json!({ "path": "box.js" }),
            &ctx(Some(dir.path().into())),
            &chrome::ChromeRunner::new(browser),
            Arc::new(DiskAssets(static_dir)),
        )
        .await;
        println!("{}", out.content);
        assert!(!out.is_error, "{}", out.content);
        assert!(dir.path().join("box.glb").exists(), "the GLB is written");
        assert_eq!(out.model_images.len(), 1, "the reply has the sheet");
        assert!(out.model_images[0].data_url.starts_with("data:image/png"));
        // To look at the sheet: CHECK3D_SHEET_OUT=/some/sheet.png
        if let Ok(path) = std::env::var("CHECK3D_SHEET_OUT") {
            use base64::Engine;
            let b64 = out.model_images[0].data_url.split(',').nth(1).unwrap();
            let png = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .unwrap();
            std::fs::write(path, png).unwrap();
        }
    }

    #[test]
    fn it_is_offered_only_while_settings_has_the_3d_helper_on() {
        assert!(!helper_on(None));
        assert!(!helper_on(Some(&serde_json::json!({}))));
        assert!(!helper_on(Some(&serde_json::json!({ "3d": false }))));
        assert!(helper_on(Some(&serde_json::json!({ "3d": true }))));
    }
}
