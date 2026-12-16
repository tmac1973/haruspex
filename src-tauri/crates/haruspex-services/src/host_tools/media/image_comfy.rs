//! `generate_image` with no window, on a ComfyUI server.
//!
//! The window's `src/lib/image/comfyui/backend.ts` and `src/lib/comfyui/run.ts`
//! as Rust: what a probe checks first (a URL, workflows that match their field
//! maps, the server answering, the model there), then the family's workflow
//! filled in (`comfy_graph`), queued with `POST /prompt`, followed in
//! `/history` until its output node has the picture, and fetched from
//! `/view`. A stop takes the prompt off the queue, or interrupts it when it is
//! ours that is running; it never touches another client's job.
//!
//! An edit (`args.edit`) runs the family's edit workflow the same way, once
//! each picture is uploaded to the server's input folder
//! (`POST /upload/image`) under a name of its own. Whether the server has the
//! nodes that workflow needs is asked when an edit is made, so
//! [`capabilities_of`] stays an answer from the workflows alone. An extend
//! (`args.inpaint`) runs the plain drawing workflow from the canvas, encoded
//! under a noise mask; an edit's own mask is not sent, as in the window, and
//! the edit is held to it afterwards.
//!
//! The window also follows progress over a WebSocket. Here only the queue is
//! read, for a model turn's step ("Queued (2 ahead)", then "Drawing").

use std::time::Duration;

use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{EditPicture, ImageCapabilities, ImageErrorKind};
use serde_json::{json, Value};

use super::comfy_graph::{
    build_graph_with, custom_template, family_of, max_edit_images, model_problem, needs_companions,
    read_history, resolve_companions, select_edit_template, select_template, server_edits,
    template_problem, templates_for, Choice, ComfyLister, Draw, Family, OutputImage, Template,
};
use super::image::{seen_notes, Drawn, Entry, Env, ImageArgs, Made, Miss, Resolved, SECTION};
use super::music::Server;
use crate::comfy::{ComfyCall, ComfyError, FilePart, FormShape};

/// The image backend this module speaks to.
pub const COMFYUI: &str = "comfyui";

/// Each call but the run itself (`HTTP_TIMEOUT_MS`).
const HTTP_TIMEOUT_MS: u64 = 120_000;
/// How long a picture may take, queue included (`GENERATION_TIMEOUT_MS`).
const GENERATION_TIMEOUT: Duration = Duration::from_secs(600);

/// Where a picture for `LoadImage` goes (`uploadImage`).
pub const UPLOAD_ROUTE: &str = "/upload/image";

/// An edit asked of a model with no edit workflow (`templateFor`).
const NO_EDIT_WORKFLOW: &str = "This model can't edit pictures here — choose Qwen-Image-2.1, FLUX.2 klein 4B or Qwen-Image-Edit-2511 in Settings → Image generation.";

/// An extend asked of a custom workflow with no inpaint (`templateFor`).
const NO_INPAINT_WORKFLOW: &str =
    "This workflow can't extend a picture — a custom workflow has no inpaint.";

/// A picture the edit made has no alpha; said when one was asked for.
const EDIT_IS_OPAQUE: &str = "An edit cannot make transparent images, so the background is solid.";

/// One call to the server, with its key.
pub fn call(server: &Server, method: &str, path: &str, body: Option<Value>) -> ComfyCall {
    ComfyCall {
        base_url: server.base_url.clone(),
        api_key: server.api_key.clone(),
        method: method.into(),
        path: path.into(),
        body,
        timeout_ms: HTTP_TIMEOUT_MS,
        id: None,
    }
}

/// A failed call as the window says it (`rejectionMessage`); a server that
/// isn't there is passed over, anything else stops.
fn miss_of(e: ComfyError, path: &str) -> Miss {
    let kind = Miss::kind_of(&e);
    match e {
        ComfyError::Cancelled => Miss::stop("Cancelled."),
        ComfyError::Unreachable { message } => Miss::pass(message),
        ComfyError::Rejected { status, body } => {
            Miss::stop(super::comfy_graph::rejection_message(path, status, &body))
        }
        other => Miss::stop(other.to_string()).of_kind(kind),
    }
}

/// The server's GET answers, for the graph module's lookups.
pub struct Lister<'a>(pub &'a Server);

#[async_trait::async_trait]
impl ComfyLister for Lister<'_> {
    async fn get(&self, path: &str) -> Result<Value, String> {
        crate::comfy::comfy_json(call(self.0, "GET", path, None))
            .await
            .map_err(|e| miss_of(e, path).message)
    }
}

/// The workflows this entry draws with: the user's own when both its files
/// are set, else the family's (`activeTemplates`).
fn active_templates(entry: &Entry) -> Result<Vec<Template>, String> {
    active_templates_in(entry, family_of(entry.model.trim()))
}

/// [`active_templates`] for a model of `family`, which a job may name in
/// place of the entry's own.
fn active_templates_in(entry: &Entry, family: Family) -> Result<Vec<Template>, String> {
    let (graph_path, map_path) = (entry.workflow_path.trim(), entry.field_map_path.trim());
    match (graph_path.is_empty(), map_path.is_empty()) {
        (true, true) => return Ok(templates_for(family)),
        (false, true) => {
            return Err(format!(
                "A custom workflow is set but its field map is not — {SECTION}."
            ))
        }
        (true, false) => {
            return Err(format!(
                "A custom field map is set but its workflow is not — {SECTION}."
            ))
        }
        (false, false) => {}
    }
    let read = |path: &str| -> Result<Value, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    };
    let custom = read(graph_path)
        .and_then(|graph| Ok((graph, read(map_path)?)))
        .and_then(|(graph, map)| custom_template(family, graph, map, graph_path))
        .map_err(|e| format!("Could not read the custom workflow — {e}"))?;
    Ok(vec![custom])
}

