//! The Tauri commands the window drives the image pipeline through. Each one
//! is the operation of the same name in [`haruspex_core::image_ops::ops`],
//! where jobs in core call it too.

use haruspex_core::image_ops::checks::CheckReport;
use haruspex_core::image_ops::ops::{
    self, ImageResultCheck, NormalizeResult, PaletteSpread, SeamInputs, SplitResult,
};
use haruspex_core::image_ops::profile::{AssetKind, Background, NormalizeProfile};
use haruspex_core::image_ops::stats::ImageStats;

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
