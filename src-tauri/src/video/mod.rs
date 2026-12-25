//! The video tools live in `haruspex_services::video`; this adds their Tauri
//! commands.

pub use haruspex_services::video::*;

pub mod commands;

use tauri::{AppHandle, Manager};

/// What the app's transcriptions run whisper with.
pub fn transcriber(app: &AppHandle) -> transcribe::Transcriber {
    transcribe::Transcriber {
        sidecars: crate::sidecar_util::sidecar_host(app),
        whisper: app.state::<crate::whisper::VideoWhisper>().inner().clone(),
        models_dir: app
            .state::<crate::models::ModelManager>()
            .models_dir()
            .to_path_buf(),
        fetch_model: fetch_model(app.clone()),
    }
}

/// Downloads whisper base.en, with its progress shown in the window.
fn fetch_model(app: AppHandle) -> transcribe::FetchModel {
    std::sync::Arc::new(move || {
        let app = app.clone();
        Box::pin(async move {
            let models = app.state::<crate::models::ModelManager>();
            let proxy = haruspex_services::owner::host_rpc::stored_proxy(
                &app.state::<crate::db::InstanceDb>(),
            );
            models.set_proxy(proxy).await;
            let progress = crate::models::progress(&app);
            haruspex_services::models::whisper_base_ready(&models, &progress).await
        })
    })
}
