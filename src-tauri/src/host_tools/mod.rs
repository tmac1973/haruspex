//! Headless `HostToolBridge` implementation exposing Rust-owned `src-tauri`
//! tools (PDFium/DOCX/XLSX readers, CalDAV/CardDAV, cameras, video probing and
//! project edits, the interactive shell, background commands/tasks and
//! sub-agent delegation) directly to `haruspex-core`, with no Desktop WebView.
//!
//! A tool belongs here only when Rust does all of what its schema says. One
//! that needs the WebView (a 3D render, a PTZ sweep, a compose window) is
//! hosted by the WebView instead and declared per turn: see
//! `src/lib/delegates/hostedTools.ts`.

pub mod check3d;
pub mod command_host;
pub mod dav_camera;
pub mod media;
pub mod schemas;
pub mod shell_interactive;

use std::sync::{Arc, Weak};

use async_trait::async_trait;
use haruspex_core::agent::AgentTurnConfig;
use haruspex_core::tools::{
    HeadlessInteractionDelegate, HostToolBridge, ToolDefinition, ToolExecContext, ToolMeta,
    ToolModeProfile, ToolOutput,
};
use haruspex_core::HaruspexCore;
use serde_json::{json, Value};

use crate::code_tools::background::CodeBgManager;
use crate::shell::ShellManager;
use crate::tasks::BackgroundTasks;
use shell_interactive::ShellInteractive;

/// Host-side bridge wired onto `HaruspexCore.tools` at startup.
pub struct TauriHostToolBridge {
    core: Weak<HaruspexCore>,
    shell: ShellInteractive<ShellManager>,
    code_bg: CodeBgManager,
    tasks: BackgroundTasks,
    /// The generation tools Rust runs when no window is there to.
    media: Option<media::HeadlessMedia>,
    /// `check_3d` in a headless browser when no window is there to run it.
    check3d: Option<Arc<check3d::HeadlessCheck3d>>,
}

impl TauriHostToolBridge {
    pub fn new(
        core: Weak<HaruspexCore>,
        shell: ShellManager,
        code_bg: CodeBgManager,
        tasks: BackgroundTasks,
    ) -> Self {
        Self {
            core,
            shell: ShellInteractive::new(shell),
            code_bg,
            tasks,
            media: None,
            check3d: None,
        }
    }

    /// Also make speech and music when no window is open (see [`media`]).
    pub fn with_media(mut self, app: tauri::AppHandle, db: haruspex_core::db::Database) -> Self {
        self.media = Some(media::HeadlessMedia::new(app, db));
        self
    }

    /// Also run `check_3d` when no window is open (see [`check3d`]).
    pub fn with_check3d(mut self, app: tauri::AppHandle, db: haruspex_core::db::Database) -> Self {
        self.check3d = Some(Arc::new(check3d::HeadlessCheck3d::new(app, db)));
        self
    }

    /// The 3D models job's judge, on `check_3d`'s browser (see [`check3d`]).
    pub fn model_judges(&self) -> Option<Arc<dyn haruspex_core::model_judge::ModelJudgeHost>> {
        self.check3d
            .clone()
            .map(|c| c as Arc<dyn haruspex_core::model_judge::ModelJudgeHost>)
    }

    /// Look for a browser now, so the first turn doesn't wait for it.
    pub fn warm_up(self: &Arc<Self>) {
        let bridge = Arc::downgrade(self);
        std::thread::spawn(move || {
            if let Some(check3d) = bridge.upgrade().as_ref().and_then(|b| b.check3d.as_ref()) {
                let _ = check3d.browser();
            }
        });
    }

    fn require_workdir(ctx: &ToolExecContext) -> Result<String, String> {
        ctx.workdir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .ok_or_else(|| "Error: this tool requires an active workspace directory".into())
    }

    async fn run_delegate(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        const SYSTEM_PROMPT: &str = "You are a focused Haruspex sub-agent. Complete the delegated subtask thoroughly using available tools and return a concise, verified report.";
        let Some(task) = args
            .get("task")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolOutput::err("Error: missing required argument 'task'");
        };
        let Some(core) = self.core.upgrade() else {
            return ToolOutput::err("Error: core runtime unavailable");
        };
        let descriptor =
            haruspex_core::inference::resolve_descriptor_from_db(&core.db, core.secrets.as_ref());
        let turn_id = format!("delegate-{}", uuid::Uuid::new_v4());
        let mut cfg = AgentTurnConfig::new(ctx.session_id.clone(), turn_id, descriptor);
        cfg.profile = ToolModeProfile::Code;
        cfg.workdir = ctx.workdir.clone();
        cfg.max_iterations = Some(
            args.get("max_iterations")
                .and_then(Value::as_u64)
                .map(|v| (v as u32).clamp(1, 20))
                .unwrap_or(8),
        );
        // Prevent unbounded recursion.
        cfg.denied_tools.insert("delegate".into());

