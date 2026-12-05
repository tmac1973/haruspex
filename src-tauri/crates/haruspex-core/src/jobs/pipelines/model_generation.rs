//! `model_generation`, a port in progress. NOT at parity with
//! `src/lib/agent/jobs/types/model-generation/` (#1541): the desktop window
//! runs this job type. It has no Create and Animate stages; it asks the model
//! for a mesh and saves what comes back:
//! 1. A 3D model specification (`spec.json`).
//! 2. A Wavefront OBJ mesh: the model's own ```obj block, or the output of
//!    its ```python builder script. A run with no mesh fails.
//! 3. A `render_3d_preview` check when a desktop window is attached.

pub mod animate;
pub mod attempts;
pub mod config;
pub mod create;
pub mod derive;
pub mod io;
pub mod prompts;
pub mod report;
pub mod review;
pub mod spec;
pub mod stages;
pub mod state;
pub mod tools;
pub mod validate;
pub mod write;

use serde_json::json;

use crate::code::run_check_3d;
use crate::jobs::output::{JobOutputItem, JobRunOutput};
use crate::jobs::pipelines::PipelineContext;

fn extract_fenced_block(text: &str, lang: &str) -> Option<String> {
    let marker = format!("```{lang}");
    let start = text.find(&marker)?;
    let rest = &text[start + marker.len()..];
    let after_nl = rest.find('\n').map(|i| &rest[i + 1..]).unwrap_or(rest);
    let end = after_nl.find("```")?;
    Some(after_nl[..end].trim().to_string())
}

/// Whether `text` is an OBJ mesh: at least one vertex and one face.
fn is_obj_mesh(text: &str) -> bool {
    let has = |prefix: &str| text.lines().any(|l| l.trim_start().starts_with(prefix));
    has("v ") && has("f ")
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let Some(workdir) = ctx.workdir.clone() else {
        return Err("Model generation needs a working folder to save the model in.".into());
    };
    let cfg = ctx.type_config();
    let prompt = cfg
        .get("prompt")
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
        .unwrap_or("models");

    let system = "You are Haruspex running a 3D Model Generation pipeline. Produce a clean 3D specification and valid Wavefront OBJ geometry (inside an ```obj fenced block) or Python mesh script (inside a ```python fenced block) that writes `model.obj`.";

    ctx.emit_progress("Model generation: designing 3D geometry spec");
    let spec_text = ctx
        .run_turn_with_tools(
            "spec",
            system,
            format!(
                "Design a 3D model for: {prompt}\nInclude dimensions, materials, and a complete ```obj mesh block (or ```python builder script writing `model.obj`)."
            ),
            6,
            &["fs_write_text", "fs_read_text"],
        )
        .await?;

    let mut items = Vec::new();
    let mut written_paths = Vec::new();
    let saved = |what: &str, e: std::io::Error| format!("{what} was not saved: {e}");

    let out_base = crate::tools::native::fs::resolve_path(output_dir, Some(&workdir))?;
    std::fs::create_dir_all(&out_base).map_err(|e| saved("The output folder", e))?;
    let spec_json = json!({
        "job": ctx.job.name,
        "prompt": prompt,
        "spec": spec_text,
    });
    std::fs::write(
        out_base.join("spec.json"),
        serde_json::to_string_pretty(&spec_json).unwrap_or_default(),
    )
    .map_err(|e| saved("spec.json", e))?;
    let rel = format!("{output_dir}/spec.json");
    written_paths.push(rel.clone());
    items.push(JobOutputItem {
        title: rel,
        url: None,
        summary: "3D geometry specification".into(),
    });

    // The mesh is the job's whole point: a run that has none fails, rather
    // than leave a stand-in that looks like a result.
    let obj_path = out_base.join("model.obj");
    if let Some(obj_src) = extract_fenced_block(&spec_text, "obj") {
        std::fs::write(&obj_path, obj_src).map_err(|e| saved("model.obj", e))?;
    } else if let Some(py_src) = extract_fenced_block(&spec_text, "python") {
        std::fs::write(out_base.join("build_model.py"), &py_src)
            .map_err(|e| saved("build_model.py", e))?;
        written_paths.push(format!("{output_dir}/build_model.py"));
        let tool_ctx = ctx.tool_exec_ctx("build_3d");
        let built = ctx
            .core
            .tools
            .execute(
                "run_python",
                json!({ "code": py_src, "timeout_secs": 60 }),
                &tool_ctx,
            )
            .await;
        if built.is_error {
            return Err(format!("The mesh builder script failed: {}", built.content));
        }
    }
    // With neither block, the model may have written the file with its tools.
    let mesh = std::fs::read_to_string(&obj_path)
        .map_err(|_| format!("The run produced no mesh: there is no {output_dir}/model.obj."))?;
    if !is_obj_mesh(&mesh) {
        return Err("model.obj is not a mesh: it has no vertices or no faces.".into());
    }
    let rel = format!("{output_dir}/model.obj");
    written_paths.push(rel.clone());
    items.push(JobOutputItem {
        title: rel,
        url: None,
        summary: "Generated 3D Wavefront OBJ mesh".into(),
    });

    let mut preview_note = String::new();
    if let Some(ext) = ctx.core.external_delegate() {
        if ext.supports("render_3d_preview") {
            ctx.emit_progress("Model generation: running Three.js 3D preview check");
            if let Ok(out) = run_check_3d(
                ext.as_ref(),
                &format!("job-{}-run-{}", ctx.job.id, ctx.run_id),
                json!({ "spec": { "prompt": prompt, "files": written_paths } }),
                ctx.cancel.clone(),
            )
            .await
            {
                preview_note = format!("\n\n## 3D Preview Check\n\n{}", out.content);
            }
        }
    }

    let files_note = format!(
        "\n\n## Generated Artefacts\n\n{}",
        written_paths
            .iter()
            .map(|p| format!("- `{p}`"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let markdown = format!("## 3D Model Spec\n\n{spec_text}{files_note}{preview_note}");
    let summary = format!("Generated 3D model artefacts: {}", written_paths.join(", "));

    Ok(JobRunOutput {
        kind: "model_generation".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown,
        items: items.iter().map(JobOutputItem::to_value).collect(),
        notebook_id: None,
    })
}
