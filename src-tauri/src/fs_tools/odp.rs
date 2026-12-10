//! `haruspex_services::fs_tools::odp`, with its Tauri commands.

use haruspex_services::fs_tools::slides::{Slide, SlideOrientation};

#[tauri::command]
pub async fn fs_write_odp(
    workdir: String,
    rel_path: String,
    slides: Vec<Slide>,
    orientation: Option<SlideOrientation>,
    overwrite: Option<bool>,
) -> Result<(), String> {
    haruspex_services::fs_tools::odp::fs_write_odp(
        workdir,
        rel_path,
        slides,
        orientation,
        overwrite,
    )
    .await
}
