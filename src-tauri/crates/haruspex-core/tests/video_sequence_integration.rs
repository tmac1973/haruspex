//! The video sequence job's run in the core, end to end against a scripted
//! model and fake video and media hosts: the stages that make the video run
//! over the hosts as the app gives them.

mod common;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};

use common::{harness_with, make_job, wait_for_run, Harness, Reply};
use haruspex_core::db::types::{BackgroundTask, TaskFollower, TaskKind, TaskState};
use haruspex_core::db::JobRunWithSteps;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{
    ImageCapabilities, ImageError, ImageErrorKind, ImageRequest, ImageResult, JobImageHost,
};
use haruspex_core::job_media::JobMediaHost;
use haruspex_core::job_video::{
    JobVideoHost, VideoCaps, VideoError, VideoErrorKind, VideoJobHandle, VideoLimits, VideoModel,
    VideoRequest, VideoResult, VideoUpdate,
};
use haruspex_core::jobs::pipelines::video_sequence::{NOBODY_TO_ASK, NO_HOSTS, VIDEO_TOOLS_OFF};
use haruspex_core::settings::{get_section_value, put_section_value, section_for_app_key};
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, InteractionDelegate, UserQuestionRequest,
};

const CLIP_HASH: &str = "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";

/// A video model that makes a prompt-only clip of what was asked.
#[derive(Default)]
struct Video {
    asked: Mutex<Vec<VideoRequest>>,
}

fn caps() -> VideoCaps {
    VideoCaps {
        text: true,
        start_image: true,
        frame_step: 4,
        limits: VideoLimits {
            default_fps: 24,
            default_frames: 97,
            default_size: "832x480".into(),
            max_frames: Some(97),
            ..VideoLimits::default()
        },
        ..VideoCaps::default()
    }
}

#[async_trait]
impl JobVideoHost for Video {
    fn models(&self) -> Vec<VideoModel> {
        vec![VideoModel {
            id: "wan".into(),
            name: "Wan".into(),
            backend: "comfyui".into(),
            url: "http://comfy".into(),
            caps: Some(caps()),
        }]
    }

    async fn capabilities(&self, _model_id: &str) -> Result<VideoCaps, VideoError> {
        Ok(caps())
    }

    async fn generate(
        &self,
        _model_id: Option<&str>,
        request: &VideoRequest,
        _on: &(dyn Fn(VideoUpdate) + Send + Sync),
        _cancel: &CancellationToken,
    ) -> Result<(VideoResult, Option<VideoJobHandle>), VideoError> {
        self.asked.lock().unwrap().push(request.clone());
        Ok((
            VideoResult {
                hash: CLIP_HASH.into(),
                mime: "video/webm".into(),
                width: request.width,
                height: request.height,
                frames: request.frames,
                fps: f64::from(request.fps),
                seed: request.seed,
                model: "wan".into(),
                ..VideoResult::default()
            },
            None,
        ))
    }

    async fn resume(
        &self,
        _handle: &VideoJobHandle,
        _request: &VideoRequest,
        _on: &(dyn Fn(VideoUpdate) + Send + Sync),
        _cancel: &CancellationToken,
    ) -> Result<VideoResult, VideoError> {
        Err(VideoError::new(
            VideoErrorKind::Rejected,
            "nothing to resume",
        ))
    }

    async fn release(&self, _handle: &VideoJobHandle) {}
}

/// The app's image cache: every picture it is handed is kept. It draws
/// nothing: these runs have no keyframes.
struct Cache;

#[async_trait]
impl JobImageHost for Cache {
    fn drawing_model(&self) -> Option<haruspex_core::job_images::DrawingModel> {
        None
    }

    async fn capabilities(&self) -> ImageCapabilities {
        ImageCapabilities::default()
    }

    async fn generate(
        &self,
        _request: &ImageRequest,
        _cancel: &CancellationToken,
    ) -> Result<ImageResult, ImageError> {
        Err(ImageError::new(
            ImageErrorKind::Unconfigured,
            "no drawing here",
        ))
    }

    async fn store_image(&self, _png: &[u8], _width: u32, _height: u32) -> Option<String> {
        Some("cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34cd34".into())
    }
}

/// The app's media commands over a working folder: files are written where
/// the commands say, the cut and the render succeed.
struct Media {
    dir: PathBuf,
    tools_found: bool,
    calls: Mutex<Vec<(String, Value)>>,
}

impl Media {
    fn new(dir: &Path) -> Arc<Self> {
        Arc::new(Self {
            dir: dir.to_path_buf(),
            tools_found: true,
            calls: Mutex::default(),
        })
    }

