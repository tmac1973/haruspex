//! Following a queued job to its end: the poll loop that llama-toolchest's
//! image, video and music jobs share, and ace-server's songs too.

use std::future::Future;
use std::time::Duration;

use haruspex_core::inference::CancellationToken;
use serde_json::Value;

use super::music::Server;

/// The backend name llama-toolchest servers go by in Settings.
pub const TOOLCHEST: &str = "llama-toolchest";
/// Where llama-toolchest lists its models.
pub const MODELS_ROUTE: &str = "/v1/models";
/// Polls that may fail in a row before the job is given up on.
pub const MAX_FAILED_POLLS: u32 = 20;
/// What a poll answered 404 means on llama-toolchest.
pub const GONE: &str =
    "llama-toolchest no longer has this job: it was deleted, or ended over a day ago.";

/// Job `id` under `jobs` (`/v1/images/jobs`, …).
pub fn job_route(jobs: &str, id: &str) -> String {
    format!("{jobs}/{}", urlencoding::encode(id))
}

/// Ask llama-toolchest to drop the job at `path`, without waiting on the answer.
pub fn remove_job(server: &Server, path: &str) {
    let call = server.request("DELETE", path, None);
    tokio::spawn(async move {
        let _ = crate::toolchest::toolchest_json(call).await;
    });
}

/// How one poll went.
pub enum Polled<E> {
    /// The server answered.
    Answer(Value),
    /// Give up at once: the poll was stopped, or the job is gone.
    Stop(E),
    /// Any other failure. [`MAX_FAILED_POLLS`] of these in a row end the follow.
    Failed(E),
}

/// Follow `job` while `pending` says it is still going, polling every
/// `every`. `poll` asks after it, `read` folds an answer in (an error ends
/// the follow), and `stop`, when the turn is stopped, drops the job on the
/// server and words why it ended. The job as it ended.
pub async fn follow<S, E, Fut>(
    mut job: S,
    cancel: &CancellationToken,
    every: Duration,
    mut pending: impl FnMut(&S) -> bool,
    poll: impl Fn(&S) -> Fut,
    mut read: impl FnMut(&mut S, Value) -> Result<(), E>,
    stop: impl FnOnce(&S) -> E,
) -> Result<S, E>
where
    Fut: Future<Output = Polled<E>>,
{
    let mut failed_polls = 0;
    while pending(&job) {
        tokio::select! {
            _ = cancel.cancelled() => return Err(stop(&job)),
            _ = tokio::time::sleep(every) => {}
        }
        match poll(&job).await {
            Polled::Answer(v) => {
                failed_polls = 0;
                read(&mut job, v)?;
            }
            Polled::Stop(e) => return Err(e),
            Polled::Failed(e) => {
                failed_polls += 1;
                if failed_polls >= MAX_FAILED_POLLS {
                    return Err(e);
                }
            }
        }
    }
    Ok(job)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comfy::ComfyError;
    use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    const JOBS: &str = "/v1/test/jobs";

    /// A server whose job answers with `status` each time it is asked; how
    /// many times it was asked, and its base URL.
    async fn serve(status: StatusCode, body: Value) -> (Arc<Mutex<u32>>, String) {
        let asked = Arc::new(Mutex::new(0u32));
        let app =
            Router::new()
                .route(
                    "/v1/test/jobs/{id}",
                    get(
                        |State((asked, status, body)): State<(
                            Arc<Mutex<u32>>,
                            StatusCode,
                            Value,
                        )>| async move {
                            *asked.lock().unwrap() += 1;
                            (status, Json(body))
                        },
                    ),
                )
                .with_state((asked.clone(), status, body));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (asked, format!("http://{addr}"))
    }

    /// Follow job `j1` on `base` the way the toolchest modules do; the job
    /// is its status.
    async fn follow_on(base: &str) -> Result<String, String> {
        let server = Server {
            base_url: base.to_string(),
            api_key: String::new(),
        };
        let cancel = CancellationToken::new();
        let server = &server;
        follow(
            "running".to_string(),
            &cancel,
            Duration::from_millis(1),
            |s| s == "running",
            |_| {
                let path = job_route(JOBS, "j1");
                let call = server.request("GET", &path, None);
                async move {
                    match crate::toolchest::toolchest_json(call).await {
                        Ok(v) => Polled::Answer(v),
                        Err(ComfyError::Rejected { status: 404, .. }) => Polled::Stop(GONE.into()),
                        Err(e) => Polled::Failed(e.to_string()),
                    }
                }
            },
            |s, v| {
                if let Some(status) = v.get("status").and_then(Value::as_str) {
                    *s = status.to_string();
                }
                Ok(())
            },
            |_| "Cancelled.".to_string(),
        )
        .await
    }

    #[tokio::test]
    async fn follows_a_job_to_its_end() {
        let (asked, base) = serve(StatusCode::OK, json!({ "status": "succeeded" })).await;
        assert_eq!(follow_on(&base).await.unwrap(), "succeeded");
        assert_eq!(*asked.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn a_job_the_server_no_longer_has_ends_at_once() {
        let (asked, base) = serve(StatusCode::NOT_FOUND, json!({ "error": "no job" })).await;
        assert_eq!(follow_on(&base).await.unwrap_err(), GONE);
        assert_eq!(*asked.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn gives_up_after_too_many_failed_polls_in_a_row() {
        let (asked, base) = serve(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "down" }),
        )
        .await;
        let err = follow_on(&base).await.unwrap_err();
        assert_ne!(err, GONE);
        assert_eq!(*asked.lock().unwrap(), MAX_FAILED_POLLS);
    }

    #[tokio::test]
    async fn a_stopped_turn_stops_without_polling() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let out: Result<(), String> = follow(
            (),
            &cancel,
            Duration::from_secs(60),
            |_| true,
            |_| async { Polled::Answer(Value::Null) },
            |_, _| Ok(()),
            |_| "Cancelled.".to_string(),
        )
        .await;
        assert_eq!(out.unwrap_err(), "Cancelled.");
    }
}
