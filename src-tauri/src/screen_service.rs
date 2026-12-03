//! Desktop Tauri implementation of [`haruspex_core::tools::ScreenCaptureService`].

use async_trait::async_trait;
use haruspex_core::tools::{ScreenCaptureResult, ScreenCaptureService};

/// Desktop screen capture service injected into `HaruspexCore` during Tauri setup.
#[derive(Clone, Debug, Default)]
pub struct TauriScreenCaptureService;

#[async_trait]
impl ScreenCaptureService for TauriScreenCaptureService {
    async fn capture_screen(&self, target: Option<&str>) -> Result<ScreenCaptureResult, String> {
        let label = target.unwrap_or("primary");
        Err(format!(
            "Screen capture for '{label}' must be invoked through the desktop screenshot command"
        ))
    }
}
