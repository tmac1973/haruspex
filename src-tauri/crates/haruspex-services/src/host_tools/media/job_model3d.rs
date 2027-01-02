//! 3D models for jobs: the core's [`JobModel3dHost`] over the same servers
//! as `generate_3d_model` and `rig_3d_model` ([`super::model_3d`]), with no
//! files: a job keeps its own.

use std::time::Duration;

use async_trait::async_trait;
use haruspex_core::db::InstanceDb;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_model3d::{
    JobModel3dHost, Made3d, Model3dKind, Model3dRequest, OnPhase, RigRequest,
};
use serde_json::{json, Map, Value};

use super::model_3d::{make_on, phase_line, Job, Order, MODELS, MODEL_JOBS, POLL, RIGS, RIG_JOBS};
use super::toolchest_pick::Kind;
use super::trimmed;
use crate::comfy::FilePart;

/// The app's 3D models, as a job uses them.
pub struct AppJobModel3d {
    db: InstanceDb,
    /// How often a job on the server is asked how it is doing.
    every: Duration,
}

impl AppJobModel3d {
    pub fn new(db: InstanceDb) -> Self {
        Self { db, every: POLL }
    }

    async fn make(
        &self,
        kind: &Kind,
        order: Order,
        cancel: &CancellationToken,
        on: OnPhase<'_>,
    ) -> Result<Made3d, String> {
        let picked = tokio::select! {
            _ = cancel.cancelled() => return Err("Cancelled.".into()),
            picked = kind.pick(&self.db, None) => picked?,
        };
        let on = |job: &Job| on(&phase_line(job));
        let made = make_on(&picked, &order, cancel, self.every, &on).await?;
        let count = |key: &str| made.job.get(key).and_then(Value::as_u64);
        Ok(Made3d {
            seed: count("seed"),
            triangles: count("triangles"),
            bones: count("joints"),
            humanoid: trimmed(made.job.get("skeleton")) == "humanoid",
            model: trimmed(picked.instance.get("id")).to_string(),
            served_by: made.served_by,
            glb: made.glb,
        })
    }
}

/// The type a picture's first bytes say it is; the server goes by the name.
fn picture_name(bytes: &[u8]) -> &'static str {
    match bytes {
        [0xff, 0xd8, ..] => "image.jpg",
        [b'R', b'I', b'F', b'F', ..] => "image.webp",
        _ => "image.png",
    }
}

/// `fields`, with the seed when one is asked for.
fn with_seed(fields: Value, seed: Option<u64>) -> Map<String, Value> {
    let Value::Object(mut fields) = fields else {
        return Map::new();
    };
    if let Some(seed) = seed {
        fields.insert("seed".into(), json!(seed));
    }
    fields
}

#[async_trait]
impl JobModel3dHost for AppJobModel3d {
    async fn ready(&self, kind: Model3dKind) -> Result<(), String> {
        let kind = match kind {
            Model3dKind::Generate => &MODELS,
            Model3dKind::Rig => &RIGS,
        };
        kind.pick(&self.db, None).await.map(|_| ())
    }

    async fn generate(
        &self,
        request: Model3dRequest,
        cancel: &CancellationToken,
        on: OnPhase<'_>,
    ) -> Result<Made3d, String> {
        let order = Order {
            route: MODEL_JOBS,
            fields: with_seed(
                json!({
                    "faces": request.faces,
                    "texture_size": request.texture_size,
                    "normal_map": true,
                }),
                request.seed,
            ),
            upload: FilePart {
                field: "image".into(),
                filename: picture_name(&request.picture).into(),
                bytes: request.picture,
            },
        };
        self.make(&MODELS, order, cancel, on).await
    }

