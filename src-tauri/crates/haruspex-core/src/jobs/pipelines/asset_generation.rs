//! `asset_generation` multi-stage pipeline:
//! 1. Derive structured JSON asset manifest (anchor + per-asset prompts)
//! 2. Invoke native headless `generate_image` tool for the anchor & every entry
//!    (runs directly over HTTP in tray/headless mode without requiring a WebView)
//! 3. Persist real `assets_manifest.json` + generated image artefacts in workspace

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::jobs::output::{JobOutputItem, JobRunOutput};
use crate::jobs::pipelines::PipelineContext;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct AssetEntry {
    name: String,
    prompt: String,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
}

fn parse_entries_from_config(cfg: &Value) -> Vec<AssetEntry> {
    cfg.get("entries")
        .or_else(|| cfg.get("assets"))
        .and_then(|v| serde_json::from_value::<Vec<AssetEntry>>(v.clone()).ok())
        .unwrap_or_default()
}

fn parse_entries_from_text(text: &str) -> Vec<AssetEntry> {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if let Some(arr) = v.get("entries").or(Some(&v)) {
            if let Ok(list) = serde_json::from_value::<Vec<AssetEntry>>(arr.clone()) {
                return list;
            }
        }
    }
    if let (Some(start), Some(end)) = (trimmed.find('['), trimmed.rfind(']')) {
        if end > start {
            if let Ok(list) = serde_json::from_str::<Vec<AssetEntry>>(&trimmed[start..=end]) {
                return list;
            }
        }
    }
    Vec::new()
}

fn sanitize_stem(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if clean.trim_matches('_').is_empty() {
        "asset".into()
    } else {
        clean.trim_matches('_').to_string()
    }
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let brief = cfg
        .get("brief")
        .or_else(|| cfg.get("prompt"))
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| ctx.job.description.clone())
        .unwrap_or_else(|| ctx.job.name.clone());
    let output_dir = cfg
        .get("outputDir")
        .or_else(|| cfg.get("output_dir"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("assets");

    let mut entries = parse_entries_from_config(&cfg);
    let system = "You are Haruspex running an Asset Generation pipeline. Return a JSON array of asset specifications `[{\"name\": \"...\", \"prompt\": \"...\"}]` with consistent art direction and style anchor.";

    ctx.emit_progress("Asset generation: deriving style anchor and manifest");
    let spec_reply = ctx
        .run_toolless_turn(
            "spec",
            system,
            format!(
                "Derive a cohesive style anchor and JSON array of 1-4 visual assets for: {brief}"
            ),
        )
        .await?;

    if entries.is_empty() {
        entries = parse_entries_from_text(&spec_reply);
    }
    if entries.is_empty() {
        entries.push(AssetEntry {
            name: "anchor".into(),
            prompt: brief.clone(),
            width: Some(1024),
            height: Some(1024),
        });
    }

    let tool_ctx = ctx.tool_exec_ctx("generate");
    let mut results_json = Vec::new();
    let mut items = Vec::new();
    let mut generated_ok = 0usize;

    for (idx, entry) in entries.iter().take(12).enumerate() {
        if ctx.cancel.is_cancelled() {
            return Err("Asset generation cancelled".into());
        }
        ctx.emit_progress(format!(
            "Asset generation: rendering '{}' ({}/{})",
            entry.name,
            idx + 1,
            entries.len()
        ));
        let rel_path = format!("{output_dir}/{}.png", sanitize_stem(&entry.name));
        let mut gen_args = json!({
            "prompt": entry.prompt,
            "path": rel_path,
        });
        if let Some(w) = entry.width {
            gen_args["width"] = json!(w);
        }
        if let Some(h) = entry.height {
            gen_args["height"] = json!(h);
        }
        let out = ctx
            .core
            .tools
            .execute("generate_image", gen_args, &tool_ctx)
            .await;
        if !out.is_error {
            generated_ok += 1;
        }
        results_json.push(json!({
            "name": entry.name,
            "path": rel_path,
            "prompt": entry.prompt,
            "ok": !out.is_error,
            "detail": out.content,
        }));
        items.push(JobOutputItem {
            title: entry.name.clone(),
            url: None,
            summary: if out.is_error {
                format!("Failed: {}", out.content)
            } else {
                format!("Generated `{rel_path}`")
            },
        });
    }

    if let Some(wd) = &ctx.workdir {
        if let Ok(base) = crate::tools::native::fs::resolve_path(output_dir, Some(wd)) {
            let _ = std::fs::create_dir_all(&base);
            let manifest = json!({
                "job": ctx.job.name,
                "brief": brief,
                "generated": generated_ok,
                "total": results_json.len(),
                "assets": results_json,
            });
            let _ = std::fs::write(
                base.join("assets_manifest.json"),
                serde_json::to_string_pretty(&manifest).unwrap_or_default(),
            );
        }
    }

    let mut md = format!(
        "# Asset Generation: {}\n\n- **Requested assets:** {}\n- **Generated successfully:** {generated_ok}\n\n## Style Spec\n\n{spec_reply}\n\n## Asset Results\n\n",
        ctx.job.name,
        results_json.len()
    );
    for r in &results_json {
        md.push_str(&format!(
            "- **{}** (`{}`): {} — {}\n",
            r["name"].as_str().unwrap_or("asset"),
            r["path"].as_str().unwrap_or(""),
            if r["ok"].as_bool().unwrap_or(false) {
                "OK"
            } else {
                "Error"
            },
            r["detail"].as_str().unwrap_or("")
        ));
    }

    Ok(JobRunOutput {
        kind: "asset_generation".into(),
        title: ctx.job.name.clone(),
        summary: format!(
            "Asset generation complete ({generated_ok}/{} asset(s) rendered).",
            results_json.len()
        ),
        markdown: md,
        items: items.iter().map(JobOutputItem::to_value).collect(),
        notebook_id: None,
    })
}
