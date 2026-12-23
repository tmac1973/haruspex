//! When extraction runs: two minutes after a chat's last turn, or at once
//! when the user leaves that chat in the window (`memory_extract_now`).
//!
//! Single-flight: one pass at a time, with the rest queued. Extraction holds
//! an inference slot, and several at once on a one-slot local server would be
//! felt as the app going quiet. A conversation is queued once however often
//! it is asked for: the pass reads whatever is unextracted when it runs.
//!
//! Nothing here is urgent. Every failure resolves to "the turns stay
//! unextracted and the next trigger picks them up", which the watermark makes
//! safe.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::core::HaruspexCore;
use crate::inference::BackendDescriptor;
use crate::memory_pipeline::extraction::extract_memories;
use crate::sync_util::LockExt;

/// How long a chat stays quiet after a turn before it is distilled.
pub const QUIET_DELAY: Duration = Duration::from_secs(120);

/// Resolves the model a pass runs on, when it runs.
pub type DescriptorFn = Arc<dyn Fn() -> BackendDescriptor + Send + Sync>;

/// A conversation, and the server user it belongs to (none on the desktop).
type ConvKey = (Option<String>, String);

#[derive(Default)]
struct State {
    /// Each conversation's pending quiet timer, with the number that tells a
    /// timer it has been replaced.
    timers: HashMap<ConvKey, (u64, CancellationToken)>,
    next_timer: u64,
    queued: VecDeque<ConvKey>,
    running: bool,
    /// Whose pass is running, and what cancels it when they switch memory off.
    current: Option<(Option<String>, CancellationToken)>,
}

struct Inner {
    core: Arc<HaruspexCore>,
    descriptor: DescriptorFn,
    quiet: Mutex<Duration>,
    state: Mutex<State>,
}

#[derive(Clone)]
pub struct MemoryExtractionScheduler {
    inner: Arc<Inner>,
}

impl MemoryExtractionScheduler {
    pub fn new(core: Arc<HaruspexCore>, descriptor: DescriptorFn) -> Self {
        Self {
            inner: Arc::new(Inner {
                core,
                descriptor,
                quiet: Mutex::new(QUIET_DELAY),
                state: Mutex::new(State::default()),
            }),
        }
    }

    /// Change the quiet delay (tests).
    /// Whether memory works for `user_id` now: their Settings → Memory, and
    /// an embedder with its model on disk.
    fn memory_on_for(&self, user_id: Option<&str>) -> bool {
        let core = &self.inner.core;
        core.scopes
            .get(user_id)
            .is_ok_and(|scope| core.active_memory_embedder_for(&scope.db).is_some())
    }

    pub fn set_quiet_delay(&self, delay: Duration) {
        *self.inner.quiet.lock_or_recover() = delay;
    }

    /// A turn ended in `user_id`'s `conversation_id`: (re)start its quiet
    /// timer.
    pub fn note_turn_finished(&self, user_id: Option<&str>, conversation_id: &str) {
        let key: ConvKey = (user_id.map(str::to_string), conversation_id.to_string());
        if !self.memory_on_for(user_id) {
            return;
        }
        let delay = *self.inner.quiet.lock_or_recover();
        let token = CancellationToken::new();
        let id = {
            let mut state = self.inner.state.lock_or_recover();
            state.next_timer += 1;
            let id = state.next_timer;
            if let Some((_, old)) = state.timers.insert(key.clone(), (id, token.clone())) {
                old.cancel();
            }
            id
        };
        let this = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = token.cancelled() => {}
                _ = tokio::time::sleep(delay) => {
                    let mine = {
                        let mut state = this.inner.state.lock_or_recover();
                        let mine = state.timers.get(&key).is_some_and(|(t, _)| *t == id);
                        if mine {
                            state.timers.remove(&key);
                        }
                        mine
                    };
                    if mine {
                        this.enqueue(key);
                    }
                }
            }
        });
    }

    /// The user left their `conversation_id`: distil it now rather than
    /// after the quiet delay.
    pub fn extract_now(&self, user_id: Option<&str>, conversation_id: &str) {
        if !self.memory_on_for(user_id) {
            return;
        }
        let key: ConvKey = (user_id.map(str::to_string), conversation_id.to_string());
        if let Some((_, timer)) = self.inner.state.lock_or_recover().timers.remove(&key) {
            timer.cancel();
        }
        self.enqueue(key);
    }

    /// Stop everything pending for `user_id`, and the pass that is running if
    /// it is theirs. Called when they switch memory off, so nothing runs
    /// afterwards and records from a chat they have since decided should not
    /// be remembered. Other users' passes go on.
    pub fn cancel_for(&self, user_id: Option<&str>) {
        let mut state = self.inner.state.lock_or_recover();
        state.timers.retain(|(owner, _), (_, timer)| {
            let theirs = owner.as_deref() == user_id;
            if theirs {
                timer.cancel();
            }
            !theirs
        });
        state
            .queued
            .retain(|(owner, _)| owner.as_deref() != user_id);
        if let Some((_, current)) = state
            .current
            .take_if(|(owner, _)| owner.as_deref() == user_id)
        {
            current.cancel();
        }
    }

    /// No pass is running, queued or waiting on a timer.
    pub fn is_idle(&self) -> bool {
        let state = self.inner.state.lock_or_recover();
        !state.running && state.queued.is_empty() && state.timers.is_empty()
    }

    fn enqueue(&self, key: ConvKey) {
        let start = {
            let mut state = self.inner.state.lock_or_recover();
            if !state.queued.contains(&key) {
                state.queued.push_back(key);
            }
            !std::mem::replace(&mut state.running, true)
        };
        if start {
            let this = self.clone();
            tokio::spawn(async move { this.drain().await });
        }
    }

    async fn drain(self) {
        loop {
            let (next, cancel) = {
                let mut state = self.inner.state.lock_or_recover();
                // Memory can be switched off midway through a backlog: each
                // conversation's extraction checks its user's switch again
                // and stores nothing once it is off.
                let Some(next) = state.queued.pop_front() else {
                    state.running = false;
                    state.current = None;
                    return;
                };
                let cancel = CancellationToken::new();
                state.current = Some((next.0.clone(), cancel.clone()));
                (next, cancel)
            };
            let descriptor = (self.inner.descriptor)();
            let (user_id, conversation_id) = next;
            let result = extract_memories(
                &self.inner.core,
                descriptor,
                user_id.as_deref(),
                &conversation_id,
                cancel,
            )
            .await;
            if let Some(why) = result.skipped {
                log::debug!("memory extraction skipped: {why:?}");
            }
        }
    }
}
