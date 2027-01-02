//! The seam between the asset job's stages and the model.
//!
//! The TypeScript stages take their model calls as injected `deps`, so a test
//! runs a stage with no model. This is the one place the Rust stages get
//! theirs. Every stage that asks the model something takes a
//! `&dyn AssetTurns`:
//!
//! - [`AssetTurns::vision_supported`] is `ctx.visionSupported()`: whether the
//!   job's model can see a picture put before its prompt.
//! - [`AssetTurns::forced_turn`] is one `runJobTurn` with a forced final
//!   tool, one model call, and pictures sent ahead of the prompt. It returns
//!   the arguments of each call to that tool, in order. The stage parses them
//!   (`tools::parse_judgement`, `tools::parse_submitted`).
//!
//! [`ContextTurns`] runs those turns on the job's model through a
//! [`PipelineContext`]. Tests use [`fake::FakeTurns`].
//!
//! The image backends are already a trait
//! ([`crate::job_images::JobImageHost`], from `ctx.job_images()`). The
//! image pipeline (`crate::image_ops::ops`) is pure, so most stages call it
//! directly and tests run it for real. The generation loop is the exception:
//! its tests script what each normalization measured and how each sheet cut,
//! as the TypeScript tests mock those commands. So it takes the two calls it
//! makes per attempt through [`AssetImaging`]. [`OpsImaging`] is the real one.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::Value;

use crate::agent::{
    AgentTurnResult, ChatMessage, ImageUrlPart, MessageContent, MessageContentPart,
};
use crate::db::StepStats;
use crate::image_ops::ops::{image_normalize, image_split_sheet, NormalizeResult, SplitResult};
use crate::image_ops::profile::{AssetKind, Background, NormalizeProfile};
use crate::inference::BackendDescriptor;
use crate::jobs::chain_model::ModelColumns;
use crate::jobs::pipelines::{add_step_stats, step_stats_from_turn, PipelineContext, CANCELLED};
use crate::jobs::runner::resolve_columns_descriptor;
use crate::prompts::chat::{build_chat_system_prompt, ChatPromptContext};
use crate::sync_util::LockExt;
use crate::tools::ToolDefinition;

/// One model turn that must end in a call to `tool`.
pub struct ForcedTurn<'a> {
    /// What the turn is for, as the TypeScript's `turnKind` names it
    /// (`asset.judge`, `asset.recipes`). It tags the turn in the run's logs.
    pub kind: &'a str,
    pub prompt: String,
    /// PNG bytes, sent in one user message ahead of the prompt. Send none to
    /// a model that cannot see.
    pub images: Vec<&'a [u8]>,
    /// The only tool offered, and the one the turn is forced to call.
    pub tool: ToolDefinition,
}

/// Why a turn gave nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnError {
    /// The run was stopped. A stage passes this on and never treats it as a
    /// model that is down.
    Cancelled,
    /// The model could not be reached, or the turn failed. The message is
    /// for the report.
    Failed(String),
}

impl std::fmt::Display for TurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str(CANCELLED),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl From<TurnError> for String {
    fn from(e: TurnError) -> Self {
        e.to_string()
    }
}

/// The model, as the asset job's stages ask it things.
#[async_trait]
pub trait AssetTurns: Send + Sync {
    /// Whether the job's model can see a picture put before its prompt.
    fn vision_supported(&self) -> bool;

