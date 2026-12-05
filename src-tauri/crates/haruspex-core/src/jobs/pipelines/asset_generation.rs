//! `asset_generation`, a port in progress. NOT at parity with
//! `src/lib/agent/jobs/types/asset-generation/` (#1541): the desktop window
//! runs this job type. It has no style-anchor image, review or hand-off:
//! 1. One model turn derives a JSON list of assets (name and prompt).
//! 2. `generate_image` runs for each entry.
//! 3. `assets_manifest.json` records what was asked for and what came back.
//!
//! A run that generated no image fails.
//!
//! The modules below are the pure parts of the TypeScript job, ported one by
//! one for the stages to build on.

pub mod anchor;
pub mod code_texture;
pub mod config;
pub mod deps;
pub mod gate;
pub mod generate;
pub mod ground;
pub mod guards;
pub mod native_edge;
pub mod prompt_budget;
pub mod prompts;
pub mod recipes;
pub mod request;
pub mod sheet_loop;
pub mod sheets;
pub mod spec;
pub mod tools;
pub mod transitions;
pub mod types;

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
    let Some(workdir) = ctx.workdir.clone() else {
        return Err("Asset generation needs a working folder to save the images in.".into());
    };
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
        return Err("The model returned no asset list to generate from.".into());
    }

    let tool_ctx = ctx.tool_exec_ctx("generate");
    let mut results_json = Vec::new();
    let mut items = Vec::new();
    let mut generated_ok = 0usize;

    for (idx, entry) in entries.iter().take(12).enumerate() {
        ctx.check_cancelled()?;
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
        // An asset counts once its file is in the folder, not when the tool
        // says it went well.
        let on_disk = crate::tools::native::fs::resolve_path(&rel_path, Some(&workdir))
            .is_ok_and(|p| p.is_file());
        let detail = match (out.is_error, on_disk) {
            (true, _) => out.content,
            (false, true) => format!("Generated `{rel_path}`"),
            (false, false) => format!("The image was made but not saved to `{rel_path}`."),
        };
        let ok = !out.is_error && on_disk;
        if ok {
            generated_ok += 1;
        }
        results_json.push(json!({
            "name": entry.name,
            "path": rel_path,
            "prompt": entry.prompt,
            "ok": ok,
            "detail": detail,
        }));
        items.push(JobOutputItem {
            title: entry.name.clone(),
            url: None,
            summary: if ok {
                detail
            } else {
                format!("Failed: {detail}")
            },
        });
    }

    let base = crate::tools::native::fs::resolve_path(output_dir, Some(&workdir))?;
    let manifest = json!({
        "job": ctx.job.name,
        "brief": brief,
        "generated": generated_ok,
        "total": results_json.len(),
        "assets": results_json,
    });
    std::fs::create_dir_all(&base)
        .and_then(|()| {
            std::fs::write(
                base.join("assets_manifest.json"),
                serde_json::to_string_pretty(&manifest).unwrap_or_default(),
            )
        })
        .map_err(|e| format!("assets_manifest.json was not saved: {e}"))?;

    if generated_ok == 0 {
        let why = results_json
            .first()
            .and_then(|r| r["detail"].as_str())
            .unwrap_or("no image backend answered");
        return Err(format!(
            "No image was generated (0 of {}): {why}",
            results_json.len()
        ));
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
