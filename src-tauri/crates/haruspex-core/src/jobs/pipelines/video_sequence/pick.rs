//! Which video models a Video sequence run uses: the job's named ones, or on
//! Automatic, picked once before the spec is written, since the picked
//! model's limits shape the plan.
//!
//! - The video model on Automatic is the first in Settings → Video
//!   generation that answers and makes clips from a prompt or a picture
//!   without speech, preferring one that can also end on a picture (the
//!   planner chains clips on end frames only when the model can).
//! - The speaking model on Automatic is the first that makes someone speak,
//!   or none.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/pick.ts`. The models and
//! their servers are the host's ([`JobVideoHost`]).

use std::collections::HashSet;

use super::config::VideoSequenceConfig;
use crate::job_video::{
    meets_need, JobVideoHost, VideoCaps, VideoError, VideoErrorKind, VideoModel, VideoNeed,
};

/// A model the run uses, and what it can do now (`PickedModel`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedModel {
    pub model: VideoModel,
    pub caps: VideoCaps,
}

/// The value of `speaking_model_id` that means no speaking model.
pub const NO_SPEAKER: &str = "none";

/// The job's model is gone from Settings.
pub const MODEL_GONE: &str =
    "The job's video model is no longer in Settings → Video generation; choose another in the job.";

/// It makes clips from a prompt or a picture, without speech (`makesClips`).
fn makes_clips(caps: &VideoCaps) -> bool {
    let from = |text: bool| VideoNeed {
        text,
        start_image: !text,
        ..Default::default()
    };
    meets_need(caps, &from(true)) || meets_need(caps, &from(false))
}

/// The server's address as `new URL(url).host` has it, else as given
/// (`hostOf`).
fn host_of(url: &str) -> String {
    let Ok(u) = url::Url::parse(url) else {
        return url.to_string();
    };
    match (u.host_str(), u.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (Some(h), None) if !h.is_empty() => h.to_string(),
        _ => url.to_string(),
    }
}

/// `id`'s model, ready, or why not (`named`).
async fn named(host: &dyn JobVideoHost, id: &str) -> Result<PickedModel, VideoError> {
    let Some(model) = host.models().into_iter().find(|m| m.id == id) else {
        return Err(VideoError::new(VideoErrorKind::Unconfigured, MODEL_GONE));
    };
    let caps = host.capabilities(&model.id).await?;
    Ok(PickedModel { model, caps })
}

/// The models, in order, that answer and pass `fits`, or each one's reason
/// (`firstFitting`). Models known not to fit are not asked. A stopped run
/// stops here.
async fn first_fitting(
    host: &dyn JobVideoHost,
    fits: fn(&VideoCaps) -> bool,
) -> Result<(Vec<PickedModel>, Vec<String>), VideoError> {
    let mut found = Vec::new();
    let mut reasons = Vec::new();
    for model in host.models() {
        let cant = || format!("{}: can't make clips without speech", model.name);
        if model.caps.as_ref().is_some_and(|c| !fits(c)) {
            reasons.push(cant());
            continue;
        }
        match host.capabilities(&model.id).await {
            Ok(caps) if fits(&caps) => found.push(PickedModel { model, caps }),
            Ok(_) => reasons.push(cant()),
            Err(e) if e.kind == VideoErrorKind::Cancelled => return Err(e),
            Err(e) => {
                let url = model.url.trim();
                let place = if url.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", host_of(url))
                };
                let message = e.message.strip_suffix('.').unwrap_or(&e.message);
                reasons.push(format!("{}{place}: {message}", model.name));
            }
        }
    }
    Ok((found, reasons))
}

/// The run's video model (`pickVideoModel`).
pub async fn pick_video_model(
    cfg: &VideoSequenceConfig,
    host: &dyn JobVideoHost,
) -> Result<PickedModel, VideoError> {
    if !cfg.video_model_id.is_empty() {
        return named(host, &cfg.video_model_id).await;
    }
    let (mut found, reasons) = first_fitting(host, makes_clips).await?;
    if let Some(k) = found.iter().position(|p| p.caps.end_image) {
        return Ok(found.swap_remove(k));
    }
    if !found.is_empty() {
        return Ok(found.swap_remove(0));
    }
    let why = if reasons.is_empty() {
        String::new()
    } else {
        format!(" {}.", reasons.join("; "))
    };
    Err(VideoError::new(
        VideoErrorKind::Unconfigured,
        format!(
            "No video model in Settings → Video generation can make a clip from a prompt or a \
             picture.{why}"
        ),
    ))
}

