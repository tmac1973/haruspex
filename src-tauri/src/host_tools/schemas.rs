//! Tool schemas and metadata for host-owned Rust tools exposed via `HostToolBridge`.

use haruspex_core::tools::{ToolDefinition, ToolMeta};
use serde_json::{json, Value};

fn entry(
    name: &str,
    description: &str,
    params: Value,
    family: &str,
    deferred_on_lean: bool,
    parallel_safe: bool,
) -> (ToolDefinition, ToolMeta) {
    (
        ToolDefinition::function(name, description, params),
        ToolMeta {
            name: name.into(),
            family: family.into(),
            deferred_on_lean,
            covering_skill: None,
            parallel_safe,
        },
    )
}

pub fn all_host_tool_definitions() -> Vec<(ToolDefinition, ToolMeta)> {
    vec![
        // --- Document readers (PDFium / DOCX / XLSX) ---
        entry(
            "fs_read_pdf",
            "Extract text from a PDF file in the workspace.",
            json!({
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Relative path to PDF" } },
                "required": ["path"]
            }),
            "files",
            true,
            true,
        ),
        entry(
            "fs_read_pdf_pages",
            "Render or inspect specific pages of a PDF file in the workspace.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "pages": { "type": "array", "items": { "type": "integer" } }
                },
                "required": ["path"]
            }),
            "files",
            true,
            true,
        ),
        entry(
            "fs_download_url",
            "Download a file from a URL into the working directory. 50 MB limit. Executable formats are blocked.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "The HTTP(S) URL to download." },
                    "path": {
                        "type": "string",
                        "description": "Relative path (inside the working directory) where the downloaded file should be written. Include the file extension — it determines whether the download is allowed (e.g. images/hero.png is fine, installer.exe is blocked)."
                    }
                },
                "required": ["url", "path"]
            }),
            "files",
            true,
            false,
        ),
        entry(
            "fs_read_docx",
            "Read a Microsoft Word (.docx) document as text.",
            json!({
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }),
            "files",
            true,
            true,
        ),
        entry(
            "fs_read_xlsx",
            "Read a spreadsheet (.xlsx/.ods) sheet as CSV.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "sheet": { "type": "string", "description": "Optional sheet name" }
                },
                "required": ["path"]
            }),
            "files",
            true,
            true,
        ),
        // --- Calendar & Contacts (CalDAV / CardDAV / Google) ---
        entry(
            "calendar_list_events",
            "List calendar events across configured CalDAV/Google/ICS calendars in a date range.",
            json!({
                "type": "object",
                "properties": {
                    "start": { "type": "string", "description": "ISO start date/time" },
                    "end": { "type": "string", "description": "ISO end date/time" },
                    "calendar": { "type": "string" },
                    "time_zone": { "type": "string" }
                }
            }),
            "calendar",
            true,
            true,
        ),
        entry(
            "calendar_search",
            "Search calendar events matching a text query.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "start": { "type": "string" },
                    "end": { "type": "string" },
                    "time_zone": { "type": "string" }
                },
                "required": ["query"]
            }),
            "calendar",
            true,
            true,
        ),
        entry(
            "contacts_search",
            "Search configured CardDAV/Google contacts by name, email, phone, or notes.",
            json!({
                "type": "object",
                "properties": { "query": { "type": "string" } },
                "required": ["query"]
            }),
            "contacts",
            true,
            true,
        ),
        entry(
            "contacts_get",
            "Get full details for a single contact by name, email, or phone.",
            json!({
                "type": "object",
                "properties": { "identifier": { "type": "string" } },
                "required": ["identifier"]
            }),
            "contacts",
            true,
            true,
        ),
        // --- Cameras ---
        entry(
            "camera_list",
            "List configured cameras and their capabilities.",
            json!({ "type": "object", "properties": {} }),
            "camera",
            true,
            true,
        ),
        entry(
            "camera_snapshot",
            "Capture a live snapshot frame from a configured camera (requires approval).",
            json!({
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "description": "Camera id or name" },
                    "max_width": { "type": "integer" }
                }
            }),
            "camera",
            true,
            false,
        ),
        entry(
            "camera_listen",
            "Record short audio from a camera microphone and optionally transcribe it.",
            json!({
                "type": "object",
                "properties": {
                    "camera": { "type": "string" },
                    "seconds": { "type": "integer", "description": "1-30 seconds (default 5)" },
                    "transcribe": { "type": "boolean" }
                }
            }),
            "camera",
            true,
            false,
        ),
        entry(
            "camera_look",
            "Aim a PTZ camera in a direction or to a preset and take a snapshot.",
            json!({
                "type": "object",
                "properties": {
                    "camera": { "type": "string" },
                    "direction": { "type": "string" },
                    "preset": { "type": "string" }
                }
            }),
            "camera",
            true,
            false,
        ),
        entry(
            "camera_look_around",
            "Sweep a PTZ camera across multiple angles and return snapshots.",
            json!({
                "type": "object",
                "properties": { "camera": { "type": "string" } }
            }),
            "camera",
            true,
            false,
        ),
        entry(
            "camera_save_preset",
            "Save the camera's current aim position as a named PTZ preset.",
            json!({
                "type": "object",
                "properties": {
                    "camera": { "type": "string" },
                    "name": { "type": "string" }
                },
                "required": ["name"]
            }),
            "camera",
            true,
            false,
        ),
        entry(
            "camera_log",
            "Query or search recorded camera motion/watcher events from the local SQLite log.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "camera": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }),
            "camera",
            true,
            true,
        ),
        // --- Video & Audio editing/analysis ---
        entry(
            "video_probe",
            "Probe video clips in an episode folder or a specific clip file.",
            json!({
                "type": "object",
                "properties": {
                    "episode": { "type": "string" },
                    "path": { "type": "string" }
                }
            }),
            "video",
            true,
            true,
        ),
        entry(
            "video_project_read",
            "Inspect the timeline summary of a video editing project.",
            json!({
                "type": "object",
                "properties": {
                    "episode": { "type": "string" },
                    "project": { "type": "string" }
                }
            }),
            "video",
            true,
            true,
        ),
        entry(
            "video_cut",
            "Build or replace a video project's main timeline from a cut spec.",
            json!({
                "type": "object",
                "properties": {
                    "episode": { "type": "string" },
                    "spec": { "type": "object" }
                },
                "required": ["spec"]
            }),
            "video",
            true,
            false,
        ),
        entry(
            "video_edit",
            "Apply a timeline edit operation (trim, remove, move) to a video project.",
            json!({
                "type": "object",
                "properties": {
                    "episode": { "type": "string" },
                    "project": { "type": "string" },
                    "op": { "type": "object" }
                },
                "required": ["op"]
            }),
            "video",
            true,
            false,
        ),
        entry(
            "video_render",
            "Start rendering a video project to an output video file.",
            json!({
                "type": "object",
                "properties": {
                    "episode": { "type": "string" },
                    "project": { "type": "string" },
                    "output": { "type": "string" }
                }
            }),
            "video",
            true,
            false,
        ),
        entry(
            "video_normalize",
            "Normalize audio loudness on a video project or clip.",
            json!({
                "type": "object",
                "properties": {
                    "episode": { "type": "string" },
                    "path": { "type": "string" },
                    "target_lufs": { "type": "number" }
                }
            }),
            "video",
            true,
            false,
        ),
        entry(
            "video_captions",
            "Generate or attach SRT/WebVTT captions for a video clip.",
            json!({
                "type": "object",
                "properties": { "path": { "type": "string" }, "episode": { "type": "string" } }
            }),
            "video",
            true,
            false,
        ),
        entry(
            "video_chapters",
            "Generate YouTube/media chapter markers from a video project or transcript.",
            json!({
                "type": "object",
                "properties": { "episode": { "type": "string" }, "project": { "type": "string" } }
            }),
            "video",
            true,
            true,
        ),
        entry(
            "video_frames",
            "Extract visual frames from a video clip at given timestamps or intervals.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "timestamps": { "type": "array", "items": { "type": "number" } },
                    "count": { "type": "integer" }
                },
                "required": ["path"]
            }),
            "video",
            true,
            true,
        ),
        entry(
            "video_scenes",
            "Detect scene change timestamps in a video clip.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "threshold": { "type": "number" }
                },
                "required": ["path"]
            }),
            "video",
            true,
            true,
        ),
        entry(
            "video_silences",
            "Detect silent intervals in a video or audio clip.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "noise_db": { "type": "number" },
                    "min_duration": { "type": "number" }
                },
                "required": ["path"]
            }),
            "video",
            true,
            true,
        ),
        entry(
            "video_speech_edits",
            "Identify filler/silence speech cuts from a clip transcript.",
            json!({
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }),
            "video",
            true,
            true,
        ),
        entry(
            "video_still",
            "Extract a single high-res still frame from a video clip at a timestamp.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "timestamp": { "type": "number" },
                    "output": { "type": "string" }
                },
                "required": ["path", "timestamp"]
            }),
            "video",
            true,
            false,
        ),
        entry(
            "video_thumbnail",
            "Build a thumbnail image from a video clip frame.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "timestamp": { "type": "number" },
                    "output": { "type": "string" }
                },
                "required": ["path"]
            }),
            "video",
            true,
            false,
        ),
        entry(
            "video_transcribe",
            "Transcribe speech from a video clip with timestamps.",
            json!({
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }),
            "video",
            true,
            false,
        ),
        entry(
            "transcribe_audio",
            "Transcribe an audio file in the workspace using the local Whisper model.",
            json!({
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }),
            "audio",
            true,
            false,
        ),
        entry(
            "voice_from_clip",
            "Save a clean voice reference sample from a media clip for speech cloning.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "name": { "type": "string" },
                    "start": { "type": "number" },
                    "duration": { "type": "number" }
                },
                "required": ["path", "name"]
            }),
            "audio",
            true,
            false,
        ),
        // --- Interactive Shell PTY, Background Commands & Tasks ---
        entry(
            "shell_read",
            "Read the current terminal output: the output so far of a program that's still running (a server's logs, an interactive program's screen), or the result of the last command. Use this to observe a long-running or interactive program without sending it any input. For a running program it returns only the output you haven't been shown yet (by an earlier shell_read or shell_input); pass full: true for all of it.",
            json!({
                "type": "object",
                "properties": {
                    "full": {
                        "type": "boolean",
                        "description": "Return the running program's whole output, not just what's new. Defaults to false."
                    }
                }
            }),
            "shell",
            false,
            true,
        ),
        entry(
            "shell_input",
            "Send a line of input to the program currently running in the terminal — for interactive programs like gdb, a language REPL, or a command waiting at a prompt (e.g. [y/N]). The text is sent followed by Enter (set enter:false for raw keystrokes with no newline). Returns the output that follows. Only works while a program is actively running/waiting (check with shell_read); to START a command, use run_command instead.",
            json!({
                "type": "object",
                "properties": {
                    "text": {
                        "type": "string",
                        "description": "The line to type. Empty string sends just Enter."
                    },
                    "enter": {
                        "type": "boolean",
                        "description": "Append a newline (press Enter). Defaults to true."
                    }
                }
            }),
            "shell",
            false,
            false,
        ),
        entry(
            "shell_interrupt",
            "Stop the program currently running in the terminal (a server, REPL, or a hung command) by sending Ctrl-C (SIGINT). Set force:true to send a stronger Ctrl-\\ (SIGQUIT) for programs that ignore Ctrl-C. Use this to reclaim the terminal when a command you started is holding it.",
            json!({
                "type": "object",
                "properties": {
                    "force": {
                        "type": "boolean",
                        "description": "Send Ctrl-\\ (SIGQUIT) instead of Ctrl-C, for processes that ignore SIGINT."
                    }
                }
            }),
            "shell",
            false,
            false,
        ),
        entry(
            "command_output",
            "Check status or tail log output of a background command started by the agent.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "bytes": { "type": "integer" }
                }
            }),
            "code",
            true,
            true,
        ),
        entry(
            "command_stop",
            "Stop a running background command by id.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }),
            "code",
            true,
            false,
        ),
        entry(
            "task_status",
            "List or inspect status of running background tasks (video renders, generation jobs, etc.).",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string" } }
            }),
            "tasks",
            true,
            true,
        ),
        entry(
            "task_cancel",
            "Cancel a running background task by id.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }),
            "tasks",
            true,
            false,
        ),
        // --- Sub-agent delegation & 3D / Asset helpers ---
        entry(
            "delegate",
            "Delegate a self-contained read/research/analysis subtask to a focused sub-agent and return its report.",
            json!({
                "type": "object",
                "properties": {
                    "task": { "type": "string", "description": "Clear subtask brief" },
                    "max_iterations": { "type": "integer" }
                },
                "required": ["task"]
            }),
            "core",
            true,
            false,
        ),
        entry(
            "check_3d",
            "Render and visually inspect a 3D model spec or GLB preview.",
            json!({
                "type": "object",
                "properties": {
                    "spec": { "type": "object" },
                    "path": { "type": "string" }
                }
            }),
            "3d",
            true,
            false,
        ),
        entry(
            "draw_texture",
            "Generate a procedural 2D texture PNG into the workspace using Python/Pillow.",
            json!({
                "type": "object",
                "properties": {
                    "code": { "type": "string", "description": "Python drawing script writing texture to path" },
                    "path": { "type": "string" }
                },
                "required": ["code"]
            }),
            "3d",
            true,
            false,
        ),
        entry(
            "delegate_3d",
            "Delegate a 3D modeling design/script subtask to a focused sub-agent.",
            json!({
                "type": "object",
                "properties": {
                    "task": { "type": "string" },
                    "output_path": { "type": "string" }
                },
                "required": ["task"]
            }),
            "3d",
            true,
            false,
        ),
        entry(
            "make_asset",
            "Generate a game/UI/icon image asset via the configured image backend and save it to the workspace.",
            json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string" },
                    "path": { "type": "string" },
                    "width": { "type": "integer" },
                    "height": { "type": "integer" }
                },
                "required": ["prompt"]
            }),
            "media",
            true,
            false,
        ),
    ]
}
