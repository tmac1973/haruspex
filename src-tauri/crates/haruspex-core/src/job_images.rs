//! Pictures for jobs: the image models of Settings → Image generation, as a
//! job that draws (the asset job) reaches them.
//!
//! The image backends live in the host (the app's `host_tools/media`), so
//! the core asks through [`JobImageHost`]. It is the Rust side of the
//! window's `routedImageBackend` (`src/lib/image/route.ts`): each call goes
//! to the first image model that can do it, and [`JobImageHost::capabilities`]
//! is what a transparent drawing would get, since that is what the asset job
//! asks before it draws. A core with no host draws nothing.
//!
//! The vocabulary is `src/lib/image/types.ts`'s, cut to what jobs use.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::inference::CancellationToken;

/// Sampler settings, named because the anchor recipe stores them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SamplerSettings {
    pub name: String,
    pub steps: u32,
    pub cfg: f64,
}

/// One LoRA and how strongly to apply it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoraRef {
    pub name: String,
    pub strength: f64,
}

/// A picture an edit starts from (`ImageInput`, as bytes).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditPicture {
    /// The file name a form or a graph gives it (`keyframe.png`).
    pub name: String,
    /// PNG (or JPEG, WebP) bytes.
    pub bytes: Vec<u8>,
}

/// One picture to draw, or to make by editing others (`ImageRequest`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageRequest {
    pub prompt: String,
    /// Empty for none.
    pub negative_prompt: String,
    pub width: u32,
    pub height: u32,
    /// `None` lets the backend choose; the seed it used comes back.
    pub seed: Option<u64>,
    /// The checkpoint to draw with; empty for the model's own default.
    pub model: String,
    /// A background of alpha 0.
    pub transparent: bool,
    pub loras: Vec<LoraRef>,
    pub sampler: Option<SamplerSettings>,
    /// An edge-wrapping result (terrain textures).
    pub seamless: bool,
    /// Edit these pictures instead of drawing from nothing (`edit.images`);
    /// empty for a drawing. Only a model whose capabilities say `edit` takes
    /// one, and no more pictures than its `max_edit_images`.
    pub edit: Vec<EditPicture>,
}

/// What the image model a transparent drawing goes to can do
/// (`ImageBackendCapabilities`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageCapabilities {
    /// `transparent` yields real alpha.
    pub transparency: bool,
    pub seamless_tiling: bool,
    pub loras: bool,
    /// LoRA slots; 0 when `loras` is false.
    pub max_loras: u32,
    /// A request's `edit` is honoured.
    pub edit: bool,
    /// Pictures one edit combines; 0 when `edit` is false.
    pub max_edit_images: u32,
}

/// A drawn picture and what really ran (`ImageResult`, one image).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageResult {
    /// PNG bytes.
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub model: String,
    /// The backend kind that drew it (`comfyui`, `local`, …).
    pub backend: String,
    /// As the backend resolved them, for the anchor recipe to record.
    pub sampler: SamplerSettings,
    pub loras: Vec<LoraRef>,
    /// Set when a seamless request came back without tiling, and why.
    pub seam_failed: Option<String>,
    /// Set when a transparent request came back with no alpha, where the
    /// backend can tell why.
    pub transparency_failed: Option<String>,
    pub cost_usd: Option<f64>,
}

/// Why a drawing failed: a caller branches on it to decide whether another
/// try is worth anything (`ImageBackendErrorKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageErrorKind {
    Unconfigured,
    Unreachable,
    Rejected,
    Timeout,
    Cancelled,
}

impl ImageErrorKind {
    /// `unreachable` and `timeout` may pass; the rest will not.
    pub fn is_transient(self) -> bool {
        matches!(self, Self::Unreachable | Self::Timeout)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageError {
    pub kind: ImageErrorKind,
    pub message: String,
}

impl ImageError {
    pub fn new(kind: ImageErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The image model a transparent drawing would go to, without asking any
/// server (`drawingEntry`): the model a job plans its sizes and report around.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawingModel {
    /// The name Settings → Image generation shows.
    pub name: String,
    /// The backend kind (`comfyui`, `local`, …).
    pub backend: String,
    /// The checkpoint, or empty for the backend's default.
    pub model: String,
}

/// One model of the app's image catalogue (`image_models`): what a job reads
/// about it to size its drawings and name their licence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogueModel {
    pub id: String,
    /// The file the model draws with. Empty when there is none to match by.
    pub filename: String,
    /// The edge the model was trained at.
    pub native_edge: u32,
    /// One short sentence about the licence.
    pub license: String,
    /// The model's name as people know it.
    pub description: String,
}

/// The host's image models, as a job draws on them.
#[async_trait]
pub trait JobImageHost: Send + Sync {
    /// The model a transparent drawing would go to; `None` when no image
    /// model is on, or none can be run without the window.
    fn drawing_model(&self) -> Option<DrawingModel>;

    /// What a transparent drawing would get.
    async fn capabilities(&self) -> ImageCapabilities;

    /// Draw one picture on the first model that can.
    async fn generate(
        &self,
        request: &ImageRequest,
        cancel: &CancellationToken,
    ) -> Result<ImageResult, ImageError>;

    /// Whether some image model can edit a picture with a prompt
    /// (`canEdit`): one known to, or one no probe has answered for yet.
    async fn can_edit(&self) -> bool {
        false
    }

    /// The models Haruspex knows (`image_models`). Empty when the host has
    /// no catalogue, and nothing is then matched against it.
    fn catalogue(&self) -> Vec<CatalogueModel> {
        Vec::new()
    }

    /// The catalogue id of the llama-toolchest instance a drawing would go to
    /// (`toolchestFamily`): `ming` or `qwen21`. `None` when the drawing model
    /// is not on llama-toolchest, or its recipe is neither.
    async fn toolchest_family(&self) -> Option<String> {
        None
    }

    /// Keep a drawn PNG in the image cache (`image_store_bytes`) so the user
    /// can be shown it, and return its hash. `None` when the host has no
    /// cache or could not keep it.
    async fn store_image(&self, _png: &[u8], _width: u32, _height: u32) -> Option<String> {
        None
    }
}
