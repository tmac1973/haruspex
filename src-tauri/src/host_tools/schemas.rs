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
            "Take one picture from one of the user's cameras so you can see it. The image is added to the conversation and you can describe it in your next response. Use it when the user asks what is happening somewhere a camera can see.",
            json!({
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "description": "The camera's name, as camera_list gives it." },
                    "max_width": { "type": "integer" }
                },
                "required": ["camera"]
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
            "Read the latest output of a background command you started with run_command (background or watch), and whether it is still running.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The id run_command returned." },
                    "bytes": {
                        "type": "integer",
                        "description": "How much of the end of the output to return (default 8192)."
                    }
                },
                "required": ["id"]
            }),
            "code",
            true,
            true,
        ),
        entry(
            "command_stop",
            "Stop a background command you started with run_command, and everything it started. Its output is discarded.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string", "description": "The id run_command returned." } },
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
            "Hand a self-contained task to a subtask: a helper agent that starts with an empty context and returns a report of at most 4,000 characters. It cannot see this conversation or ask the user anything, so write the task in full. Several delegate calls in one response run at the same time where the server allows.",
            json!({
                "type": "object",
                "properties": {
                    "task": {
                        "type": "string",
                        "description": "The whole task: what to find out or change, where to start looking, and what the report must contain."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["read", "write"],
                        "description": "read: the subtask reads and searches the project, and runs only commands that read. write: it makes the change in its own copy of the project, and its changes are applied to the folder when it finishes. Write needs the project to be in a git repository, and Settings → Code → Subtasks at Read and write."
                    },
                    "label": {
                        "type": "string",
                        "description": "A few words naming the task, shown to the user."
                    },
                    "background": {
                        "type": "boolean",
                        "description": "Return at once and let it run on; you'll get a notification turn with its report when it finishes. For work you don't need before answering. Default false: wait for its report."
                    }
                },
                "required": ["task"]
            }),
            "core",
            true,
            // Several in one response run side by side (up to 4 per session).
            true,
        ),
        entry(
            "delegate_3d",
            "Hand one 3D asset to the 3D delegate model: pass a .glb path to build and export a .glb, or a .js/.mjs path to build a native Three.js module (checked with check_3d glb: false, no .glb written). It runs in the background and its report, with a final check of the files, comes to you in a new turn. It can't see this conversation: put everything it needs in task. To change an asset it made, call again with the same path once it has finished.",
            json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Where the asset goes, relative to the session folder: a .glb path (writes name.js, name.anim.js, and the .glb) or a .js/.mjs path (native Three.js module and optional name.anim.js, no .glb)."
                    },
                    "task": {
                        "type": "string",
                        "description": "What to make: size in metres, style, target engine, clips, and anything from the project it needs to fit."
                    },
                    "images": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Up to 3 reference images in the project (PNG, JPEG or WebP, 8 MB each)."
                    },
                    "label": {
                        "type": "string",
                        "description": "A few words naming the asset, shown to the user."
                    },
                    "wait": {
                        "type": "boolean",
                        "description": "Wait for its report in this turn instead. Only when a step in this turn uses the finished .glb, such as placing it in a scene; never just to see or report the result, which comes to you anyway. Default false."
                    }
                },
                "required": ["path", "task"]
            }),
            haruspex_core::tools::CODE_HELPER_FAMILY,
            false,
            false,
        ),
    ]
}