    /// Run one forced-tool turn. The arguments of each call to
    /// `turn.tool`, in order; empty when the model called nothing.
    async fn forced_turn(&self, turn: ForcedTurn<'_>) -> Result<Vec<Value>, TurnError>;
}

/// `data:image/png;base64,…` for PNG bytes (`pngDataUrl`).
pub fn png_data_url(bytes: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

/// The arguments of each call to `tool_name` in a turn, in order. A call
/// whose arguments are not JSON is left out.
pub fn tool_call_args(res: &AgentTurnResult, tool_name: &str) -> Vec<Value> {
    res.messages
        .iter()
        .filter_map(|m| m.tool_calls.as_ref())
        .flatten()
        .filter(|tc| tc.function.name == tool_name)
        .filter_map(|tc| serde_json::from_str::<Value>(&tc.function.arguments).ok())
        .collect()
}

/// [`AssetTurns`] on the job's model, or a stage's own, through a run's
/// [`PipelineContext`].
///
/// Each turn has the chat system prompt, as a TypeScript job turn without its
/// own system prompt has. What the turns spend adds up here, for the stage
/// to put on its step with [`ContextTurns::take_stats`].
pub struct ContextTurns<'a> {
    ctx: &'a PipelineContext,
    descriptor: BackendDescriptor,
    system: String,
    count: AtomicU32,
    stats: Mutex<Option<StepStats>>,
}

impl<'a> ContextTurns<'a> {
    pub fn new(ctx: &'a PipelineContext) -> Self {
        Self::on_model(ctx, None)
    }

    /// The same on a stage's own model; `None` is the job's.
    pub fn on_model(ctx: &'a PipelineContext, model: Option<&ModelColumns>) -> Self {
        let descriptor = match model {
            Some(cols) => resolve_columns_descriptor(cols, &ctx.core),
            None => ctx.descriptor.clone(),
        };
        let system = build_chat_system_prompt(&ChatPromptContext {
            tier: descriptor.capability_tier,
            workdir: ctx.workdir.as_ref().map(|p| p.display().to_string()),
            deferred_families: ctx.core.tools.deferred_families().into_iter().collect(),
            defer: None,
            lean_section: None,
            skills_section: None,
            custom_instructions: None,
        });
        Self {
            ctx,
            descriptor,
            system,
            count: AtomicU32::new(0),
            stats: Mutex::new(None),
        }
    }

    /// What the turns spent since the last call, or `None` when none ran.
    pub fn take_stats(&self) -> Option<StepStats> {
        self.stats.lock_or_recover().take()
    }

    fn add_stats(&self, turn: StepStats) {
        let mut sum = self.stats.lock_or_recover();
        *sum = Some(match sum.as_ref() {
            Some(s) => add_step_stats(s, &turn),
            None => turn,
        });
    }
}

#[async_trait]
impl AssetTurns for ContextTurns<'_> {
    fn vision_supported(&self) -> bool {
        self.descriptor.vision
    }

    async fn forced_turn(&self, turn: ForcedTurn<'_>) -> Result<Vec<Value>, TurnError> {
        if self.ctx.cancel.is_cancelled() {
            return Err(TurnError::Cancelled);
        }
        let tag = format!(
            "{}-{}",
            turn.kind,
            self.count.fetch_add(1, Ordering::SeqCst)
        );
        let name = turn.tool.function.name.clone();
        let mut cfg = self.ctx.turn_config_on(&tag, self.descriptor.clone());
        cfg.max_iterations = Some(1);
        cfg.force_final_tool = Some(name.clone());
        cfg.override_tools = Some(vec![turn.tool]);

        let mut messages = vec![ChatMessage::system(self.system.clone())];
        if !turn.images.is_empty() {
            let parts = turn
                .images
                .iter()
                .map(|bytes| MessageContentPart::ImageUrl {
                    image_url: ImageUrlPart {
                        url: png_data_url(bytes),
                    },
                })
                .collect();
            messages.push(ChatMessage::user(MessageContent::Parts(parts)));
        }
        messages.push(ChatMessage::user(turn.prompt));

        let started = Instant::now();
        let res = self
            .ctx
            .core
            .run_agent_turn(
                cfg,
                messages,
                self.ctx.interaction.clone(),
                None,
                self.ctx.cancel.clone(),
            )
            .await;
        // A turn the user stopped is a cancelled run, whatever the turn said.
        if self.ctx.cancel.is_cancelled() {
            return Err(TurnError::Cancelled);
        }
        let res = res.map_err(|e| TurnError::Failed(e.to_string()))?;
        self.add_stats(step_stats_from_turn(
            &res,
            started.elapsed().as_millis() as i64,
        ));
        Ok(tool_call_args(&res, &name))
    }
}