/// What a probe does in the window: why this entry can't draw now, or the
/// workflows it draws with. Every reason passes the model over.
async fn ready(entry: &Entry, server: &Server) -> Result<Vec<Template>, Miss> {
    if server.base_url.trim().is_empty() {
        return Err(Miss::pass(format!("No backend URL is set — {SECTION}.")));
    }
    let templates = active_templates(entry).map_err(Miss::pass)?;
    // A workflow out of step with its map fails here, not forty pictures in.
    for t in &templates {
        if let Some(problem) = template_problem(t) {
            return Err(Miss::pass(format!("Workflow \"{}\": {problem}", t.id())));
        }
    }
    let lister = Lister(server);
    lister.get("/system_stats").await.map_err(Miss::pass)?;
    let model = entry.model.trim();
    if let Some(problem) = model_problem(&lister, family_of(model), model).await {
        return Err(Miss::pass(problem));
    }
    Ok(templates)
}

/// The prompt ids the server is running and has waiting, or `None` when it
/// can't say (`queueState`).
pub async fn queue_state(server: &Server) -> Option<(Vec<String>, Vec<String>)> {
    let q = crate::comfy::comfy_json(call(server, "GET", "/queue", None))
        .await
        .ok()?;
    let ids = |key: &str| -> Vec<String> {
        q.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|e| e.get(1).and_then(Value::as_str).map(String::from))
            .collect()
    };
    Some((ids("queue_running"), ids("queue_pending")))
}

/// What our prompt is doing, for its step's progress line, from the queue;
/// `None` once the queue no longer has it.
fn phase_in(running: &[String], pending: &[String], prompt_id: &str) -> Option<String> {
    if running.iter().any(|id| id == prompt_id) {
        return Some("Drawing".into());
    }
    match pending.iter().position(|id| id == prompt_id)? {
        0 => Some("Queued".into()),
        ahead => Some(format!("Queued ({ahead} ahead)")),
    }
}

/// Stop our prompt and nothing else (`cancelPrompt`): off the queue while it
/// waits, interrupted by its id while it runs, untouched when the queue can't
/// be read. Best effort: the run is ending either way.
pub async fn cancel_prompt(server: &Server, prompt_id: &str) {
    let Some((running, pending)) = queue_state(server).await else {
        return;
    };
    let body = if pending.iter().any(|id| id == prompt_id) {
        ("/queue", json!({ "delete": [prompt_id] }))
    } else if running.iter().any(|id| id == prompt_id) {
        ("/interrupt", json!({ "prompt_id": prompt_id }))
    } else {
        return;
    };
    let _ = crate::comfy::comfy_json(call(server, "POST", body.0, Some(body.1))).await;
}

/// `/view` for one saved file (`viewPath`).
pub fn view_path(file: &OutputImage) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("filename", &file.filename)
        .append_pair("subfolder", &file.subfolder)
        .append_pair(
            "type",
            if file.kind.is_empty() {
                "output"
            } else {
                &file.kind
            },
        )
        .finish();
    format!("/view?{query}")
}

/// Queue `graph`, follow it to the end, and fetch what `output_node` saved.
pub async fn run(
    server: &Server,
    graph: Value,
    output_node: &str,
    client_id: &str,
    cancel: &CancellationToken,
    poll: Duration,
) -> Result<Vec<u8>, Miss> {
    let started = std::time::Instant::now();
    // Not stoppable: a prompt sent and abandoned would still run. A stop
    // while it is being sent takes it off the queue once it is there.
    let body = json!({ "prompt": graph, "client_id": client_id });
    let sent = crate::comfy::comfy_json(call(server, "POST", "/prompt", Some(body)))
        .await
        .map_err(|e| miss_of(e, "/prompt"))?;
    let prompt_id = sent
        .get("prompt_id")
        .and_then(Value::as_str)
        .ok_or_else(|| Miss::stop("The image backend queued nothing for this workflow."))?
        .to_string();

    let history_path = format!("/history/{}", urlencoding::encode(&prompt_id));
    let files = loop {
        if started.elapsed() > GENERATION_TIMEOUT {
            cancel_prompt(server, &prompt_id).await;
            return Err(Miss::stop(format!(
                "The image backend did not finish within {}s.",
                GENERATION_TIMEOUT.as_secs()
            ))
            .of_kind(ImageErrorKind::Timeout));
        }
        tokio::select! {
            _ = cancel.cancelled() => {
                cancel_prompt(server, &prompt_id).await;
                return Err(Miss::stop("Cancelled."));
            }
            _ = tokio::time::sleep(poll) => {}
        }
        if crate::host_tools::progress::watched() {
            if let Some((running, pending)) = queue_state(server).await {
                if let Some(what) = phase_in(&running, &pending, &prompt_id) {
                    crate::host_tools::progress::set_phase(&what);
                }
            }
        }
        let history = crate::comfy::comfy_json(call(server, "GET", &history_path, None))
            .await
            .map_err(|e| miss_of(e, &history_path))?;
        match read_history(&history, &prompt_id, output_node) {
            Ok(Some(files)) => break files,
            Ok(None) => continue,
            Err(failed) => return Err(Miss::stop(failed)),
        }
    };
    let first = files
        .first()
        .ok_or_else(|| Miss::stop("The image backend returned no image."))?;
    let view = view_path(first);
    super::image::stoppable(
        call(server, "GET", &view, None),
        cancel,
        |c| crate::comfy::raw_from(c, crate::comfy::COMFYUI),
        miss_of,
    )
    .await
}