    fn touch(&self, rel: &Value) {
        let path = self.dir.join(rel.as_str().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, [1]).unwrap();
    }

    fn called(&self, name: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, a)| a.clone())
            .collect()
    }
}

fn rendered() -> BackgroundTask {
    BackgroundTask {
        id: "r1".into(),
        kind: TaskKind::VideoRender,
        owner: "job".into(),
        label: "Rendering ep1".into(),
        state: TaskState::Done,
        follower: TaskFollower::Rust,
        percent: Some(100.0),
        eta_secs: None,
        phase: None,
        queue_position: None,
        spec: Value::Null,
        handle: None,
        result: Some(json!({
            "path": "ep1/renders/ep1.mp4", "absPath": "/w/ep1/renders/ep1.mp4", "check": null
        })),
        error: None,
        log_tail: None,
        started_ms: 0,
        ended_ms: Some(1),
        notice_delivered: false,
    }
}

#[async_trait]
impl JobMediaHost for Media {
    async fn command(
        &self,
        name: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        if cancel.is_cancelled() {
            return Err("Cancelled.".into());
        }
        self.calls.lock().unwrap().push((name.into(), args.clone()));
        Ok(match name {
            "video_binaries_status" if self.tools_found => {
                json!({ "ffmpeg": {}, "ffprobe": {}, "melt": {}, "hints": [] })
            }
            "video_binaries_status" => {
                json!({ "ffmpeg": null, "ffprobe": null, "melt": null, "hints": [] })
            }
            "video_episode_ensure" => {
                let dir = self.dir.join(args["episode"].as_str().unwrap());
                let made = !dir.exists();
                std::fs::create_dir_all(dir).unwrap();
                json!(made)
            }
            "fs_list_dir" => json!({ "entries": [] }),
            "video_probe_folder" => json!({ "clips": [], "unreadable": [], "introCandidates": [] }),
            "audio_save_in_folder" => {
                self.touch(&args["relPath"]);
                Value::Null
            }
            "video_still_extract" => {
                self.touch(&args["request"]["out"]);
                json!({ "path": args["request"]["out"], "width": 832, "height": 480, "previewDataUrl": "" })
            }
            "video_project_cut" => json!({
                "summary": { "project": "ep1/ep1.mlt" }, "notes": [], "created": true
            }),
            "video_render_start" => serde_json::to_value(rendered()).unwrap(),
            "task_list" => json!([rendered()]),
            "task_take_notices" => json!([]),
            _ => Value::Null,
        })
    }
}

/// A user who gives `answers` in order.
#[derive(Default)]
struct User {
    answers: Mutex<VecDeque<String>>,
    asked: Mutex<Vec<UserQuestionRequest>>,
}

impl User {
    fn answering(answers: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.iter().map(|a| a.to_string()).collect()),
            asked: Mutex::default(),
        })
    }
}

#[async_trait]
impl InteractionDelegate for User {
    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        self.asked.lock().unwrap().push(req);
        let next = self.answers.lock().unwrap().pop_front();
        next.ok_or_else(|| "no answer left".to_string())
    }

    async fn request_approval(
        &self,
        _: ApprovalRequest,
        _: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Approved)
    }
}

/// A spec of one generated section, `seconds` long, with no sound.
fn spec(seconds: f64) -> Value {
    json!({
        "title": "Fox", "style": "watercolour, soft light",
        "sections": [
            { "kind": "generated", "id": "snow", "prompt": "a red fox trots through snow", "seconds": seconds }
        ],
        "joins": [],
        "sound": { "clip_sound": false, "music": [], "narration": [] },
        "reanchor_every": 0
    })
}

fn submit(spec: Value) -> Reply {
    Reply::ToolCall("submit_sequence_spec", spec.to_string())
}

fn set(h: &Harness, key: &str, value: Value) {
    let section = section_for_app_key(key);
    let mut all = get_section_value(&h.db, section)
        .unwrap()
        .unwrap_or_else(|| json!({}));
    all[key] = value;
    put_section_value(&h.db, section, &all).unwrap();
}

/// A harness with the video tools on and, unless `bare`, the hosts.
async fn harness(script: Vec<Reply>, bare: bool) -> (Harness, Arc<Video>, Arc<Media>, PathBuf) {
    let h = harness_with(script, Reply::Text("unexpected request".into()), 0, |_| {}).await;
    set(&h, "videoEditingEnabled", json!(true));
    let ws = h.workspace("ws");
    let video = Arc::new(Video::default());
    let media = Media::new(&ws);
    if !bare {
        h.core.set_job_video(haruspex_core::same_for_all::<
            dyn haruspex_core::job_video::JobVideoHost,
        >(video.clone()));
        h.core.set_job_media(haruspex_core::same_for_all::<
            dyn haruspex_core::job_media::JobMediaHost,
        >(media.clone()));
        h.core.set_job_images(haruspex_core::same_for_all::<
            dyn haruspex_core::job_images::JobImageHost,
        >(Arc::new(Cache)));
    }
    (h, video, media, ws)
}

