//! The media host tools live in `haruspex_services::host_tools::media`; this
//! builds their host from the app's handle and runs the bundled image engine
//! from the app's state.

pub use haruspex_services::host_tools::media::*;

use async_trait::async_trait;
use haruspex_services::host_tools::media::image_local::LocalEngine;
use tauri::Manager;

/// The app's folders, registries, sidecars and engines, for the media tools.
pub fn media_host(app: &tauri::AppHandle) -> MediaHost {
    MediaHost {
        data_dir: app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Failed to resolve app data dir: {}", e)),
        // The desktop's one user's folder is the app's.
        user_dir: None,
        events: app
            .try_state::<haruspex_core::events::EventBus>()
            .map(|bus| bus.inner().clone()),
        tasks: app
            .try_state::<crate::tasks::BackgroundTasks>()
            .map(|t| t.inner().clone()),
        video_tasks: app
            .try_state::<crate::video::tasks::VideoTasks>()
            .map(|t| t.inner().clone()),
        sidecars: crate::sidecar_util::sidecar_host(app),
        koko: app.state::<crate::tts::TtsEngine>().koko(),
        transcriber: crate::video::transcriber(app),
        engine: std::sync::Arc::new(AppEngine(app.clone())),
    }
}

/// The app's engine.
pub struct AppEngine(pub tauri::AppHandle);

#[async_trait]
impl LocalEngine for AppEngine {
    async fn start(&self, model_id: &str) -> Result<(), crate::image_engine::ImageEngineError> {
        let engine = self.0.state::<crate::image_engine::ImageEngine>();
        let models = self.0.state::<crate::models::ModelManager>();
        engine
            .start(
                &crate::image_engine::engine_host(&self.0),
                models.models_dir(),
                model_id,
            )
            .await
    }

    async fn request(&self, path: &str, body: String, timeout_ms: u64) -> Result<String, String> {
        crate::image_engine::image_engine_request(path.to_string(), body, timeout_ms).await
    }

    fn can_edit(&self, model_id: &str) -> bool {
        let models = self.0.state::<crate::models::ModelManager>();
        crate::image_models::catalogue_with_state(models.models_dir())
            .iter()
            .any(|m| m.id == model_id && m.can_edit)
    }

    fn can_upscale(&self) -> bool {
        let models = self.0.state::<crate::models::ModelManager>();
        crate::image_models::upscaler_path(models.models_dir()).is_file()
    }

    async fn upscale(&self, png: &[u8], timeout_ms: u64) -> Result<String, String> {
        let models = self.0.state::<crate::models::ModelManager>();
        crate::image_engine::upscale_picture(
            &crate::image_engine::engine_host(&self.0),
            models.models_dir(),
            png,
            timeout_ms,
        )
        .await
    }
}
