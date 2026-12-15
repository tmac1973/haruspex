//! What `/api/v1/metrics` reports about this server (services'
//! `owner::metrics` serves it). Counts only: no user's name, no chat and no
//! setting.

use std::sync::Arc;
use std::time::Instant;

use haruspex_services::owner::metrics::{Sample, Source};
use haruspex_services::server_util::BoxFuture;
use haruspex_services::sidecar_util::SidecarStatus;

use crate::host::Server;

pub struct ServerMetrics {
    pub server: Arc<Server>,
    pub started: Instant,
}

impl Source for ServerMetrics {
    fn samples(&self) -> BoxFuture<Vec<Sample>> {
        let server = self.server.clone();
        let started = self.started;
        Box::pin(async move {
            let llama = server.llama.get_status().await;
            samples(&server, started, &llama)
        })
    }
}

fn samples(s: &Server, started: Instant, llama: &SidecarStatus) -> Vec<Sample> {
    let mut out = vec![Sample::gauge(
        "haruspex_uptime_seconds",
        "Seconds since the server started.",
        started.elapsed().as_secs_f64().floor(),
    )];
    match s.db.list_users() {
        Ok(users) => out.push(Sample::gauge(
            "haruspex_users",
            "Users who can sign in.",
            users.len() as f64,
        )),
        Err(e) => log::warn!("[metrics] users not counted: {e}"),
    }
    for (kind, n) in [
        ("chat", s.chat.running_turns()),
        ("code", s.code.running_turns()),
        ("shell", s.shell.running_turns()),
    ] {
        out.push(
            Sample::gauge(
                "haruspex_turns_running",
                "Turns running now, by tab.",
                n as f64,
            )
            .label("kind", kind),
        );
    }
    let (queued, running) = s.jobs.active_counts();
    for (state, n) in [("queued", queued), ("running", running)] {
        out.push(
            Sample::gauge("haruspex_job_runs", "Job runs queued or running.", n as f64)
                .label("state", state),
        );
    }
    let tickets = s.core.queue.snapshot();
    for state in ["waiting", "running"] {
        let n = tickets.iter().filter(|t| t.state == state).count();
        out.push(
            Sample::gauge(
                "haruspex_inference_queue",
                "Requests for the model, waiting or running.",
                n as f64,
            )
            .label("state", state),
        );
    }
    out.push(Sample::gauge(
        "haruspex_llama_server_up",
        "1 when llama-server is ready for requests.",
        if matches!(llama, SidecarStatus::Ready) {
            1.0
        } else {
            0.0
        },
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new server: no users, nothing running, llama-server down. Every
    /// number is there, and nothing but fixed words in the labels.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_server_reports_every_number() {
        let dir = tempfile::tempdir().unwrap();
        let folders = crate::host::Folders {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
            resources: None,
            web: None,
            workspaces: dir.path().join("workspaces"),
        };
        std::fs::create_dir_all(&folders.data).unwrap();
        std::fs::create_dir_all(&folders.cache).unwrap();
        let (server, _owner) = crate::build(folders).await.unwrap();
        let m = ServerMetrics {
            server: server.clone(),
            started: Instant::now(),
        };
        let got = m.samples().await;
        let value = |name: &str, label: Option<&str>| {
            got.iter()
                .find(|s| {
                    s.name == name && label.is_none_or(|l| s.labels.iter().any(|(_, v)| v == l))
                })
                .unwrap_or_else(|| panic!("{name} {label:?} is missing"))
                .value
        };
        assert_eq!(value("haruspex_users", None), 0.0);
        for kind in ["chat", "code", "shell"] {
            assert_eq!(value("haruspex_turns_running", Some(kind)), 0.0);
        }
        assert_eq!(value("haruspex_job_runs", Some("queued")), 0.0);
        assert_eq!(value("haruspex_job_runs", Some("running")), 0.0);
        assert_eq!(value("haruspex_inference_queue", Some("waiting")), 0.0);
        assert_eq!(value("haruspex_llama_server_up", None), 0.0);
        assert!(value("haruspex_uptime_seconds", None) >= 0.0);
        let words = ["chat", "code", "shell", "queued", "running", "waiting"];
        for s in &got {
            for (_, v) in &s.labels {
                assert!(words.contains(&v.as_str()), "{} has label {v}", s.name);
            }
        }
        server.code_bg.stop_all().await;
    }
}
