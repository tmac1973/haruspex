//! `fs_read_pdf_pages` with no window open: the first pages of a PDF as
//! pictures for a model that sees, drawn by PDFium
//! ([`crate::fs_tools::pdf_pages`]) where the window uses pdf.js. A window
//! that is attached answers it itself.

use haruspex_core::tools::{ModelImage, ToolDefinition, ToolExecContext, ToolMeta, ToolOutput};
use serde_json::{json, Value};

/// The tool this module runs.
pub const TOOL: &str = "fs_read_pdf_pages";

/// Its schema, the window's.
pub fn definitions() -> Vec<(ToolDefinition, ToolMeta)> {
    vec![(
        ToolDefinition::function(
            TOOL,
            "Render PDF pages as images for visual reading. Use this for form PDFs, scanned documents, or when fs_read_pdf gives garbled output. Process one PDF at a time — respond before loading the next. Renders up to 5 pages.",
            json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Relative path to the PDF within the working directory."
                    }
                },
                "required": ["path"]
            }),
        ),
        ToolMeta {
            name: TOOL.into(),
            family: "files".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        },
    )]
}

fn refused(message: &str) -> ToolOutput {
    ToolOutput::err(json!({ "error": message }).to_string())
}

/// Run it here, or `None` to leave it to the window that is attached.
pub async fn execute(name: &str, args: &Value, ctx: &ToolExecContext) -> Option<ToolOutput> {
    if name != TOOL || ctx.external.as_ref().is_some_and(|ext| ext.supports(name)) {
        return None;
    }
    if ctx.descriptor.as_ref().is_some_and(|d| !d.vision) {
        return Some(refused(
            "This model can't see images, so use fs_read_pdf for the text instead.",
        ));
    }
    let Some(workdir) = ctx.workdir.as_ref() else {
        return Some(refused("This tool requires an active workspace directory."));
    };
    let Some(path) = args
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty())
    else {
        return Some(refused("fs_read_pdf_pages needs \"path\", a PDF."));
    };
    Some(match read(workdir, path).await {
        Ok(pages) => answer(path, pages),
        Err(e) => refused(&format!("fs_read_pdf_pages failed: {e}")),
    })
}

async fn read(workdir: &std::path::Path, path: &str) -> Result<Vec<String>, String> {
    use base64::Engine;
    let b64 =
        crate::fs_tools::pdf_read::fs_read_pdf_bytes(workdir.to_string_lossy().into(), path.into())
            .await?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let pdfium = crate::fs_tools::pdf_read::pdfium()
            .ok_or("PDFium isn't available, so pages can't be drawn.")?;
        crate::fs_tools::pdf_pages::render_pages(pdfium, &bytes).map(|(pages, _)| pages)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The window's answer, with each page for the model and on the step.
fn answer(path: &str, pages: Vec<String>) -> ToolOutput {
    let n = pages.len();
    let mut out = ToolOutput::ok(format!(
        "Rendered {n} page{} of {path} as images. They follow the tool results — read form fields, labels, values, and layout directly.",
        if n == 1 { "" } else { "s" }
    ));
    out.model_images = pages
        .iter()
        .enumerate()
        .map(|(i, data_url)| ModelImage {
            label: format!("{path}#page{}", i + 1),
            data_url: data_url.clone(),
        })
        .collect();
    out.images = pages;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_names_each_page_for_the_model() {
        let out = answer("forms/w9.pdf", vec!["data:a".into(), "data:b".into()]);
        assert!(out
            .content
            .starts_with("Rendered 2 pages of forms/w9.pdf as images."));
        let labels: Vec<_> = out.model_images.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["forms/w9.pdf#page1", "forms/w9.pdf#page2"]);
        assert_eq!(out.images.len(), 2);
        assert!(answer("a.pdf", vec!["data:a".into()])
            .content
            .starts_with("Rendered 1 page of"));
    }
}
