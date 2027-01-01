//! `check_3d` with no window open.
//!
//! The window runs `check_3d` itself (`src/lib/agent/tools/check-3d.ts`),
//! and while one is attached to a turn it still does. With none (a Code turn
//! from another device, a job, the app in the tray) the same TypeScript runs
//! in a headless Chromium-family browser the user already has (see
//! `proxy::browser`): the app serves it a page ([`server`]), opens the page,
//! waits for `window.__hxCheck3dReady`, and calls `window.__hxCheck3d`.
//!
//! A turn no window started (a job, a turn from another device) still runs
//! `check_3d` in the main window while it is open ([`Check3dWindow`]), and
//! in the headless browser only when it isn't, so a machine with no
//! Chromium-family browser can check models while the app is open.
//!
//! One browser runs for one call, and is closed when the call ends or the
//! turn is stopped. None is kept warm: a call already takes seconds, and an
//! idle browser holds hundreds of MB.
//!
//! `haruspex-server` has no window, so there the Chromium that the Browser
//! (Playwright) MCP server downloaded stands in when nothing is installed
//! ([`HeadlessCheck3d::with_playwright`]). Its container image has a Chromium
//! for searches, but that one can't draw WebGL there, so it doesn't count.
//!
//! The tool is offered while the main window is open or a browser is found.
//! Without either, a call says the window or a browser is needed. Settings → Code → Helpers → 3D
//! is the core's to apply (`settings_gates::code_helpers_switched_off`): a
//! Code turn gets the tool while it is on, a job whenever its list names it.
//!
//! The 3D models job's judge runs on the same page ([`judge`]), and keeps
//! its browser for the run.

mod chrome;
pub mod judge;
mod playwright;
pub mod server;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use haruspex_core::db::InstanceDb;
use haruspex_core::tools::{ToolDefinition, ToolExecContext, ToolMeta, ToolOutput};
use serde_json::{json, Value};

use crate::proxy::browser::DetectedBrowser;
use crate::sync_util::LockExt;
use server::{Check3dServer, HelperAssets, ServerConfig, READ_ONLY_REFUSAL};

pub const TOOL: &str = "check_3d";

/// The schema the window's tool has.
const SCHEMA: &str = include_str!("../../../../../../src/lib/helpers/three/check3dTool.json");

/// How long the page may take to load its scripts and say it is ready.
const READY_TIMEOUT: Duration = Duration::from_secs(30);

/// How long one call may take once it starts. A build alone may take 45 s
/// (`runModule.ts`), and the sheets are drawn on the CPU after it.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(4 * 60);

/// How long a tab may take to open.
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// What a call says when it can't run here.
const NO_BROWSER: &str = "Error: check_3d needs the Haruspex window open, or a Chromium-family browser (Chrome, Chromium, Brave or Edge) installed.";

/// [`NO_BROWSER`] where there is no window to open.
const NO_BROWSER_ON_SERVER: &str = "Error: check_3d needs a Chromium-family browser on the server. An admin can add Browser (Playwright) in Settings → MCP servers, which downloads one.";

/// Whether the model is given the sheet. Always: the turn loop drops the
/// picture for a model that can't see (`agent::iteration`), as it does for
/// the window's tool, which also attaches it unless told otherwise.
const CAN_SEE: bool = true;

/// A page in a browser that runs scripts.
#[async_trait]
pub trait Page: Send {
    /// Load `url`.
    async fn open(&mut self, url: &str) -> Result<(), String>;
    /// Evaluate `expression`, waiting for the promise it returns; its value.
    async fn evaluate(&mut self, expression: &str, timeout: Duration) -> Result<Value, String>;
    /// Close the page and the browser.
    async fn close(self: Box<Self>);
}

/// Starts a browser for one call.
#[async_trait]
pub trait PageRunner: Send + Sync {
    async fn start(&self) -> Result<Box<dyn Page>, String>;
}

/// The main window, as `check_3d` for a turn it didn't start sees it.
#[async_trait]
pub trait Check3dWindow: Send + Sync {
    /// Whether the main window is open and listening for tool calls.
    fn open(&self) -> bool;
    /// Run the call in the main window, in `workdir`. `Err` when it failed
    /// there; check [`Check3dWindow::open`] to tell a closed window apart.
    async fn run(
        &self,
        session_id: &str,
        args: &Value,
        workdir: &str,
        cancel: haruspex_core::inference::CancellationToken,
    ) -> Result<ToolOutput, String>;
}

