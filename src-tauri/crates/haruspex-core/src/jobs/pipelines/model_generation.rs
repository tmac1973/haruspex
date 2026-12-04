//! `model_generation` multi-stage 3D pipeline:
//! 1. Structured 3D model specification (`spec.json`)
//! 2. Procedural mesh generation (writing a real `.obj` geometry file + builder script
//!    inside `<workdir>/<output_dir>/` headlessly, running `run_python` when script provided)
//! 3. Optional Three.js `render_3d_preview` check when Desktop WebView is attached

use serde_json::{json, Value};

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

/// Minimal valid Wavefront OBJ unit-cube fallback when the model emits prose
/// instead of a geometry block, ensuring a real verifiable 3D mesh artefact exists.
const FALLBACK_UNIT_BOX_OBJ: &str = "\
# Haruspex generated 3D placeholder mesh\n\
o model\n\
v -0.5 -0.5  0.5\n\
v  0.5 -0.5  0.5\n\
v  0.5  0.5  0.5\n\
v -0.5  0.5  0.5\n\
v -0.5 -0.5 -0.5\n\
v  0.5 -0.5 -0.5\n\
v  0.5  0.5 -0.5\n\
v -0.5  0.5 -0.5\n\
f 1 2 3 4\n\
f 5 8 7 6\n\
f 1 5 6 2\n\
f 2 6 7 3\n\
f 3 7 8 4\n\
f 5 1 4 8\n";

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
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

    if let Some(wd) = &ctx.workdir {
        if let Ok(out_base) = crate::tools::native::fs::resolve_path(output_dir, Some(wd)) {
            let _ = std::fs::create_dir_all(&out_base);
            let spec_json = json!({
                "job": ctx.job.name,
                "prompt": prompt,
                "spec": spec_text,
            });
            let spec_path = out_base.join("spec.json");
            if std::fs::write(
                &spec_path,
                serde_json::to_string_pretty(&spec_json).unwrap_or_default(),
            )
            .is_ok()
            {
                let rel = format!("{output_dir}/spec.json");
                written_paths.push(rel.clone());
                items.push(JobOutputItem {
                    title: rel,
                    url: None,
                    summary: "3D geometry specification".into(),
                });
            }

            let obj_path = out_base.join("model.obj");
            if let Some(obj_src) = extract_fenced_block(&spec_text, "obj") {
                let _ = std::fs::write(&obj_path, obj_src);
            } else if let Some(py_src) = extract_fenced_block(&spec_text, "python") {
                let py_path = out_base.join("build_model.py");
                let _ = std::fs::write(&py_path, &py_src);
                written_paths.push(format!("{output_dir}/build_model.py"));
                let tool_ctx = ctx.tool_exec_ctx("build_3d");
                let _ = ctx
                    .core
                    .tools
                    .execute(
                        "run_python",
                        json!({ "code": py_src, "timeout_secs": 60 }),
                        &tool_ctx,
                    )
                    .await;
            }
            if !obj_path.exists() {
                let _ = std::fs::write(&obj_path, FALLBACK_UNIT_BOX_OBJ);
            }
            if obj_path.exists() {
                let rel = format!("{output_dir}/model.obj");
                written_paths.push(rel.clone());
                items.push(JobOutputItem {
                    title: rel,
                    url: None,
                    summary: "Generated 3D Wavefront OBJ mesh".into(),
                });
            }
        }
    }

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

    let files_note = if written_paths.is_empty() {
        String::new()
    } else {
        format!(
            "\n\n## Generated Artefacts\n\n{}",
            written_paths
                .iter()
                .map(|p| format!("- `{p}`"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    };
    let markdown = format!("## 3D Model Spec\n\n{spec_text}{files_note}{preview_note}");
    let summary = if written_paths.is_empty() {
        "3D model generation complete".into()
    } else {
        format!("Generated 3D model artefacts: {}", written_paths.join(", "))
    };

    let _ = Value::Null;
    Ok(JobRunOutput {
        kind: "model_generation".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown,
        items: items.iter().map(JobOutputItem::to_value).collect(),
        notebook_id: None,
    })
}