/// Upload one of an edit's pictures into the server's input folder, under a
/// name of its own so two edits at once can't swap pictures; what
/// `LoadImage` takes (`uploadImage`). `overwrite`, so that name is kept.
async fn upload(
    server: &Server,
    picture: &EditPicture,
    cancel: &CancellationToken,
) -> Result<String, Miss> {
    upload_as(server, picture, "haruspex-edit", cancel).await
}

/// [`upload`] under `prefix`, as `haruspex-upscale` for an upscale.
pub async fn upload_as(
    server: &Server,
    picture: &EditPicture,
    prefix: &str,
    cancel: &CancellationToken,
) -> Result<String, Miss> {
    let name = format!("{prefix}-{}.png", uuid::Uuid::new_v4());
    let parts = vec![FilePart {
        field: "image".to_string(),
        filename: name,
        bytes: picture.bytes.clone(),
    }];
    let mut c = call(
        server,
        "POST",
        UPLOAD_ROUTE,
        Some(json!({ "overwrite": "true" })),
    );
    let id = uuid::Uuid::new_v4().to_string();
    c.id = Some(id.clone());
    let answer = tokio::select! {
        _ = cancel.cancelled() => {
            crate::comfy::comfy_cancel(id);
            return Err(Miss::stop("Cancelled."));
        }
        out = crate::comfy::upload_json(c, crate::comfy::COMFYUI, parts, FormShape::Fields) => {
            out.map_err(|e| miss_of(e, UPLOAD_ROUTE))?
        }
    };
    let text = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or("");
    match (text("name"), text("subfolder")) {
        ("", _) => Err(Miss::stop(
            "The image backend did not say where it put the picture.",
        )),
        (name, "") => Ok(name.to_string()),
        (name, sub) => Ok(format!("{sub}/{name}")),
    }
}

/// The edit workflow for `pictures` pictures with `family`, or why this
/// entry can't edit them. Each reason passes the model over, before anything
/// is uploaded: no edit workflow (`templateFor`), more pictures than the
/// family combines (`MAX_EDIT_IMAGES`), or a server without the nodes the
/// workflow needs (`serverEdits`).
async fn edit_template<'a>(
    entry: &Entry,
    server: &Server,
    family: Family,
    templates: &'a [Template],
    pictures: usize,
) -> Result<&'a Template, Miss> {
    let unconfigured = |message: String| Miss::pass(message).of_kind(ImageErrorKind::Unconfigured);
    let template = select_edit_template(templates)
        .ok_or_else(|| unconfigured(NO_EDIT_WORKFLOW.to_string()))?;
    if u32::try_from(pictures).map_or(true, |n| n > max_edit_images(family)) {
        return Err(unconfigured(format!(
            "{} can't combine {pictures} pictures in one edit.",
            entry.name
        )));
    }
    if !server_edits(&Lister(server), family).await {
        return Err(unconfigured(format!("{} can't edit pictures.", entry.name)));
    }
    Ok(template)
}

/// "ComfyUI at asmodean:8188" (`imageServedBy`).
pub fn served_by(server: &Server) -> String {
    let host = server.host();
    if host.is_empty() || host.to_lowercase().contains("comfyui") {
        "ComfyUI".to_string()
    } else {
        format!("ComfyUI at {host}")
    }
}

/// What `entry` can do, from its workflows (`capabilitiesOf`): LoRAs only
/// where a workflow has slots for them, and edits where the family has an
/// edit workflow, of as many pictures as it combines. The window also asks
/// the server whether it has the nodes an edit needs; here that is asked
/// when an edit is made, which passes the model over when it can't. Upscaling
/// is not here: a job does none. Nothing, when its workflow can't be read.
pub fn capabilities_of(entry: &Entry) -> ImageCapabilities {
    let Ok(templates) = active_templates(entry) else {
        return ImageCapabilities::default();
    };
    let edit = templates.iter().any(Template::supports_edit);
    let slots = templates
        .iter()
        .map(Template::lora_slots)
        .max()
        .unwrap_or(0);
    let slots = u32::try_from(slots).unwrap_or(u32::MAX);
    ImageCapabilities {
        transparency: templates.iter().any(Template::supports_transparent),
        seamless_tiling: templates.iter().any(Template::supports_seamless),
        loras: slots > 0,
        max_loras: slots,
        edit,
        max_edit_images: if edit {
            max_edit_images(family_of(entry.model.trim()))
        } else {
            0
        },
    }
}

/// `entry`'s workflows can extend a picture: one has an inpaint binding
/// (`capabilities().inpaint`).
pub fn inpaints(entry: &Entry) -> bool {
    active_templates(entry).is_ok_and(|all| all.iter().any(Template::supports_inpaint))
}