    async fn rig(
        &self,
        request: RigRequest,
        cancel: &CancellationToken,
        on: OnPhase<'_>,
    ) -> Result<Made3d, String> {
        let order = Order {
            route: RIG_JOBS,
            fields: with_seed(
                json!({ "bone_names": request.bone_names.as_str() }),
                request.seed,
            ),
            upload: FilePart {
                field: "file".into(),
                filename: "model.glb".into(),
                bytes: request.glb,
            },
        };
        self.make(&RIGS, order, cancel, on).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Bytes,
        extract::{Path, State},
        routing::{get, post},
        Json, Router,
    };
    use haruspex_core::job_model3d::BoneNames;
    use haruspex_core::settings::{put_section_value, SettingsSection};
    use std::sync::{Arc, Mutex};

    /// What the server was asked, and how its jobs go.
    #[derive(Clone, Default)]
    struct Fake {
        seen: Arc<Mutex<Vec<String>>>,
        /// Jobs never end by themselves.
        stuck: bool,
    }

    impl Fake {
        fn saw(&self, what: impl Into<String>) {
            self.seen.lock().unwrap().push(what.into());
        }

        fn deleted(&self, id: &str) -> bool {
            let gone = format!("deleted {id}");
            self.seen.lock().unwrap().contains(&gone)
        }

        fn job(&self, id: &str) -> Value {
            match id {
                _ if self.deleted(id) => json!({ "id": id, "status": "cancelled" }),
                _ if self.stuck => json!({ "id": id, "status": "running", "phase": "shape" }),
                "m1" => json!({ "id": id, "status": "succeeded", "phase": "texture", "seed": 7,
                                "triangles": 14694 }),
                _ => json!({ "id": id, "status": "succeeded", "phase": "rigging", "seed": 9,
                             "triangles": 14694, "joints": 52, "skeleton": "humanoid" }),
            }
        }
    }

