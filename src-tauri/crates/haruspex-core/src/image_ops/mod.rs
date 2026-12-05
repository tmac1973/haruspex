//! Mechanical image normalization: the coherence layer that does not depend on
//! the model behaving.
//!
//! Reference conditioning gets a generation into the right neighbourhood and
//! can drift, weaken, or be unavailable entirely on a backend that cannot do
//! it. Palette and grid do not care. Forcing every asset through the same
//! sixteen colours and the same pixel grid is what actually makes forty
//! sprites look like one game — measured, not asserted: an IP-Adapter pass on
//! SD1.5 transfers palette and feel rather than fine rendering detail, so this
//! is the half that finishes the job.
//!
//! `profile.rs` holds every tunable the pipeline has, `palette.rs` the colour
//! work, `normalize.rs` the pass itself, `stats.rs` what it measured on the
//! way past, `checks.rs` the thresholds those measurements are judged
//! against, `sheet.rs` the contact sheet a run is reviewed through,
//! `split.rs` the cut that turns one generated sheet into its sprites,
//! `tiling.rs` whether a texture tiles, `ground.rs` whether sprites show up
//! on it, `texture/` textures drawn by code from a recipe, `upscale.rs` the finish an ESRGAN upscale needs, `mask.rs`
//! the canvas, mask and paste-back of an edit to part of a picture, and
//! `ops.rs` the operations the window reaches as Tauri commands
//! (`src-tauri/src/image_gen/commands.rs`) and jobs in core call directly.

pub mod checks;
pub mod ground;
pub mod mask;
pub mod normalize;
pub mod ops;
pub mod palette;
pub mod png;
pub mod profile;
pub mod sheet;
pub mod split;
pub mod stats;
pub mod texture;
pub mod tiling;
pub mod upscale;