/// Draw on `entry`'s ComfyUI server with its model family's workflow.
#[cfg(test)]
pub async fn draw_on(
    entry: &Entry,
    server: &Server,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Made, Miss> {
    draw_drawn(entry, server, args, seed, cancel, env)
        .await
        .map(|drawn| drawn.made)
}

/// [`draw_on`], with what it resolved (`prepare`): the checkpoint the
/// request names or the entry's, the request's sampler or the workflow's,
/// and as many of its LoRAs as the workflow has slots for. With pictures in
/// `args.edit` it edits them with the family's edit workflow, which a
/// drawing never gets; the result is sized from the first picture.
pub async fn draw_drawn(
    entry: &Entry,
    server: &Server,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Drawn, Miss> {
    ready(entry, server).await?;
    let model = if args.checkpoint.trim().is_empty() {
        entry.model.trim()
    } else {
        args.checkpoint.trim()
    };
    let family = family_of(model);
    let templates = active_templates_in(entry, family).map_err(Miss::pass)?;

    let mut notes = Vec::new();
    let editing = !args.edit.is_empty();
    let (template, transparent) = if args.inpaint.is_some() {
        // Extending: the plain drawing workflow, from the canvas (`templateFor`).
        let template = templates
            .iter()
            .find(|t| t.supports_inpaint())
            .ok_or_else(|| Miss::pass(NO_INPAINT_WORKFLOW).of_kind(ImageErrorKind::Unconfigured))?;
        (template, false)
    } else if editing {
        if args.transparent {
            notes.push(EDIT_IS_OPAQUE.to_string());
        }
        let template = edit_template(entry, server, family, &templates, args.edit.len()).await?;
        (template, false)
    } else {
        let can_be_transparent = templates.iter().any(Template::supports_transparent);
        let transparent = args.transparent && can_be_transparent;
        if args.transparent && !transparent {
            notes.push(
                "This model cannot make transparent images, so the background is solid."
                    .to_string(),
            );
        }
        let template =
            select_template(&templates, transparent, args.seamless).ok_or_else(|| {
                Miss::pass(format!("No workflow draws with this model — {SECTION}."))
                    .of_kind(ImageErrorKind::Unconfigured)
            })?;
        (template, transparent)
    };
    let sampler = args
        .sampler
        .clone()
        .unwrap_or_else(|| template.default_sampler());
    let loras = &args.loras[..args.loras.len().min(template.lora_slots())];
    let companions = if needs_companions(template) {
        Some(
            resolve_companions(&Lister(server), family, model)
                .await
                .map_err(Miss::pass)?,
        )
    } else {
        None
    };
    let mut pictures = Vec::with_capacity(args.edit.len());
    for picture in &args.edit {
        pictures.push(upload(server, picture, cancel).await?);
    }
    // Unique per request, so two at once aren't confused in /history.
    let client_id = uuid::Uuid::new_v4().to_string();
    let draw = Draw {
        prompt: &args.prompt,
        negative_prompt: &args.negative_prompt,
        seed,
        width: args.width,
        height: args.height,
        transparent,
        pictures: &pictures,
    };
    let choice = Choice {
        sampler: Some(&sampler),
        loras,
    };
    let mut graph = build_graph_with(
        template,
        &draw,
        model,
        companions.as_ref(),
        &format!("haruspex/{client_id}"),
        choice,
    )
    .map_err(Miss::stop)?;
    if let Some(inpaint) = &args.inpaint {
        let picture = |bytes: &Vec<u8>| EditPicture {
            name: "image.png".into(),
            bytes: bytes.clone(),
        };
        let canvas = upload_as(
            server,
            &picture(&inpaint.canvas),
            "haruspex-inpaint",
            cancel,
        )
        .await?;
        let mask = upload_as(server, &picture(&inpaint.mask), "haruspex-mask", cancel).await?;
        template
            .apply_inpaint(&mut graph, (&canvas, &mask), (args.width, args.height))
            .map_err(Miss::stop)?;
    }
    // ComfyUI is asked half as often as a toolchest job: a picture there
    // takes longer, and the window polls it every 2 s.
    let bytes = run(
        server,
        graph,
        template.output_node(),
        &client_id,
        cancel,
        env.poll * 2,
    )
    .await?;

    notes.splice(0..0, seen_notes(&bytes, transparent));
    if family.non_commercial() {
        notes.push(super::image::NON_COMMERCIAL.to_string());
    }
    Ok(Drawn {
        made: Made {
            bytes,
            seed,
            model: model.to_string(),
            served_by: served_by(server),
            notes,
            cost_usd: None,
        },
        resolved: Resolved {
            sampler,
            loras: loras.to_vec(),
            seam_failed: None,
            transparency_failed: None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Bytes;
    use axum::extract::{Path, Query, State};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// What the mock server was asked, and how many history polls say "not yet".
    #[derive(Default)]
    struct Seen {
        prompts: Vec<Value>,
        polls: usize,
        not_yet: usize,
        interrupted: Vec<Value>,
        deleted: Vec<Value>,
        running: bool,
        fail: Option<Value>,
        /// Each upload's multipart body, as text.
        uploads: Vec<String>,
        /// A ComfyUI from before the edit nodes: Qwen-Image-2.1's encoder
        /// takes no pictures, and there is no `ReferenceLatent`.
        old: bool,
    }

    type Shared = Arc<Mutex<Seen>>;

    /// A Ming-Image 0.2 model, with its encoder and VAE on the mock server.
    const MING: &str = "ming_image_0.2_design_int8_convrot.safetensors";
    /// Qwen-Image-2.1 and FLUX.2 klein 4B, each with its files there too.
    const QWEN21: &str = "qwen_image_2.1_int8_convrot.safetensors";
    const KLEIN: &str = "flux-2-klein-4b-fp8.safetensors";

    fn png() -> Vec<u8> {
        haruspex_core::image_ops::ops::image_clear_canvas(8, 8).unwrap()
    }

    fn object_info(node: &str, old: bool) -> Value {
        match (node, old) {
            ("TextEncodeQwenImage21", true) => {
                return json!({ node: { "input": { "required": { "clip": ["CLIP"] } } } })
            }
            ("TextEncodeQwenImage21", false) => {
                return json!({ node: { "input": { "required": { "clip": ["CLIP"] },
                    "optional": { "vae": ["VAE"], "images": ["AUTOGROW"] } } } })
            }
            ("ReferenceLatent", true) => return json!({}),
            ("ReferenceLatent", false) => {
                return json!({ node: { "input": { "required": { "conditioning": ["CONDITIONING"] } } } })
            }
            _ => {}
        }
        // Each loader lists the files the tests' models need.
        let names: Vec<&str> = match node {
            "UNETLoader" => vec![MING, QWEN21, KLEIN],
            "CheckpointLoaderSimple" => vec!["sd15.safetensors"],
            "CLIPLoader" => vec![
                "ming_image_0.2_ling_mini_2.0_w4a8.safetensors",
                "qwen3vl_8b_int8_convrot.safetensors",
                "qwen_3_4b.safetensors",
            ],
            "VAELoader" => vec![
                "ming_image_vae_bf16.safetensors",
                "qwen_image_2.1_vae_bf16.safetensors",
                "flux2-vae.safetensors",
            ],
            _ => vec![],
        };
        let input = match node {
            "UNETLoader" => "unet_name",
            "CheckpointLoaderSimple" => "ckpt_name",
            "CLIPLoader" => "clip_name",
            "VAELoader" => "vae_name",
            _ => "lora_name",
        };
        json!({ node: { "input": { "required": { input: [names] } } } })
    }

    async fn server(seen: Shared) -> String {
        let app = Router::new()
            .route(
                "/system_stats",
                get(|| async { Json(json!({ "devices": [{ "name": "R9700" }] })) }),
            )
            .route(
                "/object_info/{node}",
                get(
                    |State(seen): State<Shared>, Path(node): Path<String>| async move {
                        let old = seen.lock().unwrap().old;
                        Json(object_info(&node, old))
                    },
                ),
            )
            .route(
                "/upload/image",
                post(|State(seen): State<Shared>, body: Bytes| async move {
                    let text = String::from_utf8_lossy(&body).into_owned();
                    let name = text
                        .split("filename=\"")
                        .nth(1)
                        .and_then(|rest| rest.split('"').next())
                        .unwrap_or("")
                        .to_string();
                    assert!(text.contains("name=\"overwrite\"\r\n\r\ntrue"), "{text}");
                    seen.lock().unwrap().uploads.push(text);
                    Json(json!({ "name": name, "subfolder": "edits", "type": "input" }))
                }),
            )
            .route(
                "/prompt",
                post(
                    |State(seen): State<Shared>, Json(body): Json<Value>| async move {
                        seen.lock().unwrap().prompts.push(body);
                        Json(json!({ "prompt_id": "p-1" }))
                    },
                ),
            )
            .route(
                "/history/{id}",
                get(
                    |State(seen): State<Shared>, Path(id): Path<String>| async move {
                        let mut s = seen.lock().unwrap();
                        s.polls += 1;
                        if let Some(fail) = &s.fail {
                            return Json(json!({ id: fail }));
                        }
                        if s.polls <= s.not_yet {
                            return Json(json!({}));
                        }
                        let prompt = s.prompts.last().cloned().unwrap_or_default();
                        let node = prompt["prompt"]
                            .as_object()
                            .and_then(|g| g.iter().find(|(_, n)| n["class_type"] == "SaveImage"))
                            .map(|(id, _)| id.clone())
                            .unwrap_or_default();
                        Json(
                            json!({ id: { "status": { "status_str": "success", "completed": true },
                        "outputs": { node: { "images": [
                            { "filename": "haruspex/a b.png", "subfolder": "", "type": "output" }
                        ] } } } }),
                        )
                    },
                ),
            )
            .route(
                "/view",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    assert_eq!(
                        q.get("filename").map(String::as_str),
                        Some("haruspex/a b.png")
                    );
                    png()
                }),
            )
            .route(
                "/queue",
                get(|State(seen): State<Shared>| async move {
                    let running = seen.lock().unwrap().running;
                    if running {
                        Json(json!({ "queue_running": [[0, "p-1"]], "queue_pending": [] }))
                    } else {
                        Json(json!({ "queue_running": [], "queue_pending": [[0, "p-1"]] }))
                    }
                })
                .post(
                    |State(seen): State<Shared>, Json(body): Json<Value>| async move {
                        seen.lock().unwrap().deleted.push(body);
                        Json(json!({}))
                    },
                ),
            )
            .route(
                "/interrupt",
                post(
                    |State(seen): State<Shared>, Json(body): Json<Value>| async move {
                        seen.lock().unwrap().interrupted.push(body);
                        Json(json!({}))
                    },
                ),
            )
            .with_state(seen);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn env() -> Env {
        Env {
            poll: Duration::from_millis(5),
            retry_wait: Duration::from_millis(5),
            proxy: None,
            local: None,
            openrouter_base: String::new(),
            db: None,
            events: None,
        }
    }

    fn entry(model: &str) -> Entry {
        Entry {
            name: "Ming".into(),
            backend: COMFYUI.into(),
            model: model.into(),
            ..Entry::default()
        }
    }

    fn args(transparent: bool) -> ImageArgs {
        let mut call = json!({ "prompt": "a red fox" });
        if transparent {
            call["transparent"] = json!(true);
        }
        super::super::image::parse_args(&call).unwrap()
    }

    async fn draw(
        seen: &Shared,
        model: &str,
        transparent: bool,
        cancel: &CancellationToken,
    ) -> Result<Made, Miss> {
        let base = server(seen.clone()).await;
        let server = Server {
            base_url: base,
            api_key: String::new(),
        };
        draw_on(
            &entry(model),
            &server,
            &args(transparent),
            42,
            cancel,
            &env(),
        )
        .await
    }

    #[test]
    fn the_queue_says_whether_our_prompt_waits_or_draws() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (other, ours) = (ids(&["a"]), ids(&["b", "c", "ours"]));
        assert_eq!(
            phase_in(&other, &ours, "ours").as_deref(),
            Some("Queued (2 ahead)")
        );
        assert_eq!(
            phase_in(&other, &ids(&["ours"]), "ours").as_deref(),
            Some("Queued")
        );
        assert_eq!(
            phase_in(&ids(&["ours"]), &[], "ours").as_deref(),
            Some("Drawing")
        );
        assert_eq!(phase_in(&other, &[], "ours"), None);
    }

    #[tokio::test]
    async fn a_picture_is_queued_followed_and_fetched() {
        let seen: Shared = Arc::new(Mutex::new(Seen {
            not_yet: 2,
            ..Seen::default()
        }));

        let made = draw(&seen, MING, true, &CancellationToken::new())
            .await
            .unwrap();

        let s = seen.lock().unwrap();
        assert_eq!(s.prompts.len(), 1);
        assert_eq!(s.polls, 3, "two not-yets, then done");
        let graph = s.prompts[0]["prompt"].as_object().unwrap();
        let text = serde_json::to_string(graph).unwrap();
        assert!(
            text.contains("RGBA, 4-channel, transparent background. a red fox"),
            "{text}"
        );
        assert!(
            text.contains("\"seed\":42") || text.contains("\"noise_seed\":42"),
            "{text}"
        );
        let save = graph
            .values()
            .find(|n| n["class_type"] == "SaveImage")
            .unwrap();
        assert!(save["inputs"]["filename_prefix"]
            .as_str()
            .unwrap()
            .starts_with("haruspex/"));
        assert_eq!(made.bytes, png());
        assert!(
            made.served_by.starts_with("ComfyUI at 127.0.0.1:"),
            "{}",
            made.served_by
        );
        assert!(!made.notes.iter().any(|n| n.contains("non-commercial")));
    }

    #[tokio::test]
    async fn a_failed_run_stops_with_what_comfyui_said() {
        let seen: Shared = Arc::new(Mutex::new(Seen {
            fail: Some(
                json!({ "status": { "status_str": "error", "completed": false,
                "messages": [["execution_error", { "node_type": "KSampler",
                    "exception_message": "HIP out of memory" }]] } }),
            ),
            ..Seen::default()
        }));
        let miss = draw(&seen, MING, false, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(!miss.pass_over);
        assert!(miss.message.contains("KSampler"), "{}", miss.message);
        assert!(miss.message.contains("out of memory"), "{}", miss.message);
    }

    #[tokio::test]
    async fn a_stop_takes_a_waiting_prompt_off_the_queue_and_interrupts_only_ours_running() {
        for running in [false, true] {
            let seen: Shared = Arc::new(Mutex::new(Seen {
                not_yet: usize::MAX,
                running,
                ..Seen::default()
            }));
            let cancel = CancellationToken::new();
            let stopper = cancel.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(60)).await;
                stopper.cancel();
            });
            let miss = draw(&seen, MING, false, &cancel).await.unwrap_err();
            assert_eq!(miss.message, "Cancelled.");
            let s = seen.lock().unwrap();
            if running {
                assert_eq!(s.interrupted, vec![json!({ "prompt_id": "p-1" })]);
                assert!(s.deleted.is_empty());
            } else {
                assert_eq!(s.deleted, vec![json!({ "delete": ["p-1"] })]);
                assert!(s.interrupted.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn a_missing_url_a_half_custom_workflow_or_a_missing_model_is_passed_over() {
        let cancel = CancellationToken::new();
        let no_url = draw_on(
            &entry(MING),
            &Server {
                base_url: String::new(),
                api_key: String::new(),
            },
            &args(false),
            1,
            &cancel,
            &env(),
        )
        .await
        .unwrap_err();
        assert!(no_url.pass_over && no_url.message.starts_with("No backend URL is set"));

        let half = Entry {
            workflow_path: "/tmp/wf.json".into(),
            ..entry(MING)
        };
        let err = active_templates(&half).err().unwrap();
        assert!(
            err.starts_with("A custom workflow is set but its field map is not"),
            "{err}"
        );

        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let missing = draw(&seen, "nope.safetensors", false, &cancel)
            .await
            .unwrap_err();
        assert!(missing.pass_over, "{}", missing.message);
        assert!(seen.lock().unwrap().prompts.is_empty());
    }

    /// Draw `args` with an SD checkpoint, whose workflows have two LoRA slots;
    /// the graph sent, and what was resolved.
    async fn draw_sd(args: &ImageArgs) -> (Value, Drawn) {
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let base = server(seen.clone()).await;
        let server = Server {
            base_url: base,
            api_key: String::new(),
        };
        let drawn = draw_drawn(
            &entry("sd15.safetensors"),
            &server,
            args,
            42,
            &CancellationToken::new(),
            &env(),
        )
        .await
        .unwrap();
        let graph = seen.lock().unwrap().prompts[0]["prompt"].clone();
        (graph, drawn)
    }

    #[tokio::test]
    async fn a_job_s_negative_prompt_sampler_and_loras_reach_the_graph() {
        use haruspex_core::job_images::{LoraRef, SamplerSettings};
        let lora = |name: &str| LoraRef {
            name: name.into(),
            strength: 0.5,
        };
        let sampler = SamplerSettings {
            name: "dpmpp_2m".into(),
            steps: 20,
            cfg: 5.5,
        };
        let job = ImageArgs {
            negative_prompt: "blurry, text".into(),
            sampler: Some(sampler.clone()),
            // One more than the workflow has slots for.
            loras: vec![lora("a.safetensors"), lora("b.safetensors"), lora("c")],
            ..args(false)
        };
        let (graph, drawn) = draw_sd(&job).await;
        assert_eq!(graph["5"]["inputs"]["text"], "blurry, text");
        assert_eq!(graph["7"]["inputs"]["sampler_name"], "dpmpp_2m");
        assert_eq!(graph["7"]["inputs"]["steps"], 20);
        assert_eq!(graph["7"]["inputs"]["cfg"], 5.5);
        assert_eq!(graph["2"]["inputs"]["lora_name"], "a.safetensors");
        assert_eq!(graph["3"]["inputs"]["lora_name"], "b.safetensors");
        assert_eq!(graph["3"]["inputs"]["strength_clip"], 0.5);
        assert_eq!(drawn.resolved.sampler, sampler);
        assert_eq!(
            drawn.resolved.loras,
            [lora("a.safetensors"), lora("b.safetensors")]
        );

        // One LoRA: the second slot goes, and the chain ends at the first.
        let one = ImageArgs {
            loras: vec![lora("a.safetensors")],
            ..args(false)
        };
        let (graph, drawn) = draw_sd(&one).await;
        assert!(graph.get("3").is_none());
        assert_eq!(graph["2"]["inputs"]["lora_name"], "a.safetensors");
        assert!(!serde_json::to_string(&graph).unwrap().contains("[\"3\","));
        // No sampler asked for: the workflow's own, as it ran.
        assert_eq!(drawn.resolved.sampler.name, "euler_ancestral");
        assert_eq!(drawn.resolved.sampler.steps, 28);
    }

    #[tokio::test]
    async fn a_seamless_request_draws_with_the_seamless_workflow() {
        let job = ImageArgs {
            seamless: true,
            ..args(false)
        };
        let (graph, drawn) = draw_sd(&job).await;
        assert_eq!(graph["8"]["class_type"], "CircularVAEDecode");
        assert_eq!(graph["11"]["class_type"], "SeamlessTile");
        assert_eq!(drawn.resolved.seam_failed, None);
        let (plain, _) = draw_sd(&args(false)).await;
        assert_eq!(plain["8"]["class_type"], "VAEDecode");
    }

    #[tokio::test]
    async fn the_generate_image_tool_sends_no_negative_prompt_and_no_loras() {
        let (graph, drawn) = draw_sd(&args(false)).await;
        // The workflow's own empty negative, untouched.
        assert_eq!(graph["5"]["inputs"]["text"], "");
        assert!(graph.get("2").is_none() && graph.get("3").is_none());
        assert_eq!(graph["7"]["inputs"]["sampler_name"], "euler_ancestral");
        assert!(drawn.resolved.loras.is_empty());
    }

    #[tokio::test]
    async fn a_job_s_checkpoint_draws_in_place_of_the_entry_s() {
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let base = server(seen.clone()).await;
        let server = Server {
            base_url: base,
            api_key: String::new(),
        };
        let job = ImageArgs {
            checkpoint: "sd15.safetensors".into(),
            ..args(false)
        };
        // The entry is Ming; the request names an SD checkpoint.
        let drawn = draw_drawn(
            &entry(MING),
            &server,
            &job,
            1,
            &CancellationToken::new(),
            &env(),
        )
        .await
        .unwrap();
        assert_eq!(drawn.made.model, "sd15.safetensors");
        let graph = seen.lock().unwrap().prompts[0]["prompt"].clone();
        assert_eq!(graph["1"]["inputs"]["ckpt_name"], "sd15.safetensors");
    }

    /// `args` asking to edit `n` small pictures, each with its own bytes.
    fn edit_args(n: usize) -> ImageArgs {
        ImageArgs {
            prompt: "make it night".into(),
            edit: (0..n)
                .map(|i| EditPicture {
                    name: format!("p{i}.png"),
                    bytes: format!("PNG picture {i}").into_bytes(),
                })
                .collect(),
            ..args(false)
        }
    }

    /// Edit with `model` on a mock server (`old`: before the edit nodes);
    /// what the server saw, and the result.
    async fn edit_on(model: &str, old: bool, job: &ImageArgs) -> (Shared, Result<Drawn, Miss>) {
        let seen: Shared = Arc::new(Mutex::new(Seen {
            old,
            ..Seen::default()
        }));
        let server = Server {
            base_url: server(seen.clone()).await,
            api_key: String::new(),
        };
        let out = draw_drawn(
            &entry(model),
            &server,
            job,
            7,
            &CancellationToken::new(),
            &env(),
        )
        .await;
        (seen, out)
    }

    #[tokio::test]
    async fn an_edit_uploads_each_picture_and_binds_it_into_the_workflow() {
        let (seen, out) = edit_on(QWEN21, false, &edit_args(2)).await;
        let drawn = out.unwrap();
        let s = seen.lock().unwrap();
        assert_eq!(s.uploads.len(), 2);
        let names: Vec<String> = s
            .uploads
            .iter()
            .map(|u| {
                assert!(
                    u.contains("name=\"image\"; filename=\"haruspex-edit-"),
                    "{u}"
                );
                u.split("filename=\"")
                    .nth(1)
                    .unwrap()
                    .split('"')
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_ne!(names[0], names[1], "each under a name of its own");
        assert!(s.uploads[0].contains("PNG picture 0") && s.uploads[1].contains("PNG picture 1"));
        let graph = &s.prompts[0]["prompt"];
        assert_eq!(graph["4"]["class_type"], "TextEncodeQwenImage21");
        assert_eq!(
            graph["4"]["inputs"]["images.image_2"],
            json!(["edit_image_2", 0])
        );
        // The name the server gave, in the folder it put it in.
        assert_eq!(
            graph["edit_image_1"]["inputs"]["image"],
            format!("edits/{}", names[0])
        );
        assert_eq!(graph["4"]["inputs"]["prompt"], "make it night");
        assert_eq!(graph["7"]["inputs"]["seed"], 7);
        assert_eq!(graph["7"]["inputs"]["latent_image"], json!(["4", 2]));
        assert_eq!(
            graph["2"]["inputs"]["clip_name"],
            "qwen3vl_8b_int8_convrot.safetensors"
        );
        assert_eq!(drawn.made.bytes, png());
        assert_eq!(drawn.made.model, QWEN21);
        assert!(drawn
            .made
            .notes
            .iter()
            .any(|n| n == super::super::image::NON_COMMERCIAL));
    }

    #[tokio::test]
    async fn a_klein_edit_takes_four_pictures_and_passes_five_over() {
        let (seen, out) = edit_on(KLEIN, false, &edit_args(4)).await;
        out.unwrap();
        {
            let s = seen.lock().unwrap();
            assert_eq!(s.uploads.len(), 4);
            let graph = &s.prompts[0]["prompt"];
            assert_eq!(
                graph["11"]["inputs"]["positive"],
                json!(["edit_positive_4", 0])
            );
            assert_eq!(
                graph["edit_scale_1"]["class_type"],
                "ImageScaleToTotalPixels"
            );
        }

        let (seen, out) = edit_on(KLEIN, false, &edit_args(5)).await;
        let miss = out.unwrap_err();
        assert!(miss.pass_over);
        assert_eq!(miss.kind, ImageErrorKind::Unconfigured);
        assert_eq!(miss.message, "Ming can't combine 5 pictures in one edit.");
        let s = seen.lock().unwrap();
        assert!(s.uploads.is_empty() && s.prompts.is_empty());
    }

    #[tokio::test]
    async fn a_family_or_a_server_that_cannot_edit_is_passed_over_before_uploading() {
        // Ming has no edit workflow.
        let (seen, out) = edit_on(MING, false, &edit_args(1)).await;
        let miss = out.unwrap_err();
        assert!(miss.pass_over);
        assert_eq!(miss.kind, ImageErrorKind::Unconfigured);
        assert_eq!(miss.message, NO_EDIT_WORKFLOW);
        assert!(seen.lock().unwrap().uploads.is_empty());

        // A ComfyUI from before the edit nodes draws with these but can't edit.
        for model in [QWEN21, KLEIN] {
            let (seen, out) = edit_on(model, true, &edit_args(1)).await;
            let miss = out.unwrap_err();
            assert!(miss.pass_over, "{model}");
            assert_eq!(miss.kind, ImageErrorKind::Unconfigured);
            assert_eq!(miss.message, "Ming can't edit pictures.");
            let s = seen.lock().unwrap();
            assert!(s.uploads.is_empty() && s.prompts.is_empty(), "{model}");
        }
    }

    #[tokio::test]
    async fn a_drawing_never_runs_an_edit_workflow() {
        for model in [QWEN21, KLEIN] {
            for transparent in [false, true] {
                let (seen, out) = edit_on(model, false, &args(transparent)).await;
                out.unwrap();
                let s = seen.lock().unwrap();
                assert!(s.uploads.is_empty());
                let text = serde_json::to_string(&s.prompts[0]["prompt"]).unwrap();
                assert!(
                    !text.contains("edit_image") && !text.contains("LoadImage"),
                    "{text}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_transparent_edit_says_its_background_is_solid() {
        let job = ImageArgs {
            transparent: true,
            ..edit_args(1)
        };
        let (seen, out) = edit_on(QWEN21, false, &job).await;
        let drawn = out.unwrap();
        assert!(drawn.made.notes.iter().any(|n| n == EDIT_IS_OPAQUE));
        // The plain edit graph: no alpha wrapper on the prompt.
        let s = seen.lock().unwrap();
        assert_eq!(
            s.prompts[0]["prompt"]["4"]["inputs"]["prompt"],
            "make it night"
        );
    }

    #[test]
    fn capabilities_come_from_the_workflows() {
        let sd = capabilities_of(&entry("sd15.safetensors"));
        assert_eq!((sd.transparency, sd.seamless_tiling), (false, true));
        assert_eq!((sd.loras, sd.max_loras), (true, 2));
        assert_eq!((sd.edit, sd.max_edit_images), (false, 0));
        let edits = |model: &str| {
            let caps = capabilities_of(&entry(model));
            (caps.edit, caps.max_edit_images)
        };
        assert_eq!(edits(MING), (false, 0));
        assert_eq!(edits(QWEN21), (true, 3));
        assert_eq!(edits("qwen_image_2.1_turbo_int8.safetensors"), (true, 3));
        assert_eq!(edits(KLEIN), (true, 4));
        assert_eq!(edits("qwen_image_edit_2511_int8.safetensors"), (true, 3));
        // A half-set custom workflow can't be read: nothing.
        let half = Entry {
            workflow_path: "/tmp/wf.json".into(),
            ..entry(MING)
        };
        assert_eq!(capabilities_of(&half), ImageCapabilities::default());
    }

    #[tokio::test]
    async fn a_run_past_its_time_is_a_timeout_and_a_missing_server_unreachable() {
        let miss = miss_of(
            ComfyError::Timeout {
                message: "slow".into(),
            },
            "/prompt",
        );
        assert_eq!(
            (miss.kind, miss.pass_over),
            (ImageErrorKind::Timeout, false)
        );
        let gone = miss_of(
            ComfyError::Unreachable {
                message: "refused".into(),
            },
            "/prompt",
        );
        assert_eq!(
            (gone.kind, gone.pass_over),
            (ImageErrorKind::Unreachable, true)
        );
        assert_eq!(
            miss_of(ComfyError::Cancelled, "/prompt").kind,
            ImageErrorKind::Cancelled
        );
    }

    #[test]
    fn the_view_path_encodes_as_the_window_does() {
        let file = OutputImage {
            filename: "haruspex/a b.png".into(),
            subfolder: String::new(),
            kind: String::new(),
        };
        assert_eq!(
            view_path(&file),
            "/view?filename=haruspex%2Fa+b.png&subfolder=&type=output"
        );
    }
}