    /// A llama-toolchest with one 3D model and one rigging model.
    async fn serve(stuck: bool) -> (Fake, String) {
        let fake = Fake {
            stuck,
            ..Fake::default()
        };
        let start = |id: &'static str| {
            post(move |State(fake): State<Fake>, body: Bytes| async move {
                fake.saw(String::from_utf8_lossy(&body));
                Json(json!({ "id": id, "status": "queued", "queue_position": 1 }))
            })
        };
        let job = || {
            get(
                |State(fake): State<Fake>, Path(id): Path<String>| async move {
                    Json(fake.job(&id))
                },
            )
            .delete(
                |State(fake): State<Fake>, Path(id): Path<String>| async move {
                    fake.saw(format!("deleted {id}"))
                },
            )
        };
        let instance = |id: &str, kind: &str| {
            json!({ "id": id, "owned_by": "llama-toolchest",
                    "meta": { "kind": kind, "state": "stopped" } })
        };
        let listed = json!({ "data": [instance("trellis", "3d"), instance("skin", "rig")] });
        let app = Router::new()
            .route("/v1/models", get(move || async move { Json(listed) }))
            .route("/v1/3d/jobs", start("m1"))
            .route("/v1/3d/jobs/{id}", job())
            .route(
                "/v1/3d/jobs/{id}/model",
                get(|| async { b"glTF-made".to_vec() }),
            )
            .route("/v1/3d/rig/jobs", start("r1"))
            .route("/v1/3d/rig/jobs/{id}", job())
            .route(
                "/v1/3d/rig/jobs/{id}/model",
                get(|| async { b"glTF-rigged".to_vec() }),
            )
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (fake, format!("http://{addr}"))
    }

    /// The host with each of `settings` listing one model on `base`.
    fn host(base: &str, settings: &[&str]) -> AppJobModel3d {
        let db = InstanceDb::open_in_memory();
        let entry = json!({ "id": "e1", "name": "On baphomet", "backend": "llama-toolchest",
                            "url": base, "model": "" });
        let saved: Map<String, Value> = settings
            .iter()
            .map(|key| (key.to_string(), json!([entry])))
            .collect();
        put_section_value(&db, SettingsSection::Media, &Value::Object(saved)).unwrap();
        AppJobModel3d {
            db,
            every: Duration::from_millis(5),
        }
    }

    const BOTH: [&str; 2] = ["model3dModels", "rigModels"];

    /// The value a multipart form gives `name`.
    fn field<'a>(form: &'a str, name: &str) -> &'a str {
        let at = form.find(&format!("name=\"{name}\"")).expect(name);
        let value = form[at..].split_once("\r\n\r\n").unwrap().1;
        value.split("\r\n").next().unwrap()
    }

    #[tokio::test]
    async fn a_picture_becomes_a_model_and_the_model_gets_bones() {
        let (fake, base) = serve(false).await;
        let host = host(&base, &BOTH);
        let phases = Mutex::new(Vec::new());
        let on = |phase: &str| phases.lock().unwrap().push(phase.to_string());
        let cancel = CancellationToken::new();

        let mut request = Model3dRequest::new(b"\xff\xd8-picture".to_vec());
        request.seed = Some(7);
        let made = host.generate(request, &cancel, &on).await.unwrap();
        assert_eq!(
            made,
            Made3d {
                glb: b"glTF-made".to_vec(),
                seed: Some(7),
                triangles: Some(14694),
                bones: None,
                humanoid: false,
                model: "trellis".into(),
                served_by: format!("llama-toolchest at {}", base.trim_start_matches("http://")),
            }
        );
        assert_eq!(phases.lock().unwrap()[0], "Queued (1 ahead)");

        let request = RigRequest {
            glb: made.glb,
            bone_names: BoneNames::Godot,
            seed: None,
        };
        let rigged = host.rig(request, &cancel, &|_| {}).await.unwrap();
        assert_eq!(rigged.glb, b"glTF-rigged");
        assert_eq!((rigged.bones, rigged.humanoid), (Some(52), true));
        assert_eq!(rigged.seed, Some(9));

        let seen = fake.seen.lock().unwrap().clone();
        let forms: Vec<&String> = seen.iter().filter(|s| !s.starts_with("deleted")).collect();
        assert!(forms[0].contains("filename=\"image.jpg\""));
        for (name, value) in [
            ("model", "trellis"),
            ("faces", "15000"),
            ("texture_size", "1024"),
            ("seed", "7"),
        ] {
            assert_eq!(field(forms[0], name), value, "{name}");
        }
        assert_eq!(field(forms[1], "file"), "glTF-made");
        assert_eq!(field(forms[1], "bone_names"), "godot");
        assert!(!forms[1].contains("name=\"seed\""));
    }

    #[tokio::test]
    async fn a_stopped_run_stops_the_servers_job() {
        let (fake, base) = serve(true).await;
        let host = host(&base, &BOTH);
        let cancel = CancellationToken::new();
        // Stop once the server is at work.
        let on = |phase: &str| {
            if phase == "Building the shape" {
                cancel.cancel();
            }
        };
        let request = Model3dRequest::new(b"png".to_vec());
        let made = host.generate(request, &cancel, &on).await;
        assert_eq!(made.unwrap_err(), "Cancelled.");
        for _ in 0..200 {
            if fake.deleted("m1") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the server's job was left running");
    }

    #[tokio::test]
    async fn ready_says_which_kind_is_missing_and_where_it_is_set() {
        let (fake, base) = serve(false).await;
        let on = host(&base, &["model3dModels"]);
        assert_eq!(on.ready(Model3dKind::Generate).await, Ok(()));
        assert_eq!(
            on.ready(Model3dKind::Rig).await.unwrap_err(),
            "No rigging model is set up — Settings → 3D generation."
        );
        // Asking starts nothing.
        assert!(fake.seen.lock().unwrap().is_empty());

        // A server that lists no 3D models.
        let app = Router::new().route("/v1/models", get(|| async { Json(json!({ "data": [] })) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let empty = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let why = host(&empty, &BOTH)
            .ready(Model3dKind::Generate)
            .await
            .unwrap_err();
        assert!(why.contains("has no 3D models"), "{why}");
    }
}