fn config(extra: Value) -> Value {
    let mut c = json!({
        "episode_dir": "ep1", "brief": "A fox in the snow, four seconds.",
        "run_mode": "unattended", "section_start": "prompt", "vision_checks": false
    });
    for (k, v) in extra.as_object().unwrap() {
        c[k] = v.clone();
    }
    c
}

async fn run(h: &Harness, ws: &Path, config: Value, user: Option<Arc<User>>) -> JobRunWithSteps {
    let job_id = make_job(&h.user, "video_sequence", Some(ws), Some(config), &[]);
    let run_id = match user {
        Some(user) => h
            .runner
            .run_now_with_delegate(&h.scope(), job_id, "manual", user)
            .unwrap(),
        None => h.runner.run_now(&h.scope(), job_id, "manual").unwrap(),
    };
    wait_for_run(&h.user, run_id).await
}

fn output(run: &JobRunWithSteps, step: usize) -> &str {
    run.steps[step].output.as_deref().unwrap_or_default()
}

#[tokio::test]
async fn an_unattended_run_writes_the_spec_makes_the_clip_and_renders() {
    let (h, video, media, ws) = harness(vec![submit(spec(4.0))], false).await;

    let run = run(&h, &ws, config(json!({})), None).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(run.result_json.is_none(), "the video is the files");
    assert_eq!(run.steps.len(), 10);
    for step in &run.steps {
        assert_eq!(
            step.status, "succeeded",
            "step {}: {:?}",
            step.ordering, step.output
        );
    }
    assert!(
        output(&run, 0).starts_with("Made the episode folder ep1. Skipped: the run is unattended")
    );
    assert!(
        output(&run, 1).starts_with("Wrote ep1/sequence.json."),
        "{}",
        output(&run, 1)
    );

    // The spec on disk, with the runner's version.
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(ws.join("ep1/sequence.json")).unwrap())
            .unwrap();
    assert_eq!(written["version"], 1);
    assert_eq!(written["sections"][0]["id"], "snow");

    // One spec turn, offered the forced tool.
    assert_eq!(h.llm.request_count(), 1);
    assert!(h
        .llm
        .tool_names(0)
        .iter()
        .any(|t| t == "submit_sequence_spec"));
    assert!(h
        .llm
        .system_prompt(0)
        .contains("A fox in the snow, four seconds."));

    // The clip: from the prompt alone, kept in the episode folder.
    let asked = video.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].prompt.contains("a red fox trots through snow"));
    assert!(asked[0].start_image.is_none());
    let saved = media.called("audio_save_in_folder");
    assert_eq!(saved[0]["hash"], CLIP_HASH);
    assert!(ws.join(saved[0]["relPath"].as_str().unwrap()).exists());

    // Cut, rendered and reported.
    let cut = media.called("video_project_cut");
    assert_eq!(cut[0]["spec"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(media.called("video_render_start").len(), 1);
    assert!(ws.join("ep1/REPORT-sequence.md").exists());
    let progress =
        std::fs::read_to_string(ws.join("ep1/.haruspex/sequence-progress.json")).unwrap();
    assert!(progress.contains("ep1/ep1.mlt"), "{progress}");
}

#[tokio::test]
async fn an_attended_run_asks_shows_the_spec_takes_a_change_and_the_first_clip() {
    let script = vec![
        Reply::ToolCall(
            "ask_user_question",
            json!({ "question": "How long should it be?", "options": ["4 s", "6 s"] }).to_string(),
        ),
        Reply::Text("INTERVIEW DONE".into()),
        submit(spec(4.0)),
        submit(spec(6.0)),
    ];
    let (h, video, _, ws) = harness(script, false).await;
    let user = User::answering(&[
        "6 s",
        "Change it\n\nMake it six seconds.",
        "Approve",
        "Continue",
    ]);

    let run = run(
        &h,
        &ws,
        config(json!({ "run_mode": "attended" })),
        Some(user.clone()),
    )
    .await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let asked = user.asked.lock().unwrap().clone();
    let questions: Vec<&str> = asked.iter().map(|q| q.question.as_str()).collect();
    assert_eq!(
        questions,
        [
            "How long should it be?",
            "Approve this spec?",
            "Approve this spec?",
            "The first clip of snow. Go on with the section?"
        ]
    );
    // The interview's answer reached the spec turn.
    assert!(
        output(&run, 0).contains("Q: How long should it be?\nA: 6 s"),
        "{}",
        output(&run, 0)
    );
    assert!(h.llm.system_prompt(2).contains("A: 6 s"));
    // The change went to the model with the spec, and the new spec is written.
    assert!(h.llm.prompt(3).contains("Make it six seconds."));
    let options: Vec<&str> = asked[1].options.iter().map(String::as_str).collect();
    assert_eq!(options, ["Approve", "Change it", "Edit the file", "Stop"]);
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(ws.join("ep1/sequence.json")).unwrap())
            .unwrap();
    assert_eq!(written["sections"][0]["seconds"], 6.0);
    // Six seconds take two clips; the second starts from the first's end.
    let clips = video.asked.lock().unwrap().clone();
    assert_eq!(clips.len(), 2);
    assert!(clips[1].start_image.is_some());
}