        // No `ctx.external` for the sub-agent: that delegate is bound to the
        // turn that called us, and the tools it hosts ask the user things or
        // open windows, which a subtask never does. `None` leaves it the
        // WebView any unbound turn gets.
        match core
            .run_ephemeral(
                cfg,
                SYSTEM_PROMPT.to_string(),
                task.to_string(),
                Arc::new(HeadlessInteractionDelegate),
                None,
                ctx.cancel.clone(),
            )
            .await
        {
            Ok(res) => ToolOutput::ok(res.final_answer),
            Err(e) => ToolOutput::err(format!("Error in delegated subtask: {e}")),
        }
    }
}

#[async_trait]
impl HostToolBridge for TauriHostToolBridge {
    fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        let mut tools = schemas::all_host_tool_definitions();
        if let Some(media) = &self.media {
            tools.extend(media.definitions());
        }
        if let Some(check3d) = &self.check3d {
            tools.extend(check3d.definitions());
        }
        tools
    }

    async fn execute(&self, name: &str, args: Value, ctx: &ToolExecContext) -> Option<ToolOutput> {
        if let Some(out) = dav_camera::execute_dav_or_camera(name, args.clone(), ctx).await {
            return Some(out);
        }
        if let Some(out) = self.shell.execute(name, &args, ctx).await {
            return Some(out);
        }
        if let Some(media) = &self.media {
            if let Some(out) = media.execute(name, &args, ctx).await {
                return Some(out);
            }
        }

        if let Some(check3d) = &self.check3d {
            if let Some(out) = check3d.execute(name, &args, ctx).await {
                return Some(out);
            }
        }

        match name {
            // --- Document readers ---
            "fs_read_pdf" => {
                let wd = match Self::require_workdir(ctx) {
                    Ok(w) => w,
                    Err(e) => return Some(ToolOutput::err(e)),
                };
                let Some(path) = args.get("path").and_then(Value::as_str).map(String::from) else {
                    return Some(ToolOutput::err("Error: missing required argument 'path'"));
                };
                Some(
                    match crate::fs_tools::pdf_read::fs_read_pdf(wd, path).await {
                        Ok(text) => ToolOutput::ok(text),
                        Err(e) => ToolOutput::err(e),
                    },
                )
            }
            "fs_read_docx" => {
                let wd = match Self::require_workdir(ctx) {
                    Ok(w) => w,
                    Err(e) => return Some(ToolOutput::err(e)),
                };
                let Some(path) = args.get("path").and_then(Value::as_str).map(String::from) else {
                    return Some(ToolOutput::err("Error: missing required argument 'path'"));
                };
                Some(match crate::fs_tools::docx::fs_read_docx(wd, path).await {
                    Ok(text) => ToolOutput::ok(text),
                    Err(e) => ToolOutput::err(e),
                })
            }
            "fs_read_xlsx" => {
                let wd = match Self::require_workdir(ctx) {
                    Ok(w) => w,
                    Err(e) => return Some(ToolOutput::err(e)),
                };
                let Some(path) = args.get("path").and_then(Value::as_str).map(String::from) else {
                    return Some(ToolOutput::err("Error: missing required argument 'path'"));
                };
                let sheet = args.get("sheet").and_then(Value::as_str).map(String::from);
                Some(
                    match crate::fs_tools::xlsx::fs_read_xlsx(wd, path, sheet).await {
                        Ok(csv) => ToolOutput::ok(csv),
                        Err(e) => ToolOutput::err(e),
                    },
                )
            }

            "fs_download_url" => {
                let wd = match Self::require_workdir(ctx) {
                    Ok(w) => w,
                    Err(e) => return Some(ToolOutput::err(e)),
                };
                let (Some(url), Some(path)) = (
                    args.get("url").and_then(Value::as_str),
                    args.get("path").and_then(Value::as_str),
                ) else {
                    return Some(ToolOutput::err(
                        "Error: fs_download_url requires 'url' and 'path'",
                    ));
                };
                // A bare host is taken as https, as a browser's address bar does.
                let url = if url.contains("://") {
                    url.to_string()
                } else {
                    format!("https://{url}")
                };
                // Never overwrites: the model picks another path for a name that is taken.
                Some(
                    match crate::fs_tools::download::fs_download_url(
                        wd,
                        url,
                        path.to_string(),
                        Some(false),
                    )
                    .await
                    {
                        Ok(message) => ToolOutput::ok(message),
                        Err(e) => ToolOutput::err(e),
                    },
                )
            }

            // --- Video tools ---
            "video_probe" => {
                let wd = match Self::require_workdir(ctx) {
                    Ok(w) => w,
                    Err(e) => return Some(ToolOutput::err(e)),
                };
                let overrides = dav_camera::video_binary_overrides(ctx);
                if let Some(path) = args.get("path").and_then(Value::as_str).map(String::from) {
                    Some(
                        match crate::video::commands::video_probe_file(
                            wd,
                            path,
                            String::new(),
                            String::new(),
                            overrides,
                        )
                        .await
                        {
                            Ok(info) => ToolOutput::ok(
                                serde_json::to_string_pretty(&info).unwrap_or_else(|_| "{}".into()),
                            ),
                            Err(e) => ToolOutput::err(e),
                        },
                    )
                } else {
                    let episode = args
                        .get("episode")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    Some(
                        match crate::video::commands::video_probe_folder(wd, episode, overrides)
                            .await
                        {
                            Ok(info) => ToolOutput::ok(
                                serde_json::to_string_pretty(&info).unwrap_or_else(|_| "{}".into()),
                            ),
                            Err(e) => ToolOutput::err(e),
                        },
                    )
                }
            }
            "video_project_read" => {
                let wd = match Self::require_workdir(ctx) {
                    Ok(w) => w,
                    Err(e) => return Some(ToolOutput::err(e)),
                };
                let episode = args
                    .get("episode")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let project = args
                    .get("project")
                    .and_then(Value::as_str)
                    .map(String::from);
                Some(
                    match crate::video::commands::video_project_summary(wd, episode, project).await
                    {
                        Ok(s) => ToolOutput::ok(
                            serde_json::to_string_pretty(&s).unwrap_or_else(|_| "{}".into()),
                        ),
                        Err(e) => ToolOutput::err(e),
                    },
                )
            }
            "video_cut" => {
                let wd = match Self::require_workdir(ctx) {
                    Ok(w) => w,
                    Err(e) => return Some(ToolOutput::err(e)),
                };
                let episode = args
                    .get("episode")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let spec: crate::video::project::CutSpec = match serde_json::from_value(
                    args.get("spec").cloned().unwrap_or(Value::Null),
                ) {
                    Ok(v) => v,
                    Err(e) => return Some(ToolOutput::err(format!("Invalid cut spec: {e}"))),
                };
                let settings = crate::video::project::VideoSettings::default();
                Some(
                    match crate::video::commands::video_project_cut(wd, episode, spec, settings)
                        .await
                    {
                        Ok(res) => ToolOutput::ok(
                            serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into()),
                        ),
                        Err(e) => ToolOutput::err(e),
                    },
                )
            }
            "video_edit" => {
                let wd = match Self::require_workdir(ctx) {
                    Ok(w) => w,
                    Err(e) => return Some(ToolOutput::err(e)),
                };
                let episode = args
                    .get("episode")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let project = args
                    .get("project")
                    .and_then(Value::as_str)
                    .map(String::from);
                let op: crate::video::project::ProjectOp =
                    match serde_json::from_value(args.get("op").cloned().unwrap_or(Value::Null)) {
                        Ok(v) => v,
                        Err(e) => return Some(ToolOutput::err(format!("Invalid edit op: {e}"))),
                    };
                let settings = crate::video::project::VideoSettings::default();
                Some(
                    match crate::video::commands::video_project_op(
                        wd, episode, project, op, settings,
                    )
                    .await
                    {
                        Ok(res) => ToolOutput::ok(
                            serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into()),
                        ),
                        Err(e) => ToolOutput::err(e),
                    },
                )
            }

            // --- Background commands & tasks ---
            "command_output" => {
                if let Some(id) = args.get("id").and_then(Value::as_str) {
                    let bytes = args.get("bytes").and_then(Value::as_u64);
                    Some(match self.code_bg.tail(id, bytes) {
                        Ok(out) => ToolOutput::ok(out),
                        Err(e) => ToolOutput::err(e),
                    })
                } else {
                    let list = self.code_bg.status(None);
                    Some(ToolOutput::ok(
                        serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()),
                    ))
                }
            }
            "command_stop" => {
                let Some(id) = args.get("id").and_then(Value::as_str) else {
                    return Some(ToolOutput::err("Error: missing required argument 'id'"));
                };
                Some(match self.code_bg.stop(id).await {
                    Ok(()) => ToolOutput::ok(format!("Stopped background command '{id}'.")),
                    Err(e) => ToolOutput::err(e),
                })
            }
            "task_status" => {
                if let Some(id) = args.get("id").and_then(Value::as_str) {
                    Some(match self.tasks.get(id) {
                        Some(t) => ToolOutput::ok(
                            serde_json::to_string_pretty(&t).unwrap_or_else(|_| "{}".into()),
                        ),
                        None => ToolOutput::err(format!("Task '{id}' not found.")),
                    })
                } else {
                    let list = self.tasks.list(None);
                    Some(ToolOutput::ok(
                        serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()),
                    ))
                }
            }
            "task_cancel" => {
                let Some(id) = args.get("id").and_then(Value::as_str) else {
                    return Some(ToolOutput::err("Error: missing required argument 'id'"));
                };
                let ok = self.tasks.cancel(id);
                Some(ToolOutput::ok(
                    json!({ "id": id, "cancelled": ok }).to_string(),
                ))
            }

            // --- Sub-agent delegation ---
            "delegate" => Some(self.run_delegate(args, ctx).await),
            _ => None,
        }
    }
}
