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

/// Where a llama-toolchest job is. A status the server words some other
/// way, or leaves out, reads as queued.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JobStatus {
    #[default]
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobStatus {
    /// The status of the job `v`, from its `status`.
    pub fn of(v: &Value) -> Self {
        match v.get("status").and_then(Value::as_str) {
            Some("running") => Self::Running,
            Some("succeeded") => Self::Succeeded,
            Some("failed") => Self::Failed,
            Some("cancelled") => Self::Cancelled,
            _ => Self::Queued,
        }
    }

    /// Whether the job has stopped: it succeeded, failed or was cancelled.
    pub fn ended(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

/// The id of the job `v`, or `None` when it has none.
pub fn job_id(v: &Value) -> Option<String> {
    v.get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The server at `url` (trimmed), called with `api_key`.
pub fn server_at(url: &str, api_key: &str) -> Server {
    Server {
        base_url: url.trim().to_string(),
        api_key: api_key.to_string(),
    }
}

/// Job `id` under `jobs` (`/v1/images/jobs`, …).
pub fn job_route(jobs: &str, id: &str) -> String {
    format!("{jobs}/{}", urlencoding::encode(id))
}

/// Ask llama-toolchest to drop the ended job at `path`, without waiting on
/// the answer.
pub fn remove_job(server: &Server, path: &str) {
    let call = server.request("DELETE", path, None);
    tokio::spawn(async move {
        let _ = crate::toolchest::toolchest_json(call).await;
    });
}

/// Stop the job at `path`, which may still be in flight, and delete it once
/// it has stopped ([`drop_job`]), without waiting on it.
pub fn stop_job(server: &Server, path: &str) {
    let (server, path) = (server.clone(), path.to_string());
    tokio::spawn(async move { drop_job(&server, &path, Duration::from_secs(1)).await });
}

/// How many times a stopped job is asked after before it is left for
/// toolchest's own daily clean-up.
const DROP_TRIES: u32 = 60;

/// Delete the job at `path` for good. `DELETE` on a job in flight only
/// cancels it, and the job stays listed until a second `DELETE` once it has
/// ended; so it is sent until the job is gone, asking every `every` while
/// the job is still stopping. A server that keeps an ended job after a
/// second `DELETE` (a build before hard delete) is left at that.
pub async fn drop_job(server: &Server, path: &str, every: Duration) {
    use crate::toolchest::toolchest_json;
    let mut ended = false;
    for _ in 0..DROP_TRIES {
        if toolchest_json(server.request("DELETE", path, None))
            .await
            .is_err()
        {
            // Gone already, or the server isn't answering: nothing to do.
            return;
        }
        let Ok(job) = toolchest_json(server.request("GET", path, None)).await else {
            // Gone (404): deleted.
            return;
        };
        let status = job.get("status").and_then(Value::as_str).unwrap_or("");
        if matches!(status, "queued" | "running") {
            tokio::time::sleep(every).await;
        } else if ended {
            return;
        } else {
            ended = true;
        }
    }
    log::warn!("llama-toolchest job {path} was stopped but has not ended");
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

    #[test]
    fn a_status_reads_as_toolchest_words_it_and_anything_else_as_queued() {
        let of = |v: Value| JobStatus::of(&v);
        assert_eq!(of(json!({ "status": "running" })), JobStatus::Running);
        assert_eq!(of(json!({ "status": "succeeded" })), JobStatus::Succeeded);
        assert_eq!(of(json!({ "status": "failed" })), JobStatus::Failed);
        assert_eq!(of(json!({ "status": "cancelled" })), JobStatus::Cancelled);
        assert_eq!(of(json!({ "status": "warming" })), JobStatus::Queued);
        assert_eq!(of(json!({ "status": "Running" })), JobStatus::Queued);
        assert_eq!(of(json!({})), JobStatus::Queued);
        assert!(!JobStatus::Queued.ended() && !JobStatus::Running.ended());
        assert!(JobStatus::Succeeded.ended() && JobStatus::Failed.ended());
        assert!(JobStatus::Cancelled.ended());
        assert_eq!(job_id(&json!({ "id": "" })), None);
        assert_eq!(job_id(&json!({ "id": "j1" })).as_deref(), Some("j1"));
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

    /// A job as toolchest keeps one: `DELETE` cancels it while it runs (it
    /// takes `stopping` more polls to end), and deletes it once it has ended.
    /// The calls it got, in order, and its base URL.
    async fn serve_job(stopping: u32) -> (Arc<Mutex<Vec<String>>>, String) {
        #[derive(Clone)]
        struct Job {
            calls: Arc<Mutex<Vec<String>>>,
            // "running", "cancelling" with polls left, "cancelled" or gone.
            state: Arc<Mutex<(String, u32)>>,
        }
        let job = Job {
            calls: Arc::new(Mutex::new(Vec::new())),
            state: Arc::new(Mutex::new(("running".into(), stopping))),
        };
        let app = Router::new()
            .route(
                "/v1/test/jobs/{id}",
                get(|State(j): State<Job>| async move {
                    j.calls.lock().unwrap().push("GET".into());
                    let mut s = j.state.lock().unwrap();
                    if s.0 == "gone" {
                        return (StatusCode::NOT_FOUND, Json(json!({ "error": "no job" })));
                    }
                    if s.0 == "cancelling" {
                        if s.1 == 0 {
                            s.0 = "cancelled".into();
                        } else {
                            s.1 -= 1;
                        }
                    }
                    let status = if s.0 == "cancelling" { "running" } else { &s.0 };
                    (
                        StatusCode::OK,
                        Json(json!({ "id": "j1", "status": status })),
                    )
                })
                .delete(|State(j): State<Job>| async move {
                    j.calls.lock().unwrap().push("DELETE".into());
                    let mut s = j.state.lock().unwrap();
                    match s.0.as_str() {
                        "gone" => StatusCode::NOT_FOUND,
                        "running" => {
                            s.0 = "cancelling".into();
                            StatusCode::NO_CONTENT
                        }
                        "cancelling" => StatusCode::NO_CONTENT,
                        _ => {
                            s.0 = "gone".into();
                            StatusCode::NO_CONTENT
                        }
                    }
                }),
            )
            .with_state(job.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (job.calls, format!("http://{addr}"))
    }

    fn server(base: String) -> Server {
        Server {
            base_url: base,
            api_key: String::new(),
        }
    }

    #[tokio::test]
    async fn a_stopped_job_is_cancelled_then_deleted_once_it_ends() {
        let (calls, base) = serve_job(2).await;
        drop_job(&server(base), "/v1/test/jobs/j1", Duration::from_millis(1)).await;
        assert_eq!(
            *calls.lock().unwrap(),
            [
                "DELETE", "GET", // cancelled, still running
                "DELETE", "GET", // still running
                "DELETE", "GET", // ended: cancelled
                "DELETE", "GET", // deleted: gone
            ]
        );
    }

    #[tokio::test]
    async fn a_job_that_stops_at_once_is_deleted_without_waiting_and_then_left() {
        let (calls, base) = serve_job(0).await;
        let server = server(base);
        drop_job(&server, "/v1/test/jobs/j1", Duration::from_secs(60)).await;
        assert_eq!(*calls.lock().unwrap(), ["DELETE", "GET", "DELETE", "GET"]);
        let n = calls.lock().unwrap().len();
        drop_job(&server, "/v1/test/jobs/j1", Duration::from_millis(1)).await;
        // A job already gone is left at its first refused DELETE.
        assert_eq!(calls.lock().unwrap().len(), n + 1);
    }
}