#[tokio::test]
async fn stopping_at_the_spec_ends_the_run_as_cancelled() {
    let (h, video, _, ws) = harness(vec![submit(spec(4.0))], false).await;
    let user = User::answering(&["Stop"]);
    // Nothing to ask in the interview: the spec is already written.
    std::fs::create_dir_all(ws.join("ep1")).unwrap();
    let mut on_disk = spec(4.0);
    on_disk["version"] = json!(1);
    std::fs::write(ws.join("ep1/sequence.json"), on_disk.to_string()).unwrap();

    let run = run(
        &h,
        &ws,
        config(json!({ "run_mode": "attended" })),
        Some(user),
    )
    .await;

    assert_eq!(run.status, "cancelled", "{:?}", run.error);
    assert_eq!(h.llm.request_count(), 0, "a written spec needs no turn");
    assert!(output(&run, 0).contains("Skipped: ep1/sequence.json is already written."));
    assert!(video.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_written_spec_with_problems_fails_the_run_saying_them() {
    let (h, _, _, ws) = harness(vec![], false).await;
    std::fs::create_dir_all(ws.join("ep1")).unwrap();
    std::fs::write(
        ws.join("ep1/sequence.json"),
        r#"{ "version": 1, "title": "Fox" }"#,
    )
    .unwrap();

    let run = run(&h, &ws, config(json!({})), None).await;

    assert_eq!(run.status, "failed");
    let error = run.error.unwrap();
    assert!(
        error.starts_with("The spec at ep1/sequence.json has problems:\n"),
        "{error}"
    );
}

#[tokio::test]
async fn a_spec_that_never_passes_fails_after_three_attempts() {
    let bad = json!({ "title": "Fox" });
    let (h, _, _, ws) = harness(
        vec![submit(bad.clone()), submit(bad.clone()), submit(bad)],
        false,
    )
    .await;

    let run = run(&h, &ws, config(json!({})), None).await;

    assert_eq!(run.status, "failed");
    assert!(
        run.error
            .as_deref()
            .unwrap()
            .starts_with("Could not write a usable spec after 3 attempts:"),
        "{:?}",
        run.error
    );
    assert_eq!(h.llm.request_count(), 3);
    // Each retry quotes what was wrong.
    assert!(!h.llm.prompt(1).is_empty() && h.llm.prompt(1) != h.llm.prompt(0));
}

#[tokio::test]
async fn a_run_without_the_hosts_or_the_tools_says_why() {
    let (h, _, _, ws) = harness(vec![], true).await;
    let run1 = run(&h, &ws, config(json!({})), None).await;
    assert_eq!(run1.status, "failed");
    assert_eq!(run1.error.as_deref(), Some(NO_HOSTS));

    let (h, _, _, ws) = harness(vec![], false).await;
    set(&h, "videoEditingEnabled", json!(false));
    let run2 = run(&h, &ws, config(json!({})), None).await;
    assert_eq!(run2.status, "failed");
    assert_eq!(run2.error.as_deref(), Some(VIDEO_TOOLS_OFF));

    // Attended, with nobody to answer: said before anything is made.
    let (h, video, _, ws) = harness(vec![], false).await;
    let run3 = run(&h, &ws, config(json!({ "run_mode": "attended" })), None).await;
    assert_eq!(run3.status, "failed");
    assert_eq!(run3.error.as_deref(), Some(NOBODY_TO_ASK));
    assert!(video.asked.lock().unwrap().is_empty());
}
