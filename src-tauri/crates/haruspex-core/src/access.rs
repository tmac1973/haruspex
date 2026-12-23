//! Telling open event streams that someone's access may have ended.
//!
//! A request is checked when it arrives, but an event stream stays open long
//! after. So whatever takes access away (a revoked device, a new password, a
//! removed user, a changed Settings → Remote control) calls [`changed`], and
//! each open stream then checks its own credentials again and ends if they
//! no longer work ([`AccessWatch`]). One signal serves the whole process:
//! a stream told of a change that isn't its own only looks and carries on.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use tokio::sync::broadcast;

/// How often a stream checks again unasked, for an end nothing announces: a
/// sign-in that expires, or a trusted computer whose address moved on.
const CHECK_EVERY: Duration = Duration::from_secs(30);

#[derive(Clone)]
enum Change {
    /// Something changed: check again.
    Check,
    /// The browser holding this session token signed out. The token itself
    /// may still be good (a device's is), so checking wouldn't tell.
    SignedOut(Arc<str>),
}

static CHANGES: LazyLock<broadcast::Sender<Change>> = LazyLock::new(|| broadcast::channel(64).0);

/// Someone's access may have changed: every open stream checks its own.
/// Call it once the change is in effect.
pub fn changed() {
    let _ = CHANGES.send(Change::Check);
}

/// End the streams a browser opened with the session cookie `token`.
pub fn signed_out(token: &str) {
    let _ = CHANGES.send(Change::SignedOut(token.into()));
}

/// One open stream's watch on its access.
pub struct AccessWatch {
    changes: broadcast::Receiver<Change>,
    timer: tokio::time::Interval,
}

impl AccessWatch {
    /// Start watching. Do it before checking the request's credentials, or a
    /// change made in between is missed.
    pub fn start() -> Self {
        let mut timer =
            tokio::time::interval_at(tokio::time::Instant::now() + CHECK_EVERY, CHECK_EVERY);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Self {
            changes: CHANGES.subscribe(),
            timer,
        }
    }

    /// Wait until the stream has to end: its browser, holding the session
    /// cookie `token`, signed out, or `allowed` says no after a change. Safe
    /// to drop and call again.
    pub async fn ended(&mut self, token: Option<&str>, mut allowed: impl FnMut() -> bool) {
        loop {
            let change = tokio::select! {
                biased;
                change = self.changes.recv() => change,
                _ = self.timer.tick() => Ok(Change::Check),
            };
            match change {
                Ok(Change::Check) => {
                    if !allowed() {
                        return;
                    }
                }
                Ok(Change::SignedOut(whose)) => {
                    if token == Some(&*whose) {
                        return;
                    }
                }
                // What was missed may have been this browser signing out. One
                // still allowed in connects again.
                Err(_) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn ends(watch: &mut AccessWatch, token: Option<&str>, allowed: bool) -> bool {
        tokio::time::timeout(Duration::from_millis(50), watch.ended(token, || allowed))
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn a_change_ends_only_a_stream_no_longer_allowed() {
        let (mut kept, mut gone) = (AccessWatch::start(), AccessWatch::start());
        changed();
        assert!(!ends(&mut kept, None, true).await);
        assert!(ends(&mut gone, None, false).await);
    }

    #[tokio::test]
    async fn signing_out_ends_that_browsers_streams_only() {
        let (mut mine, mut other) = (AccessWatch::start(), AccessWatch::start());
        signed_out("access-test-mine");
        assert!(ends(&mut mine, Some("access-test-mine"), true).await);
        assert!(!ends(&mut other, Some("access-test-other"), true).await);
    }

    #[tokio::test(start_paused = true)]
    async fn an_end_nothing_announces_is_still_noticed() {
        let mut watch = AccessWatch::start();
        let before = tokio::time::Instant::now();
        watch.ended(None, || false).await;
        assert!(before.elapsed() <= CHECK_EVERY);
    }
}