/// The image pipeline as the generation loop calls it.
#[async_trait]
pub trait AssetImaging: Send + Sync {
    /// `image_ops::ops::image_normalize`.
    async fn normalize(
        &self,
        bytes: Vec<u8>,
        profile: NormalizeProfile,
        kind: AssetKind,
    ) -> Result<NormalizeResult, String>;

    /// `image_ops::ops::image_split_sheet`.
    async fn split_sheet(
        &self,
        bytes: Vec<u8>,
        alpha_threshold: Option<u8>,
        background: Option<Background>,
        palette_size: Option<u32>,
    ) -> Result<SplitResult, String>;
}

/// [`AssetImaging`] on `image_ops::ops`, off the async threads.
pub struct OpsImaging;

#[async_trait]
impl AssetImaging for OpsImaging {
    async fn normalize(
        &self,
        bytes: Vec<u8>,
        profile: NormalizeProfile,
        kind: AssetKind,
    ) -> Result<NormalizeResult, String> {
        tokio::task::spawn_blocking(move || image_normalize(bytes, profile, kind))
            .await
            .map_err(|e| e.to_string())?
    }

    async fn split_sheet(
        &self,
        bytes: Vec<u8>,
        alpha_threshold: Option<u8>,
        background: Option<Background>,
        palette_size: Option<u32>,
    ) -> Result<SplitResult, String> {
        tokio::task::spawn_blocking(move || {
            image_split_sheet(bytes, alpha_threshold, background, palette_size)
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

/// A scripted model, for the stages' tests.
#[cfg(test)]
pub(crate) mod fake {
    use std::collections::VecDeque;

    use super::*;

    /// One turn as the fake saw it.
    #[derive(Clone, Debug)]
    pub struct SeenTurn {
        pub kind: String,
        pub prompt: String,
        pub images: Vec<Vec<u8>>,
        pub tool: String,
    }

    /// Answers each turn with the next scripted reply. Past the script, a
    /// turn calls nothing.
    pub struct FakeTurns {
        pub vision: bool,
        replies: Mutex<VecDeque<Result<Vec<Value>, TurnError>>>,
        seen: Mutex<Vec<SeenTurn>>,
    }

    impl FakeTurns {
        pub fn new(vision: bool) -> Self {
            Self {
                vision,
                replies: Mutex::new(VecDeque::new()),
                seen: Mutex::new(Vec::new()),
            }
        }

        /// The next turn calls the tool once, with `args`.
        pub fn call(self, args: Value) -> Self {
            self.reply(Ok(vec![args]))
        }

        /// The next turn's whole reply.
        pub fn reply(self, reply: Result<Vec<Value>, TurnError>) -> Self {
            self.replies.lock_or_recover().push_back(reply);
            self
        }

        /// Every turn so far, in order.
        pub fn seen(&self) -> Vec<SeenTurn> {
            self.seen.lock_or_recover().clone()
        }
    }

    #[async_trait]
    impl AssetTurns for FakeTurns {
        fn vision_supported(&self) -> bool {
            self.vision
        }

        async fn forced_turn(&self, turn: ForcedTurn<'_>) -> Result<Vec<Value>, TurnError> {
            self.seen.lock_or_recover().push(SeenTurn {
                kind: turn.kind.to_string(),
                prompt: turn.prompt,
                images: turn.images.iter().map(|b| b.to_vec()).collect(),
                tool: turn.tool.function.name,
            });
            self.replies
                .lock_or_recover()
                .pop_front()
                .unwrap_or(Ok(Vec::new()))
        }
    }
}

/// Scripted image backends and image pipeline, for the generation loop's
/// tests.
#[cfg(test)]
pub(crate) mod fake_images {
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    use image::{ImageEncoder, Rgba, RgbaImage};

    use super::*;
    use crate::image_ops::ops::SheetPiece;
    use crate::image_ops::stats::ImageStats;
    use crate::inference::CancellationToken;
    use crate::job_images::{
        ImageCapabilities, ImageError, ImageRequest, ImageResult, JobImageHost,
    };

    /// PNG bytes of a `w`×`h` picture, one pixel at a time.
    pub fn png(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let img = RgbaImage::from_fn(w, h, |x, y| Rgba(f(x, y)));
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
            .expect("encode a test PNG");
        out
    }

    /// A drawing as a backend returns it: a small real PNG and `seed`.
    pub fn drawn(seed: u64) -> ImageResult {
        ImageResult {
            bytes: png(4, 4, |_, _| [9, 9, 9, 255]),
            width: 512,
            height: 512,
            seed,
            model: "m".into(),
            backend: "comfyui".into(),
            ..ImageResult::default()
        }
    }

    pub type Reply =
        Box<dyn Fn(usize, &ImageRequest) -> Result<ImageResult, ImageError> + Send + Sync>;

    /// A [`JobImageHost`] that answers each drawing with `reply(n, request)`,
    /// `n` counting from 1. By default every drawing is `drawn(42)`.
    pub struct FakeImages {
        pub caps: ImageCapabilities,
        reply: Reply,
        /// How long each drawing takes, so drawings overlap.
        pub delay: Duration,
        requests: Mutex<Vec<ImageRequest>>,
        in_flight: AtomicUsize,
        peak: AtomicUsize,
    }

    impl FakeImages {
        pub fn new(caps: ImageCapabilities) -> Self {
            Self {
                caps,
                reply: Box::new(|_, _| Ok(drawn(42))),
                delay: Duration::ZERO,
                requests: Mutex::new(Vec::new()),
                in_flight: AtomicUsize::new(0),
                peak: AtomicUsize::new(0),
            }
        }

        pub fn replying(
            mut self,
            reply: impl Fn(usize, &ImageRequest) -> Result<ImageResult, ImageError>
                + Send
                + Sync
                + 'static,
        ) -> Self {
            self.reply = Box::new(reply);
            self
        }

        /// Every request so far, in the order they were made.
        pub fn requests(&self) -> Vec<ImageRequest> {
            self.requests.lock_or_recover().clone()
        }

        /// The most drawings that were in flight at once.
        pub fn peak(&self) -> usize {
            self.peak.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl JobImageHost for FakeImages {
        fn drawing_model(&self) -> Option<crate::job_images::DrawingModel> {
            None
        }

        async fn capabilities(&self) -> ImageCapabilities {
            self.caps.clone()
        }

        async fn generate(
            &self,
            request: &ImageRequest,
            _cancel: &CancellationToken,
        ) -> Result<ImageResult, ImageError> {
            let n = {
                let mut seen = self.requests.lock_or_recover();
                seen.push(request.clone());
                seen.len()
            };
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            if self.delay.is_zero() {
                tokio::task::yield_now().await;
            } else {
                tokio::time::sleep(self.delay).await;
            }
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            (self.reply)(n, request)
        }
    }

    /// Measurements that pass every check of the default profile.
    pub const PASS: ImageStats = stats(0.5, 3.0, 0.01);

    pub const fn stats(alpha: f32, entropy: f32, palette_distance: f32) -> ImageStats {
        ImageStats {
            alpha,
            entropy,
            palette_distance,
            keyed: None,
            seam: None,
        }
    }

    /// A piece cut from a sheet: `w`×`h` centred on (`cx`, `cy`).
    pub fn piece(cx: f32, cy: f32, w: u32, h: u32, lobes: u32, bytes: Vec<u8>) -> SheetPiece {
        SheetPiece {
            bytes,
            x: (cx - w as f32 / 2.0) as u32,
            y: (cy - h as f32 / 2.0) as u32,
            width: w,
            height: h,
            cx,
            cy,
            area: w * h,
            lobes,
        }
    }

    pub type NormalizeFn =
        Box<dyn Fn(usize, &[u8]) -> Result<NormalizeResult, String> + Send + Sync>;
    pub type SplitFn = Box<dyn Fn(usize) -> Result<SplitResult, String> + Send + Sync>;

    /// What one `split_sheet` call was given.
    #[derive(Clone, Debug)]
    pub struct SplitCall {
        pub alpha_threshold: Option<u8>,
        pub background: Option<Background>,
        pub palette_size: Option<u32>,
    }

    /// An [`AssetImaging`] that answers from scripts, `n` counting from 1.
    /// By default a normalization passes and returns `[n]`, and a sheet cuts
    /// into nothing.
    pub struct FakeImaging {
        normalize: NormalizeFn,
        split: SplitFn,
        normalized: Mutex<Vec<(NormalizeProfile, AssetKind)>>,
        splits: Mutex<Vec<SplitCall>>,
    }

    impl Default for FakeImaging {
        fn default() -> Self {
            Self {
                normalize: Box::new(|n, _| {
                    Ok(NormalizeResult {
                        bytes: vec![n as u8],
                        stats: PASS,
                    })
                }),
                split: Box::new(|_| {
                    Ok(SplitResult {
                        pieces: Vec::new(),
                        keyed: false,
                        palette: Vec::new(),
                    })
                }),
                normalized: Mutex::new(Vec::new()),
                splits: Mutex::new(Vec::new()),
            }
        }
    }

    impl FakeImaging {
        pub fn normalizing(
            mut self,
            f: impl Fn(usize, &[u8]) -> Result<NormalizeResult, String> + Send + Sync + 'static,
        ) -> Self {
            self.normalize = Box::new(f);
            self
        }

        /// Each normalization measures the next of `stats`, then the last
        /// again, and returns `[n]`.
        pub fn measuring(self, stats: Vec<ImageStats>) -> Self {
            self.normalizing(move |n, _| {
                Ok(NormalizeResult {
                    bytes: vec![n as u8],
                    stats: stats[(n - 1).min(stats.len() - 1)],
                })
            })
        }

        pub fn splitting(
            mut self,
            f: impl Fn(usize) -> Result<SplitResult, String> + Send + Sync + 'static,
        ) -> Self {
            self.split = Box::new(f);
            self
        }

        /// The profile and kind of each normalization so far.
        pub fn normalized(&self) -> Vec<(NormalizeProfile, AssetKind)> {
            self.normalized.lock_or_recover().clone()
        }

        pub fn splits(&self) -> Vec<SplitCall> {
            self.splits.lock_or_recover().clone()
        }
    }

    #[async_trait]
    impl AssetImaging for FakeImaging {
        async fn normalize(
            &self,
            bytes: Vec<u8>,
            profile: NormalizeProfile,
            kind: AssetKind,
        ) -> Result<NormalizeResult, String> {
            let n = {
                let mut seen = self.normalized.lock_or_recover();
                seen.push((profile, kind));
                seen.len()
            };
            (self.normalize)(n, &bytes)
        }

        async fn split_sheet(
            &self,
            _bytes: Vec<u8>,
            alpha_threshold: Option<u8>,
            background: Option<Background>,
            palette_size: Option<u32>,
        ) -> Result<SplitResult, String> {
            let n = {
                let mut seen = self.splits.lock_or_recover();
                seen.push(SplitCall {
                    alpha_threshold,
                    background,
                    palette_size,
                });
                seen.len()
            };
            (self.split)(n)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_url_is_base64_png() {
        assert_eq!(png_data_url(&[1, 2, 3]), "data:image/png;base64,AQID");
    }

    #[test]
    fn a_cancelled_turn_reads_as_the_runs_cancel_error() {
        assert_eq!(String::from(TurnError::Cancelled), CANCELLED);
        assert_eq!(TurnError::Failed("down".into()).to_string(), "down");
    }
}
