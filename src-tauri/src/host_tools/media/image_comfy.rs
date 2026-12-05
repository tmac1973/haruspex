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
//! The window also follows progress over a WebSocket; nobody watches here,
//! so this only polls.

use std::time::Duration;

use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{ImageCapabilities, ImageErrorKind};
use serde_json::{json, Value};

use super::comfy_graph::{
    build_graph_with, custom_template, family_of, model_problem, needs_companions, read_history,
    resolve_companions, select_template, template_problem, templates_for, Choice, ComfyLister,
    Draw, Family, OutputImage, Template,
};
use super::image::{seen_notes, Drawn, Entry, Env, ImageArgs, Made, Miss, Resolved, SECTION};
use super::music::Server;
use crate::comfy::{ComfyCall, ComfyError};

/// The image backend this module speaks to.
pub const COMFYUI: &str = "comfyui";

/// Each call but the run itself (`HTTP_TIMEOUT_MS`).
const HTTP_TIMEOUT_MS: u64 = 120_000;
/// How long a picture may take, queue included (`GENERATION_TIMEOUT_MS`).
const GENERATION_TIMEOUT: Duration = Duration::from_secs(600);

/// One call to the server, with its key.
pub(super) fn call(server: &Server, method: &str, path: &str, body: Option<Value>) -> ComfyCall {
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
struct Lister<'a>(&'a Server);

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
pub(super) async fn queue_state(server: &Server) -> Option<(Vec<String>, Vec<String>)> {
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

/// Stop our prompt and nothing else (`cancelPrompt`): off the queue while it
/// waits, interrupted by its id while it runs, untouched when the queue can't
/// be read. Best effort: the run is ending either way.
pub(super) async fn cancel_prompt(server: &Server, prompt_id: &str) {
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
pub(super) fn view_path(file: &OutputImage) -> String {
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
async fn run(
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

/// "ComfyUI at asmodean:8188" (`imageServedBy`).
fn served_by(server: &Server) -> String {
    let host = server.host();
    if host.is_empty() || host.to_lowercase().contains("comfyui") {
        "ComfyUI".to_string()
    } else {
        format!("ComfyUI at {host}")
    }
}

/// What `entry` can do, from its workflows (`capabilitiesOf`): LoRAs only
/// where a workflow has slots for them. Editing and upscaling, which ask the
/// server, are not here: a job does neither. Nothing, when its workflow
/// can't be read.
pub fn capabilities_of(entry: &Entry) -> ImageCapabilities {
    let Ok(templates) = active_templates(entry) else {
        return ImageCapabilities::default();
    };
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
        ..ImageCapabilities::default()
    }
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
/// and as many of its LoRAs as the workflow has slots for.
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
    let can_be_transparent = templates.iter().any(Template::supports_transparent);
    let transparent = args.transparent && can_be_transparent;
    if args.transparent && !transparent {
        notes.push(
            "This model cannot make transparent images, so the background is solid.".to_string(),
        );
    }
    let template = select_template(&templates, transparent, args.seamless).ok_or_else(|| {
        Miss::pass(format!("No workflow draws with this model — {SECTION}."))
            .of_kind(ImageErrorKind::Unconfigured)
    })?;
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
    // Unique per request, so two at once aren't confused in /history.
    let client_id = uuid::Uuid::new_v4().to_string();
    let draw = Draw {
        prompt: &args.prompt,
        negative_prompt: &args.negative_prompt,
        seed,
        width: args.width,
        height: args.height,
        transparent,
    };
    let choice = Choice {
        sampler: Some(&sampler),
        loras,
    };
    let graph = build_graph_with(
        template,
        &draw,
        model,
        companions.as_ref(),
        &format!("haruspex/{client_id}"),
        choice,
    )
    .map_err(Miss::stop)?;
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
    }

    type Shared = Arc<Mutex<Seen>>;

    /// A Ming-Image 0.2 model, with its encoder and VAE on the mock server.
    const MING: &str = "ming_image_0.2_design_int8_convrot.safetensors";

    fn png() -> Vec<u8> {
        haruspex_core::image_ops::ops::image_clear_canvas(8, 8).unwrap()
    }

    fn object_info(node: &str) -> Value {
        // Each loader lists the files the tests' models need.
        let names: Vec<&str> = match node {
            "UNETLoader" => vec![MING],
            "CheckpointLoaderSimple" => vec!["sd15.safetensors"],
            "CLIPLoader" => vec!["ming_image_0.2_ling_mini_2.0_w4a8.safetensors"],
            "VAELoader" => vec!["ming_image_vae_bf16.safetensors"],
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
                get(|Path(node): Path<String>| async move { Json(object_info(&node)) }),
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

    #[test]
    fn capabilities_come_from_the_workflows() {
        let sd = capabilities_of(&entry("sd15.safetensors"));
        assert_eq!((sd.transparency, sd.seamless_tiling), (false, true));
        assert_eq!((sd.loras, sd.max_loras), (true, 2));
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
