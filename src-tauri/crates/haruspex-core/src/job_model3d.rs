//! 3D models for jobs: the models of Settings → 3D generation, as the 3D
//! models job reaches them.
//!
//! The servers are the host's business (`host_tools::media::job_model3d` in
//! `haruspex-services`), so the core asks through [`JobModel3dHost`]. Each
//! call goes to the first model of its kind that answers, in the user's
//! order. Bytes go in and come out; the job decides where files go. A core
//! with no host makes none.

use async_trait::async_trait;

use crate::inference::CancellationToken;
use crate::tools::native::model_3d_gen::{DEFAULT_FACES, DEFAULT_TEXTURE};

/// The largest seed these models take.
pub const MAX_MODEL3D_SEED: u64 = i32::MAX as u64;

/// Which of the two lists in Settings a job needs a model of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model3dKind {
    /// A model from a picture.
    Generate,
    /// A skeleton for a model.
    Rig,
}

/// One model to make from a picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Model3dRequest {
    /// PNG, JPEG or WebP bytes.
    pub picture: Vec<u8>,
    /// The most triangles it gets.
    pub faces: u64,
    /// Its texture's edge: 512, 1024, 2048 or 4096.
    pub texture_size: u64,
    /// `None` lets the server choose; the seed it used comes back.
    pub seed: Option<u64>,
}

impl Model3dRequest {
    /// `picture` as a game model, with the tool's own defaults.
    pub fn new(picture: Vec<u8>) -> Self {
        Self {
            picture,
            faces: DEFAULT_FACES,
            texture_size: DEFAULT_TEXTURE,
            seed: None,
        }
    }
}

/// What a human-like skeleton's main bones are called.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoneNames {
    #[default]
    Mixamo,
    Godot,
}

impl BoneNames {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mixamo => "mixamo",
            Self::Godot => "godot",
        }
    }
}

/// One model to give a skeleton.
#[derive(Clone, Debug, PartialEq)]
pub struct RigRequest {
    /// GLB bytes, with no skeleton yet.
    pub glb: Vec<u8>,
    pub bone_names: BoneNames,
    /// `None` lets the server choose; the seed it used comes back.
    pub seed: Option<u64>,
}

/// A model as it came back, and what the server says of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Made3d {
    /// GLB bytes.
    pub glb: Vec<u8>,
    pub seed: Option<u64>,
    pub triangles: Option<u64>,
    /// Bones, for a rig.
    pub bones: Option<u64>,
    /// A rig whose skeleton is human-like, so that its main bones have names.
    pub humanoid: bool,
    /// The model that made it, as its server lists it.
    pub model: String,
    /// Its server ("llama-toolchest at gpu:3000").
    pub served_by: String,
}

/// Told what the server is doing ("Painting the texture") as it changes.
pub type OnPhase<'a> = &'a (dyn Fn(&str) + Send + Sync);

/// The host's 3D models, as a job makes things with them. An error is a
/// sentence for the run's report. A cancelled call ends with one too, after
/// telling the server to drop its job; the caller's token says which it was.
#[async_trait]
pub trait JobModel3dHost: Send + Sync {
    /// Whether some model of `kind` is on and its server answers; or why
    /// not, naming the Settings page.
    async fn ready(&self, kind: Model3dKind) -> Result<(), String>;

    /// Make a model from a picture.
    async fn generate(
        &self,
        request: Model3dRequest,
        cancel: &CancellationToken,
        on: OnPhase<'_>,
    ) -> Result<Made3d, String>;

    /// Give a model a skeleton and skin weights.
    async fn rig(
        &self,
        request: RigRequest,
        cancel: &CancellationToken,
        on: OnPhase<'_>,
    ) -> Result<Made3d, String>;
}