/// `check_3d` for turns with no window, and the models job's judge.
pub struct HeadlessCheck3d {
    db: InstanceDb,
    assets: Arc<dyn HelperAssets>,
    /// The browser found, by the override it was looked for with.
    found: Mutex<Option<(String, Option<DetectedBrowser>)>>,
    /// The MCP servers' folder, where Playwright's Chromium may be.
    playwright_root: Option<PathBuf>,
    /// Playwright's Chromium as last checked, by its path; `None` when that
    /// one doesn't run.
    playwright: Mutex<Option<(PathBuf, Option<DetectedBrowser>)>>,
    /// The main window, once the app has one to offer.
    window: std::sync::OnceLock<Arc<dyn Check3dWindow>>,
}

/// Whether an installed browser can draw the model. The container image's
/// Chromium, Debian's, crashes on WebGL there (#2239); one the user set the
/// path of is theirs to choose.
fn can_draw(browser: &DetectedBrowser, in_image: bool) -> bool {
    !in_image || browser.from_override
}

impl HeadlessCheck3d {
    pub fn new(assets: Arc<dyn HelperAssets>, db: InstanceDb) -> Self {
        Self {
            db,
            assets,
            found: Mutex::new(None),
            playwright_root: None,
            playwright: Mutex::new(None),
            window: std::sync::OnceLock::new(),
        }
    }

    /// With no browser installed, use the one the Browser (Playwright) MCP
    /// server downloaded under `servers_root` (`<data>/mcp/servers`).
    pub fn with_playwright(mut self, servers_root: PathBuf) -> Self {
        self.playwright_root = Some(servers_root);
        self
    }

    /// Run calls in the main window while it is open.
    pub fn set_window(&self, window: Arc<dyn Check3dWindow>) {
        let _ = self.window.set(window);
    }

    fn window_open(&self) -> Option<&Arc<dyn Check3dWindow>> {
        self.window.get().filter(|w| w.open())
    }

    /// The browser to run: an installed one, or else Playwright's.
    pub fn browser(&self) -> Option<DetectedBrowser> {
        let in_image = self.playwright_root.is_some() && crate::command_sandbox::in_container();
        self.installed_browser()
            .filter(|b| can_draw(b, in_image))
            .or_else(|| self.playwright_browser())
    }

    /// Playwright's Chromium, looked for every time, since an admin may add
    /// or remove it while the server runs, and checked once.
    fn playwright_browser(&self) -> Option<DetectedBrowser> {
        let program = playwright::find(self.playwright_root.as_deref()?)?;
        let mut checked = self.playwright.lock_or_recover();
        if let Some((path, browser)) = checked.as_ref() {
            if *path == program {
                return browser.clone();
            }
        }
        let browser = match crate::proxy::browser::detect::verify(&program) {
            Ok(version) => Some(DetectedBrowser {
                path: program.display().to_string(),
                version,
                from_override: false,
                override_error: None,
            }),
            Err(e) => {
                log::warn!("check_3d: Playwright's Chromium doesn't run: {e}");
                None
            }
        };
        *checked = Some((program, browser.clone()));
        browser
    }

