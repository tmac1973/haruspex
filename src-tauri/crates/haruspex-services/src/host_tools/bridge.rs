//! The `HostToolBridge` core calls for tools Rust runs on this computer
//! (PDFium/DOCX/XLSX readers, CalDAV/CardDAV, cameras, generation and video
//! tools, office writers, `check_3d`, the interactive shell, background
//! commands and tasks, and sub-agent delegation), with no window. The desktop
//! app and the server each build one with their own hosts.
//!
//! A tool belongs here only when Rust does all of what its schema says. One
//! that needs the WebView (a 3D render, a PTZ sweep, a compose window) is
//! hosted by the WebView instead and declared per turn: see
//! `src/lib/delegates/hostedTools.ts`.

use std::sync::{Arc, Weak};

use async_trait::async_trait;
use haruspex_core::tools::{HostToolBridge, ToolDefinition, ToolExecContext, ToolMeta, ToolOutput};
use haruspex_core::HaruspexCore;
use serde_json::{json, Value};

use super::shell_interactive::ShellInteractive;
use super::{bg_commands, check3d, dav_camera, media, office, pdf_pages, schemas};
use crate::command_run::background::CodeBgManager;
use crate::shell::ShellManager;
use crate::tasks::BackgroundTasks;

/// Host-side bridge wired onto `HaruspexCore.tools` at startup.
pub struct HostTools {
    core: Weak<HaruspexCore>,
    shell: ShellInteractive<ShellManager>,
    code_bg: CodeBgManager,
    tasks: BackgroundTasks,
    /// The generation tools Rust runs when no window is there to.
    media: Option<media::HeadlessMedia>,
    /// `check_3d` in a headless browser when no window is there to run it.
    check3d: Option<Arc<check3d::HeadlessCheck3d>>,
    /// The office writers on the bundled Node when no window is there.
    office: Option<office::HeadlessOffice>,
    /// Looking at footage when no window is there.
    video: Option<media::video_look::HeadlessVideo>,
    /// `show_preview` when no window is there, on a host that serves
    /// previews to a browser.
    preview: Option<crate::preview::tool::HeadlessPreview>,
}

impl HostTools {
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
            office: None,
            video: None,
            preview: None,
        }
    }

    /// Also make pictures, clips, speech and music, and look at footage,
    /// when no window is open (see [`media`]).
    pub fn with_media(mut self, host: media::MediaHost, db: haruspex_core::db::InstanceDb) -> Self {
        self.video = Some(media::video_look::HeadlessVideo::new(
            host.clone(),
            db.clone(),
        ));
        self.media = Some(media::HeadlessMedia::new(host, db));
        self
    }

    /// Also build documents, spreadsheets and decks when no window is open
    /// (see [`office`]).
    pub fn with_office(mut self, host: office::OfficeHost) -> Self {
        self.office = Some(office::HeadlessOffice::new(host));
        self
    }

    /// Also run `check_3d` when no window is open (see [`check3d`]).
    pub fn with_check3d(mut self, check3d: check3d::HeadlessCheck3d) -> Self {
        self.check3d = Some(Arc::new(check3d));
        self
    }

    /// Also serve `show_preview`'s pages when no window is open (see
    /// [`crate::preview::tool`]).
    pub fn with_preview(mut self, server: crate::preview::PreviewServer) -> Self {
        self.preview = Some(crate::preview::tool::HeadlessPreview::new(server));
        self
    }

    /// The 3D models job's judge, on `check_3d`'s browser (see [`check3d`]).
    pub fn model_judges(&self) -> Option<Arc<dyn haruspex_core::model_judge::ModelJudgeHost>> {
        self.check3d
            .clone()
            .map(|c| c as Arc<dyn haruspex_core::model_judge::ModelJudgeHost>)
    }

    /// The headless `check_3d`, when the app runs one.
    pub fn check3d(&self) -> Option<&Arc<check3d::HeadlessCheck3d>> {
        self.check3d.as_ref()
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

    /// `delegate`: a read subtask on the turn's own model (`code::subtasks`).
    async fn run_delegate(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(core) = self.core.upgrade() else {
            return ToolOutput::err("Error: core runtime unavailable");
        };
        haruspex_core::code::subtasks::execute_delegate(&core, &args, ctx).await
    }

    /// `delegate_3d`: one 3D asset, handed to the 3D delegate's own model
    /// (`code::delegate_3d`).
    async fn run_delegate_3d(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(core) = self.core.upgrade() else {
            return ToolOutput::err("Error: core runtime unavailable");
        };
        haruspex_core::code::delegate_3d::execute_delegate_3d(&core, &args, ctx).await
    }
}

#[async_trait]
impl HostToolBridge for HostTools {
    fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        let mut tools = schemas::all_host_tool_definitions();
        tools.extend(pdf_pages::definitions());
        if let Some(media) = &self.media {
            tools.extend(media.definitions());
        }
        if let Some(check3d) = &self.check3d {
            tools.extend(check3d.definitions());
        }
        if let Some(office) = &self.office {
            tools.extend(office.definitions());
        }
        if let Some(video) = &self.video {
            tools.extend(video.definitions());
        }
        if let Some(preview) = &self.preview {
            tools.extend(preview.definitions());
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
        if let Some(out) = pdf_pages::execute(name, &args, ctx).await {
            return Some(out);
        }
        if let Some(media) = &self.media {
            if let Some(out) = media.execute(name, &args, ctx).await {
                return Some(out);
            }
        }
        if let Some(office) = &self.office {
            if let Some(out) = office.execute(name, &args, ctx).await {
                return Some(out);
            }
        }
        if let Some(video) = &self.video {
            if let Some(out) = video.execute(name, &args, ctx).await {
                return Some(out);
            }
        }

        if let Some(check3d) = &self.check3d {
            if let Some(out) = check3d.execute(name, &args, ctx).await {
                return Some(out);
            }
        }
        if let Some(preview) = &self.preview {
            if let Some(out) = preview.execute(name, &args, ctx).await {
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

            // --- Background commands & tasks ---
            "command_output" => Some(bg_commands::command_output(&self.code_bg, &args, ctx)),
            "command_stop" => Some(bg_commands::command_stop(&self.code_bg, &args, ctx).await),
            "task_status" => {
                if let Some(id) = args.get("id").and_then(Value::as_str) {
                    Some(match self.tasks.for_user(ctx.user_id()).get(id) {
                        Some(t) => ToolOutput::ok(
                            serde_json::to_string_pretty(&t).unwrap_or_else(|_| "{}".into()),
                        ),
                        None => ToolOutput::err(format!("Task '{id}' not found.")),
                    })
                } else {
                    let list = self.tasks.for_user(ctx.user_id()).list(None);
                    Some(ToolOutput::ok(
                        serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()),
                    ))
                }
            }
            "task_cancel" => {
                let Some(id) = args.get("id").and_then(Value::as_str) else {
                    return Some(ToolOutput::err("Error: missing required argument 'id'"));
                };
                let ok = self.tasks.for_user(ctx.user_id()).cancel(id);
                Some(ToolOutput::ok(
                    json!({ "id": id, "cancelled": ok }).to_string(),
                ))
            }

            // --- Sub-agent delegation ---
            "delegate" => Some(self.run_delegate(args, ctx).await),
            "delegate_3d" => Some(self.run_delegate_3d(args, ctx).await),
            _ => None,
        }
    }
}
