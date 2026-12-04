//! Remote web chat: a limited chat client served over HTTP to browsers on the
//! host's network.
//!
//! Three parts. [`server`] is transport and admission control: serve the
//! page, authenticate the caller, accept prompts. [`relay`] holds what each
//! guest's page shows, and fans a turn's progress out to it. [`turns`] runs
//! each turn in `haruspex-core`, so no window is needed to answer a guest.
//!
//! What this is not: a mirror of the desktop UI. A guest gets their own
//! session, independent of whoever is sitting at the machine. Contention is
//! the inference queue's business — the local lane serialises, a
//! parallel-capable remote backend does not — and a guest's turn asks for a
//! slot like any other.

pub mod auth;
pub mod commands;
pub mod link;
pub mod relay;
pub mod server;
pub mod turns;

use std::sync::{Arc, Mutex};

pub use commands::*;
pub use server::{RemoteConfig, RemoteStatus};

use crate::owner::trust::Trust;
use crate::sync_util::LockExt;
use relay::Relay;
use server::Running;

/// Managed state: the running server, if any, and the relay that outlives
/// individual server lifetimes only in the sense that it is cleared on stop.
pub struct RemoteServer {
    running: Mutex<Option<Running>>,
    /// What runs the guests' turns while the server is up.
    host: Mutex<Option<Arc<dyn server::Host>>>,
    relay: Arc<Relay>,
    /// Who may chat without the link; outlives restarts, and changes in place.
    trust: Arc<Trust>,
}

impl Default for RemoteServer {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteServer {
    pub fn new() -> Self {
        RemoteServer {
            running: Mutex::new(None),
            host: Mutex::new(None),
            relay: Arc::new(Relay::new()),
            trust: Arc::new(Trust::default()),
        }
    }

    pub fn relay(&self) -> Arc<Relay> {
        self.relay.clone()
    }

    pub fn trust(&self) -> Arc<Trust> {
        self.trust.clone()
    }

    pub fn status(&self) -> RemoteStatus {
        let running = self.running.lock_or_recover();
        match running.as_ref() {
            Some(r) => RemoteStatus {
                running: true,
                port: Some(r.port),
                bind_all: r.bind_all,
                sessions: self.relay.session_count(),
                fingerprint: Some(r.fingerprint.clone()),
            },
            None => RemoteStatus {
                running: false,
                port: None,
                bind_all: false,
                sessions: 0,
                fingerprint: None,
            },
        }
    }

    /// True when a server is already up on this exact configuration, so a
    /// settings write that changed nothing does not drop live sessions. Who
    /// can connect is left out: it changes in place.
    pub fn matches(&self, config: &RemoteConfig) -> bool {
        let running = self.running.lock_or_recover();
        running.as_ref().is_some_and(|r| {
            r.port == config.port && r.bind_all == config.bind_all && r.token == config.token
        })
    }

    pub fn install(&self, server: Running, host: Arc<dyn server::Host>) {
        *self.host.lock_or_recover() = Some(host);
        let previous = {
            let mut running = self.running.lock_or_recover();
            running.replace(server)
        };
        if let Some(previous) = previous {
            previous.stop();
        }
    }

    /// Stop a guest's turn, by the relay's id for it.
    pub fn cancel_turn(&self, turn_id: &str) {
        let host = self.host.lock_or_recover().clone();
        if let Some(host) = host {
            host.cancel(turn_id);
        }
    }

    /// Stop and forget every session, returning once the port is free.
    /// Sessions are not persisted by design: their clients are gone the moment
    /// the port closes.
    pub async fn shutdown(&self) {
        // Taken out of the lock first: waiting for the port to come free can't
        // hold it.
        let previous = self.running.lock_or_recover().take();
        *self.host.lock_or_recover() = None;
        let Some(previous) = previous else {
            self.relay.clear();
            return;
        };
        previous.stop();
        // Clearing drops every session's sender, which ends each guest's
        // stream; otherwise an open page would hold the graceful shutdown open
        // until the grace period cut it.
        self.relay.clear();
        previous.shutdown().await;
        log::info!("[remote] stopped");
    }
}
