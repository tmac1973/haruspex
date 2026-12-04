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
        // --- Interactive Shell PTY, Background Commands & Tasks ---
        entry(
            "shell_read",
            "Read recent output from the interactive Shell terminal.",
            json!({
                "type": "object",
                "properties": {
                    "session_id": { "type": "integer" },
                    "from": { "type": "integer" }
                }
            }),
            "shell",
            false,
            true,
        ),
        entry(
            "shell_input",
            "Send keystrokes or text input to the active interactive Shell terminal.",
            json!({
                "type": "object",
                "properties": {
                    "session_id": { "type": "integer" },
                    "input": { "type": "string" }
                },
                "required": ["input"]
            }),
            "shell",
            false,
            false,
        ),
        entry(
            "shell_snapshot",
            "Capture a snapshot of the recent command regions in the interactive Shell terminal.",
            json!({
                "type": "object",
                "properties": {
                    "session_id": { "type": "integer" },
                    "limit": { "type": "integer" }
                }
            }),
            "shell",
            false,
            true,
        ),
        entry(
            "shell_interrupt",
            "Send Ctrl+C (SIGINT) to interrupt the foreground process in the interactive Shell terminal.",
            json!({
                "type": "object",
                "properties": { "session_id": { "type": "integer" } }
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
    ]
}
