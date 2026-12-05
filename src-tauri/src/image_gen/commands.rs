//! The Tauri commands the window drives the image pipeline through. Each one
//! is the operation of the same name in [`haruspex_core::image_ops::ops`],
//! where jobs in core call it too.

use haruspex_core::image_ops::checks::CheckReport;
use haruspex_core::image_ops::ground::{GroundContrast, SpriteTone};
use haruspex_core::image_ops::ops::{
    self, ImageResultCheck, NormalizeResult, PaletteSpread, SeamInputs, SplitResult,
};
use haruspex_core::image_ops::profile::{AssetKind, Background, NormalizeProfile};
use haruspex_core::image_ops::stats::ImageStats;
use haruspex_core::image_ops::texture::transition::{TransitionEdge, TransitionView};
use haruspex_core::image_ops::texture::TextureRecipe;

#[tauri::command]
pub fn image_normalize(
    bytes: Vec<u8>,
    profile: NormalizeProfile,
    kind: AssetKind,
) -> Result<NormalizeResult, String> {
    ops::image_normalize(bytes, profile, kind)
}

#[tauri::command]
pub fn image_check(stats: ImageStats, profile: NormalizeProfile, kind: AssetKind) -> CheckReport {
    ops::image_check(stats, profile, kind)
}

#[tauri::command]
pub fn image_palette_spread(palette: Vec<u32>) -> PaletteSpread {
    ops::image_palette_spread(palette)
}

#[tauri::command]
pub fn image_split_sheet(
    bytes: Vec<u8>,
    alpha_threshold: Option<u8>,
    background: Option<Background>,
    palette_size: Option<u32>,
) -> Result<SplitResult, String> {
    ops::image_split_sheet(bytes, alpha_threshold, background, palette_size)
}

#[tauri::command]
pub fn image_contact_sheet(images: Vec<Vec<u8>>, cell: u32) -> Result<Vec<u8>, String> {
    ops::image_contact_sheet(images, cell)
}

#[tauri::command]
pub fn image_fit_cover(bytes: Vec<u8>, width: u32, height: u32) -> Result<Vec<u8>, String> {
    ops::image_fit_cover(bytes, width, height)
}

#[tauri::command]
pub fn image_extract_palette(
    bytes: Vec<u8>,
    count: u32,
    background: Option<Background>,
) -> Result<Vec<u32>, String> {
    ops::image_extract_palette(bytes, count, background)
}

#[tauri::command]
pub fn image_clear_canvas(width: u32, height: u32) -> Result<Vec<u8>, String> {
    ops::image_clear_canvas(width, height)
}

#[tauri::command]
pub fn image_transparent_fraction(bytes: Vec<u8>) -> Result<f32, String> {
    ops::image_transparent_fraction(bytes)
}

#[tauri::command]
pub fn image_result_check(bytes: Vec<u8>) -> Result<ImageResultCheck, String> {
    ops::image_result_check(bytes)
}

#[tauri::command]
pub fn image_seam_inputs(bytes: Vec<u8>) -> Result<SeamInputs, String> {
    ops::image_seam_inputs(bytes)
}

#[tauri::command]
pub fn image_seam_finish(rolled: Vec<u8>, repainted: Vec<u8>) -> Result<Vec<u8>, String> {
    ops::image_seam_finish(rolled, repainted)
}

#[tauri::command]
pub fn image_default_profile() -> NormalizeProfile {
    ops::image_default_profile()
}

#[tauri::command]
pub fn image_effective_profile(profile: NormalizeProfile, kind: AssetKind) -> NormalizeProfile {
    ops::image_effective_profile(profile, kind)
}

#[tauri::command]
pub fn texture_render(
    recipe: TextureRecipe,
    size: u32,
    seed: u32,
    variants: u32,
    palette: Vec<u32>,
) -> Result<Vec<Vec<u8>>, String> {
    ops::texture_render(recipe, size, seed, variants, palette)
}

#[tauri::command]
pub fn texture_validate(recipe: serde_json::Value) -> Result<(), String> {
    ops::texture_validate(recipe)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn texture_transition_render(
    view: TransitionView,
    a: TextureRecipe,
    other: Option<TextureRecipe>,
    edge: TransitionEdge,
    size: u32,
    seed_a: u32,
    seed_other: u32,
    palette: Vec<u32>,
) -> Result<Vec<u8>, String> {
    ops::texture_transition_render(view, a, other, edge, size, seed_a, seed_other, palette)
}

#[tauri::command]
pub fn texture_transition_preview(
    view: TransitionView,
    sheet: Vec<u8>,
    size: u32,
) -> Result<Vec<u8>, String> {
    ops::texture_transition_preview(view, sheet, size)
}

#[tauri::command]
pub fn texture_sprite_tone(sprites: Vec<Vec<u8>>) -> Result<Option<SpriteTone>, String> {
    ops::texture_sprite_tone(sprites)
}

#[tauri::command]
pub fn texture_ground_contrast(
    tile: Vec<u8>,
    sprites: Vec<Vec<u8>>,
) -> Result<Option<GroundContrast>, String> {
    ops::texture_ground_contrast(tile, sprites)
}

#[tauri::command]
pub fn texture_ground_preview(
    tile: Vec<u8>,
    scale: u32,
    sprites: Vec<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    ops::texture_ground_preview(tile, scale, sprites)
}

#[tauri::command]
pub fn texture_transition_validate(
    view: TransitionView,
    edge: serde_json::Value,
) -> Result<(), String> {
    ops::texture_transition_validate(view, edge)
}
