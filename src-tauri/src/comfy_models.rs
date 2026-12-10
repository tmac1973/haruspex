//! `haruspex_services::comfy_models`, with its Tauri commands.

pub use haruspex_services::comfy_models::*;
use tauri::AppHandle;

use crate::models::{ModelManager, VerifiedFile};

#[tauri::command]
pub fn comfy_model_catalogue() -> Vec<ComfyModelSet> {
    haruspex_services::comfy_models::comfy_model_catalogue()
}

/// Whether Haruspex can write the server's model folders directly.
#[tauri::command]
pub async fn comfy_can_install_directly(base_url: String, api_key: String) -> bool {
    haruspex_services::comfy_models::comfy_can_install_directly(base_url, api_key).await
}

/// Download the files `family` is missing into the server's own folders,
/// verified, through the LLM download path (progress, resume, cancel, proxy).
/// Returns the filenames it installed.
#[tauri::command]
pub async fn comfy_install_direct(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
    base_url: String,
    api_key: String,
    family: String,
    proxy: Option<crate::proxy::ProxyConfig>,
) -> Result<Vec<String>, String> {
    if !is_loopback(&base_url) {
        return Err("The image backend is not on this machine.".into());
    }
    let set = catalogue()
        .into_iter()
        .find(|s| s.family == family)
        .ok_or_else(|| format!("No model files are listed for {family}."))?;
    let answer = folder_answer(&base_url, &api_key).await?;
    let folders = local_folders(&answer)
        .ok_or("ComfyUI's model folders are not on this machine, or cannot be written.")?;
    let todo = missing(&set, &folders);
    let files = todo
        .iter()
        .map(|f| {
            let dir = folders
                .get(&f.folder)
                .and_then(|d| d.first())
                .ok_or_else(|| {
                    format!(
                        "ComfyUI's models/{} folder is not on this machine, or cannot be written.",
                        f.folder.key()
                    )
                })?;
            Ok(VerifiedFile {
                url: &f.url,
                dir,
                filename: &f.filename,
                size_bytes: f.size_bytes,
                sha256: &f.sha256,
            })
        })
        .collect::<Result<Vec<VerifiedFile>, String>>()?;
    state
        .download_set(
            &crate::models::progress(&app),
            &format!("comfy:{family}"),
            proxy,
            &files,
        )
        .await?;
    Ok(todo.into_iter().map(|f| f.filename.clone()).collect())
}
