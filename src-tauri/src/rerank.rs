//! `haruspex_services::rerank`, with its Tauri commands.

pub use haruspex_services::rerank::*;

/// Rank `documents` by how well each answers `query`, with the rerank model
/// `model` at `base_url`.
#[tauri::command]
pub async fn rerank_run(
    base_url: String,
    api_key: Option<String>,
    model: String,
    query: String,
    documents: Vec<String>,
    timeout_ms: Option<u64>,
) -> Result<RerankResult, String> {
    haruspex_services::rerank::rerank_run(base_url, api_key, model, query, documents, timeout_ms)
        .await
}

/// The models a server lists at `GET /v1/models`, sorted by id.
#[tauri::command]
pub async fn server_models_list(
    base_url: String,
    api_key: Option<String>,
) -> Result<Vec<ServerModel>, String> {
    haruspex_services::rerank::server_models_list(base_url, api_key).await
}