    /// An installed browser, looked for again only when Settings → Network's
    /// browser path changes.
    fn installed_browser(&self) -> Option<DetectedBrowser> {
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

    /// The schema, while the main window or a browser is there to run it.
    /// Which turns get it is the core's to say (see the module's doc).
    pub fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        if self.window_open().is_none() && self.browser().is_none() {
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
        if let Some(window) = self.window_open() {
            if let Some(out) = run_in_window(window.as_ref(), args, ctx).await {
                return Some(out);
            }
        }
        let Some(browser) = self.browser() else {
            return Some(ToolOutput::err(match self.playwright_root {
                Some(_) => NO_BROWSER_ON_SERVER,
                None => NO_BROWSER,
            }));
        };
        let runner = chrome::ChromeRunner::new(browser);
        Some(run(args, ctx, &runner, self.assets.clone()).await)
    }
}

/// The call in the main window, or `None` when the window closed before it
/// answered, for the headless browser to take it.
async fn run_in_window(
    window: &dyn Check3dWindow,
    args: &Value,
    ctx: &ToolExecContext,
) -> Option<ToolOutput> {
    if ctx.read_only {
        return Some(ToolOutput::err(format!("Error: {READ_ONLY_REFUSAL}")));
    }
    let Some(workdir) = ctx.workdir.as_ref() else {
        return Some(ToolOutput::err("Error: check_3d needs a working folder."));
    };
    let workdir = workdir.to_string_lossy();
    match window
        .run(&ctx.session_id, args, &workdir, ctx.cancel.clone())
        .await
    {
        Ok(out) => Some(out),
        Err(_) if ctx.cancel.is_cancelled() => Some(cancelled()),
        Err(_) if !window.open() => None,
        Err(e) => Some(ToolOutput::err(format!("Error: {e}"))),
    }
}

/// Whether a window attached to the turn runs `check_3d`: it does, with
/// its own settings and limits, whenever it can.
fn window_runs_it(ctx: &ToolExecContext) -> bool {
    ctx.external.as_ref().is_some_and(|ext| ext.supports(TOOL))
}

/// The tool's schema and metadata: a Code helper, so Code and job turns only.
pub fn definition() -> (ToolDefinition, ToolMeta) {
    let schema: Value = serde_json::from_str(SCHEMA).expect("check3dTool.json is JSON");
    let description = schema["description"].as_str().unwrap_or_default();
    (
        ToolDefinition::function(TOOL, description, schema["parameters"].clone()),
        ToolMeta {
            name: TOOL.into(),
            family: haruspex_core::tools::CODE_HELPER_FAMILY.into(),
            deferred_on_lean: false,
            parallel_safe: false,
        },
    )
}

/// One call: serve the page, run it in a browser from `runner`, and turn its
/// answer into the tool's output.
pub async fn run(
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
    // `verdict: true` (the 3D delegate's final check) wants the reply as
    // data, and no sheet for the model.
    let verdict = args.get("verdict").and_then(Value::as_bool) == Some(true);
    let mut call = args.clone();
    if let Some(obj) = call.as_object_mut() {
        obj.remove("verdict");
    }
    let answer = tokio::select! {
        answer = drive(page.as_mut(), &url, &call, &cwd, CAN_SEE && !verdict) => Some(answer),
        _ = cancel.cancelled() => None,
    };
    page.close().await;
    drop(server);
    match answer {
        Some(Ok(value)) if verdict => verdict_output(value),
        Some(Ok(value)) => output_of(value, &sheet_label(args), CAN_SEE),
        Some(Err(e)) => ToolOutput::err(format!("Error: {e}")),
        None => cancelled(),
    }
}

fn cancelled() -> ToolOutput {
    ToolOutput::err("Error: check_3d was stopped.")
}

/// Open the page and wait for it to be ready.
pub async fn open_ready(page: &mut dyn Page, url: &str) -> Result<(), String> {
    page.open(url).await?;
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        let ready = page
            .evaluate("window.__hxCheck3dReady === true", Duration::from_secs(5))
            .await;
        if matches!(ready, Ok(Value::Bool(true))) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("the 3D page did not start in the headless browser.".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Open the page, wait for it to be ready and make the call.
async fn drive(
    page: &mut dyn Page,
    url: &str,
    args: &Value,
    cwd: &str,
    can_see: bool,
) -> Result<Value, String> {
    open_ready(page, url).await?;
    let opts = json!({ "cwd": cwd, "canSee": can_see });
    let expression = format!("window.__hxCheck3d({args}, {opts})");
    page.evaluate(&expression, CALL_TIMEOUT).await
}

/// What the sheet is listed under for the model: the file the call checked
/// (`check3dFile` in `3d_model_checker_core`'s `three/output.ts`, near enough).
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
/// The page's reply as data, for `verdict: true`: `{ ok, text, problems,
/// png }`, or the error.
fn verdict_output(value: Value) -> ToolOutput {
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return ToolOutput::err(format!("Error: {error}"));
    }
    if value.get("text").and_then(Value::as_str).is_none() {
        return ToolOutput::err("Error: the 3D page gave no report.");
    }
    ToolOutput::ok(
        json!({
            "ok": value.get("ok").and_then(Value::as_bool).unwrap_or(false),
            "text": value["text"],
            "problems": value.get("problems").cloned().unwrap_or_else(|| json!([])),
            "png": value.get("png").cloned().unwrap_or(Value::Null),
        })
        .to_string(),
    )
}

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

    #[test]
    fn the_images_own_chromium_is_passed_over_unless_it_was_chosen() {
        let chromium = |from_override| DetectedBrowser {
            path: "/usr/bin/chromium".into(),
            version: "Chromium 156.0.8078.159".into(),
            from_override,
            override_error: None,
        };
        assert!(!can_draw(&chromium(false), true));
        assert!(can_draw(&chromium(true), true));
        assert!(can_draw(&chromium(false), false));
    }

    struct NoAssets;

    impl HelperAssets for NoAssets {
        fn get(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
    }

    fn ctx(workdir: Option<PathBuf>) -> ToolExecContext {
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            skills: None,
            session_id: "s".into(),
            turn_id: "t".into(),
            profile: ToolModeProfile::Code,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir,
            db: None,
            user_db: None,
            user_paths: None,
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            screen: Arc::new(NoopScreenCaptureService),
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            cancel: CancellationToken::new(),
        }
    }

    /// A main window that answers as told, and may close while it runs.
    struct FakeWindow {
        open: AtomicBool,
        answer: Result<ToolOutput, String>,
        /// Close before answering.
        closes: bool,
        runs: Mutex<Vec<(String, Value, String)>>,
    }

    impl FakeWindow {
        fn answering(answer: Result<ToolOutput, String>) -> Self {
            Self {
                open: AtomicBool::new(true),
                answer,
                closes: false,
                runs: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl Check3dWindow for FakeWindow {
        fn open(&self) -> bool {
            self.open.load(Ordering::SeqCst)
        }

        async fn run(
            &self,
            session_id: &str,
            args: &Value,
            workdir: &str,
            _: CancellationToken,
        ) -> Result<ToolOutput, String> {
            self.runs.lock_or_recover().push((
                session_id.to_string(),
                args.clone(),
                workdir.to_string(),
            ));
            if self.closes {
                self.open.store(false, Ordering::SeqCst);
                return Err("The window running this tool was closed".into());
            }
            self.answer.clone()
        }
    }

    #[tokio::test]
    async fn a_turn_no_window_started_runs_in_the_open_window() {
        let window = FakeWindow::answering(Ok(ToolOutput::ok("Done.")));
        let mut c = ctx(Some(PathBuf::from("/proj")));
        c.session_id = "job-72-run-4132".into();
        let out = run_in_window(&window, &json!({ "path": "crate.js" }), &c)
            .await
            .expect("the window answered");
        assert_eq!(out.content, "Done.");
        let runs = window.runs.lock_or_recover();
        assert_eq!(runs[0].0, "job-72-run-4132");
        assert_eq!(runs[0].1["path"], "crate.js");
        assert_eq!(runs[0].2, "/proj");
    }

    #[tokio::test]
    async fn a_window_that_closes_mid_call_leaves_it_to_the_browser() {
        let mut window = FakeWindow::answering(Ok(ToolOutput::ok("never")));
        window.closes = true;
        let out = run_in_window(&window, &json!({}), &ctx(Some(PathBuf::from("/proj")))).await;
        assert!(out.is_none());
    }

    #[tokio::test]
    async fn a_failure_in_an_open_window_stands() {
        let window = FakeWindow::answering(Err("build() threw".into()));
        let out = run_in_window(&window, &json!({}), &ctx(Some(PathBuf::from("/proj"))))
            .await
            .unwrap();
        assert!(out.is_error);
        assert!(out.content.contains("build() threw"), "{}", out.content);
    }

    #[tokio::test]
    async fn a_read_only_turn_or_one_with_no_folder_never_reaches_the_window() {
        let window = FakeWindow::answering(Ok(ToolOutput::ok("Done.")));
        let mut c = ctx(Some(PathBuf::from("/proj")));
        c.read_only = true;
        assert!(
            run_in_window(&window, &json!({}), &c)
                .await
                .unwrap()
                .is_error
        );
        assert!(
            run_in_window(&window, &json!({}), &ctx(None))
                .await
                .unwrap()
                .is_error
        );
        assert!(window.runs.lock_or_recover().is_empty());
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
        let static_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../static/helpers");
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
}