/// The run's speaking model, or `None` for none (`pickSpeakingModel`).
pub async fn pick_speaking_model(
    cfg: &VideoSequenceConfig,
    host: &dyn JobVideoHost,
) -> Result<Option<PickedModel>, VideoError> {
    if cfg.speaking_model_id == NO_SPEAKER {
        return Ok(None);
    }
    if !cfg.speaking_model_id.is_empty() {
        return named(host, &cfg.speaking_model_id).await.map(Some);
    }
    for model in host.models() {
        if model.caps.as_ref().is_some_and(|c| !c.speech) {
            continue;
        }
        match host.capabilities(&model.id).await {
            Ok(caps) if caps.speech => return Ok(Some(PickedModel { model, caps })),
            Ok(_) => {}
            Err(e) if e.kind == VideoErrorKind::Cancelled => return Err(e),
            Err(_) => {}
        }
    }
    Ok(None)
}

/// What the picked model's caps say, as the validator's capability words
/// (`capabilityWords`).
pub fn capability_words(caps: &VideoCaps) -> Vec<String> {
    [
        (caps.text, "text"),
        (caps.start_image, "start_image"),
        (caps.end_image, "end_image"),
        (caps.speech, "audio"),
    ]
    .into_iter()
    .filter(|(has, _)| *has)
    .map(|(_, w)| w.to_string())
    .collect()
}

