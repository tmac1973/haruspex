//! Headless `HostToolBridge` implementation exposing Rust-owned `src-tauri`
//! tools (PDFium/DOCX/XLSX, CalDAV/CardDAV, camera, video/whisper/voices,
//! interactive shell, background commands/tasks, 3D/assets & sub-agent delegation)
//! directly to `haruspex-core` without requiring a Desktop WebView.

pub mod dav_camera;
pub mod schemas;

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

/// Host-side bridge wired onto `HaruspexCore.tools` at startup.
pub struct TauriHostToolBridge {
    core: Weak<HaruspexCore>,
    shell: ShellManager,
    code_bg: CodeBgManager,
    tasks: BackgroundTasks,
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
            shell,
            code_bg,
            tasks,
        }
    }

    fn require_workdir(ctx: &ToolExecContext) -> Result<String, String> {
        ctx.workdir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .ok_or_else(|| "Error: this tool requires an active workspace directory".into())
    }

    async fn run_delegate(
        &self,
        args: Value,
        ctx: &ToolExecContext,
        system_prompt: &str,
    ) -> ToolOutput {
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
        cfg.max_iterations = args
            .get("max_iterations")
            .and_then(Value::as_u64)
            .map(|v| (v as u32).clamp(1, 20))
            .unwrap_or(8);
        // Prevent unbounded recursion.
        cfg.denied_tools.insert("delegate".into());
        cfg.denied_tools.insert("delegate_3d".into());

        match core
            .run_ephemeral(
                cfg,
                system_prompt.to_string(),
                task.to_string(),
                Arc::new(HeadlessInteractionDelegate),
                ctx.external.clone(),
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
        schemas::all_host_tool_definitions()
    }

    async fn execute(&self, name: &str, args: Value, ctx: &ToolExecContext) -> Option<ToolOutput> {
        if let Some(out) = dav_camera::execute_dav_or_camera(name, args.clone(), ctx).await {
            return Some(out);
        }

        match name {
            // --- Document readers ---
            "fs_read_pdf" | "fs_read_pdf_pages" => {
                let wd = match Self::require_workdir(ctx) {
                    Ok(w) => w,
                    Err(e) => return Some(ToolOutput::err(e)),
                };
                let Some(path) = args.get("path").and_then(Value::as_str).map(String::from) else {
                    return Some(ToolOutput::err("Error: missing required argument 'path'"));
                };
                Some(match crate::fs_tools::pdf_read::fs_read_pdf(wd, path).await {
                    Ok(text) => ToolOutput::ok(text),
                    Err(e) => ToolOutput::err(e),
                })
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
                Some(match crate::fs_tools::xlsx::fs_read_xlsx(wd, path, sheet).await {
                    Ok(csv) => ToolOutput::ok(csv),
                    Err(e) => ToolOutput::err(e),
                })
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
                let project = args.get("project").and_then(Value::as_str).map(String::from);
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
                let project = args.get("project").and_then(Value::as_str).map(String::from);
                let op: crate::video::project::ProjectOp = match serde_json::from_value(
                    args.get("op").cloned().unwrap_or(Value::Null),
                ) {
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
            "video_render"
            | "video_normalize"
            | "video_captions"
            | "video_chapters"
            | "video_frames"
            | "video_scenes"
            | "video_silences"
            | "video_speech_edits"
            | "video_still"
            | "video_thumbnail"
            | "video_transcribe"
            | "transcribe_audio"
            | "voice_from_clip"
            | "camera_listen" => {
                // Delegate to Desktop WebView tool executor if attached (which manages
                // whisper lease / progress bars / full options), or report clear status.
                if let Some(ext) = &ctx.external {
                    let mut forwarded = args;
                    if let (Some(dir), Some(map)) = (&ctx.workdir, forwarded.as_object_mut()) {
                        map.insert(
                            "__haruspex_workdir".into(),
                            Value::String(dir.to_string_lossy().into_owned()),
                        );
                    }
                    Some(
                        match ext
                            .execute(&ctx.session_id, name, forwarded, ctx.cancel.clone())
                            .await
                        {
                            Ok(out) => out,
                            Err(e) => ToolOutput::err(format!("Error running {name}: {e}")),
                        },
                    )
                } else {
                    Some(ToolOutput::err(format!(
                        "Tool '{name}' requires active media/whisper runtime or Desktop session."
                    )))
                }
            }

            // --- Interactive Shell PTY ---
            "shell_read" => {
                let sid = args
                    .get("session_id")
                    .and_then(Value::as_u64)
                    .or_else(|| ctx.session_id.parse::<u64>().ok())
                    .unwrap_or(0) as u32;
                let from = args.get("from").and_then(Value::as_u64).unwrap_or(0);
                Some(match self.shell.read_output_since(sid, from, 8192) {
                    Ok(txt) => ToolOutput::ok(txt),
                    Err(e) => ToolOutput::err(e),
                })
            }
            "shell_input" => {
                let sid = args
                    .get("session_id")
                    .and_then(Value::as_u64)
                    .or_else(|| ctx.session_id.parse::<u64>().ok())
                    .unwrap_or(0) as u32;
                let Some(input) = args.get("input").and_then(Value::as_str) else {
                    return Some(ToolOutput::err("Error: missing required argument 'input'"));
                };
                Some(match self.shell.write_input(sid, input.as_bytes()) {
                    Ok(()) => ToolOutput::ok("Sent input to terminal."),
                    Err(e) => ToolOutput::err(e),
                })
            }
            "shell_snapshot" => {
                let sid = args
                    .get("session_id")
                    .and_then(Value::as_u64)
                    .or_else(|| ctx.session_id.parse::<u64>().ok())
                    .unwrap_or(0) as u32;
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(5) as usize;
                Some(match self.shell.snapshot_recent(sid, limit) {
                    Ok(regions) => ToolOutput::ok(
                        serde_json::to_string_pretty(&regions).unwrap_or_else(|_| "[]".into()),
                    ),
                    Err(e) => ToolOutput::err(e),
                })
            }
            "shell_interrupt" => {
                let sid = args
                    .get("session_id")
                    .and_then(Value::as_u64)
                    .or_else(|| ctx.session_id.parse::<u64>().ok())
                    .unwrap_or(0) as u32;
                Some(match self.shell.write_input(sid, &[3u8]) {
                    Ok(()) => ToolOutput::ok("Sent Ctrl+C (SIGINT) to terminal."),
                    Err(e) => ToolOutput::err(e),
                })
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
                Some(ToolOutput::ok(json!({ "id": id, "cancelled": ok }).to_string()))
            }

            // --- Sub-agent delegation & 3D / Assets ---
            "delegate" => Some(
                self.run_delegate(
                    args,
                    ctx,
                    "You are a focused Haruspex sub-agent. Complete the delegated subtask thoroughly using available tools and return a concise, verified report.",
                )
                .await,
            ),
            "delegate_3d" => Some(
                self.run_delegate(
                    args,
                    ctx,
                    "You are a Haruspex 3D modeling sub-agent. Build and verify the requested 3D asset script/spec and summarize the resulting files.",
                )
                .await,
            ),
            "check_3d" => {
                if let Some(ext) = &ctx.external {
                    Some(
                        match ext
                            .execute(&ctx.session_id, "render_3d_preview", args, ctx.cancel.clone())
                            .await
                        {
                            Ok(out) => out,
                            Err(e) => ToolOutput::err(format!("Error rendering 3D check: {e}")),
                        },
                    )
                } else {
                    Some(ToolOutput::err(
                        "Error: check_3d requires a Desktop WebView renderer for 3D preview.",
                    ))
                }
            }
            "draw_texture" => {
                let Some(core) = self.core.upgrade() else {
                    return Some(ToolOutput::err("Error: core runtime unavailable"));
                };
                Some(core.tools.execute("run_python", args, ctx).await)
            }
            "make_asset" => {
                let Some(core) = self.core.upgrade() else {
                    return Some(ToolOutput::err("Error: core runtime unavailable"));
                };
                Some(core.tools.execute("generate_image", args, ctx).await)
            }
            _ => None,
        }
    }
}
