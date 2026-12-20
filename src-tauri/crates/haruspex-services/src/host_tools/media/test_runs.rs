//! Settings' test pictures and clips that a browser started, so its Stop
//! can end one. The window runs its own tests and stops them itself.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use haruspex_core::inference::CancellationToken;

use crate::sync_util::LockExt;

static RUNNING: LazyLock<Mutex<HashMap<String, (u64, CancellationToken)>>> =
    LazyLock::new(Default::default);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// A test in progress, known by `key` until it's dropped.
pub struct TestRun {
    key: String,
    run: u64,
    token: CancellationToken,
}

impl TestRun {
    /// Start a test under `key`. One already running under it is stopped:
    /// its page started this one instead.
    pub fn start(key: &str) -> Self {
        let run = NEXT.fetch_add(1, Ordering::Relaxed);
        let token = CancellationToken::new();
        let before = RUNNING
            .lock_or_recover()
            .insert(key.to_string(), (run, token.clone()));
        if let Some((_, earlier)) = before {
            earlier.cancel();
        }
        Self {
            key: key.to_string(),
            run,
            token,
        }
    }

    pub fn token(&self) -> &CancellationToken {
        &self.token
    }
}

impl Drop for TestRun {
    fn drop(&mut self) {
        let mut running = RUNNING.lock_or_recover();
        if running
            .get(&self.key)
            .is_some_and(|(run, _)| *run == self.run)
        {
            running.remove(&self.key);
        }
    }
}

/// Stop the test running under `key`. False when none is.
pub fn stop(key: &str) -> bool {
    match RUNNING.lock_or_recover().get(key) {
        Some((_, token)) => {
            token.cancel();
            true
        }
        None => false,
    }
}

/// The key of an image model's test.
pub fn image_key(id: &str) -> String {
    format!("image:{id}")
}

/// The key of a sound model's test.
pub fn sound_key(id: &str) -> String {
    format!("sound:{id}")
}

/// The key of the music test (Settings → Music generation has one server).
pub const MUSIC: &str = "music";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_ends_the_running_test_and_nothing_after_it() {
        let key = "image:test-stop-1";
        let run = TestRun::start(key);
        assert!(stop(key));
        assert!(run.token().is_cancelled());
        drop(run);
        assert!(!stop(key));
    }

    #[test]
    fn a_new_test_stops_the_one_before_and_outlives_its_end() {
        let key = "image:test-stop-2";
        let first = TestRun::start(key);
        let second = TestRun::start(key);
        assert!(first.token().is_cancelled());
        // The first ending doesn't forget the second.
        drop(first);
        assert!(stop(key));
        assert!(second.token().is_cancelled());
    }
}
