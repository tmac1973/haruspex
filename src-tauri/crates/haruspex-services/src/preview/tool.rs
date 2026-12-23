//! `show_preview` for a turn no window started, on the owner API's address:
//! every turn on `haruspex-server`, and one from a browser on the desktop app.
//!
//! The window runs `show_preview` itself for the turns it starts (`src/lib/agent/tools/show-preview.ts`)
//! and opens its preview window. For any other, the page gets the session's
//! address here: the browser opens it from the page's link in the session
//! (`preview_serve` on `/api/v1/rpc`), and the address on this computer's
//! loopback goes back to the model for Playwright's `browser_navigate`.
//! Settings → Code → Helpers → Web preview is the core's to apply
//! (`settings_gates::code_helpers_switched_off`).

use std::path::Path;

use haruspex_core::tools::{ToolDefinition, ToolExecContext, ToolMeta, ToolOutput};
use serde_json::{json, Value};

use super::{user_session_key, PreviewServer};

pub const TOOL: &str = "show_preview";

const DESCRIPTION: &str = "Serve an .html file from the project so the user can open it from this session. Returns the page's address for browser_navigate.";

/// `show_preview` for turns no window runs.
pub struct HeadlessPreview {
    server: PreviewServer,
}

impl HeadlessPreview {
    pub fn new(server: PreviewServer) -> Self {
        Self { server }
    }

    pub fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        vec![definition()]
    }

    /// Run `show_preview` here, or `None` for another tool or a window
    /// that runs it.
    pub async fn execute(
        &self,
        name: &str,
        args: &Value,
        ctx: &ToolExecContext,
    ) -> Option<ToolOutput> {
        if name != TOOL {
            return None;
        }
        if ctx.external.as_ref().is_some_and(|ext| ext.supports(TOOL)) {
            return None;
        }
        Some(self.run(args, ctx).await)
    }

    async fn run(&self, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(workdir) = ctx.workdir.as_deref() else {
            return ToolOutput::err("Error: previews are for Code sessions only.");
        };
        let given = args
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if given.is_empty() {
            return ToolOutput::err("Error: give the path of an .html file.");
        }
        let Some(rel) = relative_to(workdir, given) else {
            return ToolOutput::err(format!("Error: Not inside the session folder: {given}"));
        };
        // A subtask's page is its parent session's.
        let session = haruspex_core::tools::settings_gates::subtask_parent(&ctx.session_id)
            .unwrap_or(&ctx.session_id);
        let key = user_session_key(ctx.user_id(), session);
        let root = workdir.to_string_lossy();
        match self.server.serve(&key, &root, &rel).await {
            Ok(url) => ToolOutput::ok(format!(
                "Serving {rel}. The user opens it with the Preview button this step shows in \
                 the session; it doesn't reload by itself. Don't give the user the address \
                 below: it is on the server's own loopback, which their browser can't reach. \
                 Address for browser_navigate: {url}"
            )),
            Err(e) => ToolOutput::err(format!("Error: {e}")),
        }
    }
}

/// `given` relative to `workdir`: as it is when relative, the part under
/// `workdir` when absolute, `None` outside it or at the folder itself.
fn relative_to(workdir: &Path, given: &str) -> Option<String> {
    let path = Path::new(given);
    let rel = if path.is_absolute() {
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let rel = path
            .strip_prefix(workdir)
            .ok()
            .map(Path::to_path_buf)
            .or_else(|| {
                canon(path)
                    .strip_prefix(canon(workdir))
                    .ok()
                    .map(Path::to_path_buf)
            })?;
        rel.to_string_lossy().replace('\\', "/")
    } else {
        given.trim_start_matches("./").to_string()
    };
    (!rel.is_empty()).then_some(rel)
}

/// The schema the window's tool has, as a Code helper's.
pub fn definition() -> (ToolDefinition, ToolMeta) {
    (
        ToolDefinition::function(
            TOOL,
            DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "The .html file, relative to the project."
                    }
                },
                "required": ["path"]
            }),
        ),
        ToolMeta {
            name: TOOL.into(),
            family: haruspex_core::tools::CODE_HELPER_FAMILY.into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn paths_are_made_relative_to_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(relative_to(root, "a/b.html").as_deref(), Some("a/b.html"));
        assert_eq!(relative_to(root, "./b.html").as_deref(), Some("b.html"));
        let inside = root.join("site/index.html");
        assert_eq!(
            relative_to(root, &inside.to_string_lossy()).as_deref(),
            Some("site/index.html")
        );
        let elsewhere = tempfile::tempdir().unwrap();
        let outside = elsewhere.path().join("x.html");
        assert_eq!(relative_to(root, &outside.to_string_lossy()), None);
        assert_eq!(relative_to(root, &root.to_string_lossy()), None);
    }

    fn ctx(workdir: Option<&Path>) -> ToolExecContext {
        use haruspex_core::events::EventBus;
        use haruspex_core::inference::CancellationToken;
        use haruspex_core::secrets::SecretRedactor;
        use haruspex_core::tools::{
            HeadlessInteractionDelegate, NoopScreenCaptureService, ToolModeProfile,
        };
        use std::sync::Arc;
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            session_id: "sess#subtask-1".into(),
            turn_id: "t".into(),
            profile: ToolModeProfile::Code,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: workdir.map(Path::to_path_buf),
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

    #[tokio::test]
    async fn a_page_is_served_under_its_parent_sessions_address() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("index.html"), "<p>x</p>").unwrap();
        let server = PreviewServer::default();
        let tool = HeadlessPreview::new(server.clone());
        let args = json!({ "path": "index.html" });
        let out = tool
            .execute(TOOL, &args, &ctx(Some(dir.path())))
            .await
            .unwrap();
        assert!(!out.is_error, "{}", out.content);
        // The session's Preview button looks for this start (`CodeSteps.svelte`).
        assert!(
            out.content.starts_with("Serving index.html."),
            "{}",
            out.content
        );
        let url = out.content.rsplit(' ').next().unwrap().to_string();
        assert!(url.starts_with("http://127.0.0.1:"), "{url}");
        assert_eq!(
            reqwest::get(&url).await.unwrap().text().await.unwrap(),
            "<p>x</p>"
        );
        // The parent session's address, which the browser opens too.
        let served = server
            .map("sess", &dir.path().to_string_lossy(), "index.html")
            .unwrap();
        assert!(
            url.ends_with(&served.web_path()["/preview".len()..]),
            "{url}"
        );

        let refused = |args: Value, ctx: ToolExecContext| {
            let tool = &tool;
            async move { tool.execute(TOOL, &args, &ctx).await.unwrap() }
        };
        let out = refused(json!({ "path": "notes.md" }), ctx(Some(dir.path()))).await;
        assert!(out.is_error && out.content.contains("Only .html"));
        let out = refused(json!({ "path": "/etc/x.html" }), ctx(Some(dir.path()))).await;
        assert!(out.is_error && out.content.contains("Not inside"));
        let out = refused(json!({ "path": "index.html" }), ctx(None)).await;
        assert!(out.is_error && out.content.contains("Code sessions"));
        assert!(tool.execute("other", &args, &ctx(None)).await.is_none());
        server.stop("sess");
    }
}
