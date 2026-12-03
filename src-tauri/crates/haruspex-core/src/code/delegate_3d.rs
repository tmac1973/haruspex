//! `delegate_3d` / `check_3d` helper routing Three.js browser renders through
//! `ExternalToolDelegate::execute(session_id, "render_3d_preview", ...)`.

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::tools::{ExternalToolDelegate, ToolOutput};

/// Invoke `render_3d_preview` on the active [`ExternalToolDelegate`].
pub async fn run_check_3d(
    delegate: &dyn ExternalToolDelegate,
    session_id: &str,
    spec: Value,
    cancel: CancellationToken,
) -> Result<ToolOutput, String> {
    if !delegate.supports("render_3d_preview") {
        return Err("render_3d_preview is not supported by the active external delegate".into());
    }
    delegate
        .execute(session_id, "render_3d_preview", spec, cancel)
        .await
}