/// What the other video models can do that `picked` can't, for Automatic
/// (`othersCan`). Only models whose caps are known count.
pub fn others_can(picked: &PickedModel, models: &[VideoModel]) -> Vec<String> {
    let mine: HashSet<String> = capability_words(&picked.caps).into_iter().collect();
    let mut out: Vec<String> = Vec::new();
    for caps in models
        .iter()
        .filter(|m| m.id != picked.model.id)
        .filter_map(|m| m.caps.as_ref())
        .filter(|c| !c.needs_speech)
    {
        for w in capability_words(caps) {
            if !mine.contains(&w) && !out.contains(&w) {
                out.push(w);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use async_trait::async_trait;

    use super::super::config::config_defaults;
    use super::*;
    use crate::inference::CancellationToken;
    use crate::job_video::{VideoJobHandle, VideoLimits, VideoRequest, VideoResult, VideoUpdate};

    /// Models on servers that answer with their caps, or are away.
    struct Fake {
        models: Vec<VideoModel>,
        servers: HashMap<String, Option<VideoCaps>>,
    }

    #[async_trait]
    impl JobVideoHost for Fake {
        fn models(&self) -> Vec<VideoModel> {
            self.models.clone()
        }
        async fn capabilities(&self, model_id: &str) -> Result<VideoCaps, VideoError> {
            match self.servers.get(model_id) {
                Some(Some(caps)) => Ok(caps.clone()),
                _ => Err(VideoError::new(
                    VideoErrorKind::Unreachable,
                    "not answering",
                )),
            }
        }
        async fn generate(
            &self,
            _model_id: Option<&str>,
            _request: &VideoRequest,
            _on: &(dyn Fn(VideoUpdate) + Send + Sync),
            _cancel: &CancellationToken,
        ) -> Result<(VideoResult, Option<VideoJobHandle>), VideoError> {
            Err(VideoError::new(VideoErrorKind::Rejected, "no"))
        }
        async fn resume(
            &self,
            _handle: &VideoJobHandle,
            _request: &VideoRequest,
            _on: &(dyn Fn(VideoUpdate) + Send + Sync),
            _cancel: &CancellationToken,
        ) -> Result<VideoResult, VideoError> {
            Err(VideoError::new(VideoErrorKind::Rejected, "no"))
        }
        async fn release(&self, _handle: &VideoJobHandle) {}
    }

    /// `videoCaps`: a model that does a prompt or a start image.
    fn caps(over: impl FnOnce(&mut VideoCaps)) -> VideoCaps {
        let mut c = VideoCaps {
            text: true,
            start_image: true,
            limits: VideoLimits {
                default_fps: 24,
                default_frames: 121,
                default_size: "1280x704".into(),
                max_frames: Some(121),
                ..Default::default()
            },
            ..Default::default()
        };
        over(&mut c);
        c
    }

    fn ti2v() -> Option<VideoCaps> {
        Some(caps(|_| {}))
    }

    fn i2v() -> Option<VideoCaps> {
        Some(caps(|c| {
            c.text = false;
            c.end_image = true;
        }))
    }

    fn s2v() -> Option<VideoCaps> {
        Some(caps(|c| {
            c.text = false;
            c.speech = true;
            c.needs_speech = true;
        }))
    }

    /// Models by id, each on a server with those caps (`None`: away). Their
    /// caps in Settings are unknown.
    fn models(list: Vec<(&str, Option<VideoCaps>)>) -> Fake {
        Fake {
            models: list
                .iter()
                .map(|(id, _)| VideoModel {
                    id: id.to_string(),
                    name: id.to_string(),
                    backend: "comfyui".into(),
                    url: String::new(),
                    caps: None,
                })
                .collect(),
            servers: list
                .into_iter()
                .map(|(id, c)| (id.to_string(), c))
                .collect(),
        }
    }

    fn cfg(video: &str, speaking: &str) -> VideoSequenceConfig {
        VideoSequenceConfig {
            video_model_id: video.into(),
            speaking_model_id: speaking.into(),
            ..config_defaults()
        }
    }

    #[tokio::test]
    async fn on_automatic_prefers_one_that_ends_on_a_picture_over_an_earlier_one() {
        let host = models(vec![("ti2v", ti2v()), ("i2v", i2v())]);
        let picked = pick_video_model(&cfg("", ""), &host).await.unwrap();
        assert_eq!(picked.model.id, "i2v");
    }

    #[tokio::test]
    async fn never_picks_a_speech_only_model_and_skips_one_that_is_away() {
        let host = models(vec![("s2v", s2v()), ("down", None), ("ti2v", ti2v())]);
        let picked = pick_video_model(&cfg("", ""), &host).await.unwrap();
        assert_eq!(picked.model.id, "ti2v");
    }

    #[tokio::test]
    async fn says_why_when_none_qualifies() {
        let host = models(vec![("s2v", s2v()), ("down", None)]);
        let e = pick_video_model(&cfg("", ""), &host).await.unwrap_err();
        assert_eq!(
            e.message,
            "No video model in Settings → Video generation can make a clip from a prompt or a \
             picture. s2v: can't make clips without speech; down: not answering."
        );
    }

    #[tokio::test]
    async fn names_the_server_of_one_that_is_away() {
        let mut host = models(vec![("down", None)]);
        host.models[0].url = "http://box:3000/v1".into();
        let e = pick_video_model(&cfg("", ""), &host).await.unwrap_err();
        assert!(e.message.ends_with(" down (box:3000): not answering."));
    }

    #[tokio::test]
    async fn uses_the_one_the_job_names_or_says_it_is_gone() {
        let host = models(vec![("ti2v", ti2v()), ("i2v", i2v())]);
        let picked = pick_video_model(&cfg("ti2v", ""), &host).await.unwrap();
        assert_eq!(picked.model.id, "ti2v");
        let e = pick_video_model(&cfg("gone", ""), &host).await.unwrap_err();
        assert!(e
            .message
            .contains("no longer in Settings → Video generation"));
    }

    #[tokio::test]
    async fn says_what_the_others_can_do_that_the_pick_cant() {
        let mut host = models(vec![("i2v", i2v()), ("ti2v", ti2v()), ("s2v", s2v())]);
        for m in &mut host.models {
            m.caps = host.servers[&m.id].clone();
        }
        let picked = pick_video_model(&cfg("", ""), &host).await.unwrap();
        assert_eq!(others_can(&picked, &host.models), ["text"]);
    }

    #[tokio::test]
    async fn the_speaking_model_is_the_first_that_speaks_none_when_asked_or_none_at_all() {
        let host = models(vec![("ti2v", ti2v()), ("s2v", s2v())]);
        let picked = pick_speaking_model(&cfg("", ""), &host).await.unwrap();
        assert_eq!(picked.map(|p| p.model.id).as_deref(), Some("s2v"));
        let none = pick_speaking_model(&cfg("", NO_SPEAKER), &host)
            .await
            .unwrap();
        assert_eq!(none, None);
        let host = models(vec![("ti2v", ti2v())]);
        assert_eq!(
            pick_speaking_model(&cfg("", ""), &host).await.unwrap(),
            None
        );
    }

    #[test]
    fn capability_words_are_the_validators() {
        assert_eq!(capability_words(&s2v().unwrap()), ["start_image", "audio"]);
        assert_eq!(
            capability_words(&i2v().unwrap()),
            ["start_image", "end_image"]
        );
    }
}
