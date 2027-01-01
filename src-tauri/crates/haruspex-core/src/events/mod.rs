//! Unified sequenced event bus for `haruspex-core`.
//!
//! Backed by a bounded `tokio::sync::broadcast` channel so both the desktop
//! Tauri bridge and remote/web SSE clients consume the same ordered stream.
//! Lagging subscribers receive a synthetic [`CoreEvent::ResyncRequired`]
//! envelope carrying the bus's latest sequence number.

mod tape;
pub mod types;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::broadcast;

use crate::sync_util::LockExt;

pub use types::{
    ChecklistEntry, CoreEvent, DeployStep, SequencedEvent, StepTask, SubtaskApplyCard, SubtaskCard,
};

/// Default bounded broadcast ring capacity.
pub const DEFAULT_BUS_CAPACITY: usize = 2_048;

/// Shared, cloneable event bus assigning monotonic `seq: u64` numbers.
///
/// A handle may carry a user ([`Self::for_user`]): everything published
/// through it is stamped with that user's id, so work done for a user (their
/// turn, their shell) is theirs without each call site saying so. Every
/// handle shares one stream and one sequence.
#[derive(Clone, Debug)]
pub struct EventBus {
    inner: Arc<EventBusInner>,
    user: Option<Arc<str>>,
}

#[derive(Debug)]
struct EventBusInner {
    tx: broadcast::Sender<SequencedEvent>,
    seq: AtomicU64,
    /// Which run of Haruspex these numbers belong to: they start again at 0
    /// with each.
    run: String,
    /// Held while an event gets its number and goes out, so a tape and the
    /// number it ends at always agree.
    tapes: Mutex<tape::Tapes>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(DEFAULT_BUS_CAPACITY)
    }
}

impl EventBus {
    /// Create a new bus with the given bounded broadcast capacity (clamped to >= 1).
    pub fn new(capacity: usize) -> Self {
        let (tx, _rx) = broadcast::channel(capacity.max(1));
        Self {
            inner: Arc::new(EventBusInner {
                tx,
                seq: AtomicU64::new(0),
                run: uuid::Uuid::new_v4().simple().to_string(),
                tapes: Default::default(),
            }),
            user: None,
        }
    }

    /// This bus, stamping what is published through it with `user_id`
    /// (None: the instance's own, unstamped).
    pub fn for_user(&self, user_id: Option<&str>) -> Self {
        Self {
            inner: self.inner.clone(),
            user: user_id.map(Arc::from),
        }
    }

    /// The user this handle stamps its events with, if any.
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }

    /// Publish an event, returning its assigned 1-based monotonic sequence number.
    pub fn publish(&self, event: CoreEvent) -> u64 {
        let mut tapes = self.inner.tapes.lock_or_recover();
        tapes.record(&event);
        let seq = self.inner.seq.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.inner.tx.send(SequencedEvent {
            seq,
            event,
            user_id: self.user.as_deref().map(str::to_string),
        });
        seq
    }

    /// Keep what turn `turn_id` of `session_id` publishes from now on, until
    /// [`Self::tape_end`].
    pub fn tape_start(&self, session_id: &str, turn_id: &str) {
        let mut tapes = self.inner.tapes.lock_or_recover();
        tapes.start(session_id, turn_id);
    }

    pub fn tape_end(&self, session_id: &str, turn_id: &str) {
        self.inner.tapes.lock_or_recover().end(session_id, turn_id);
    }

    /// What the running turn has published so far, and the number of the last
    /// event it covers: the stream's later ones go on from there.
    pub fn tape(&self, session_id: &str, turn_id: &str) -> Option<(Vec<CoreEvent>, u64)> {
        let tapes = self.inner.tapes.lock_or_recover();
        Some((tapes.of(session_id, turn_id)?, self.last_seq()))
    }

    /// Latest sequence number published so far (0 if nothing has been published).
    pub fn last_seq(&self) -> u64 {
        self.inner.seq.load(Ordering::Acquire)
    }

    /// `seq` as a stream's event id: with the run it was counted in, so an id
    /// from before a restart never passes for one of this run's.
    pub fn event_id(&self, seq: u64) -> String {
        format!("{}-{seq}", self.inner.run)
    }

    /// Subscribe to future events published on this bus.
    pub fn subscribe(&self) -> EventReceiver {
        EventReceiver {
            rx: self.inner.tx.subscribe(),
            bus: self.clone(),
        }
    }
}

/// Subscriber handle that translates broadcast lag into [`CoreEvent::ResyncRequired`].
pub struct EventReceiver {
    rx: broadcast::Receiver<SequencedEvent>,
    bus: EventBus,
}

impl EventReceiver {
    /// Receive the next sequenced event, or `None` if the bus was dropped.
    ///
    /// If this subscriber fell behind the bounded ring buffer, yields a
    /// [`CoreEvent::ResyncRequired`] carrying the bus's latest sequence number
    /// instead of returning an error.
    pub async fn recv(&mut self) -> Option<SequencedEvent> {
        match self.rx.recv().await {
            Ok(ev) => Some(ev),
            Err(broadcast::error::RecvError::Lagged(_)) => {
                let last_seq = self.bus.last_seq();
                Some(SequencedEvent {
                    seq: last_seq,
                    event: CoreEvent::ResyncRequired { last_seq },
                    user_id: None,
                })
            }
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }

    /// Non-blocking poll for tests or sync bridges.
    pub fn try_recv(&mut self) -> Option<SequencedEvent> {
        match self.rx.try_recv() {
            Ok(ev) => Some(ev),
            Err(broadcast::error::TryRecvError::Lagged(_)) => {
                let last_seq = self.bus.last_seq();
                Some(SequencedEvent {
                    seq: last_seq,
                    event: CoreEvent::ResyncRequired { last_seq },
                    user_id: None,
                })
            }
            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed) => {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn assigns_monotonic_sequence_numbers() {
        let bus = EventBus::new(16);
        let mut rx = bus.subscribe();

        let s1 = bus.publish(CoreEvent::SettingsChanged {
            section: "ui".into(),
            by: None,
        });
        let s2 = bus.publish(CoreEvent::SettingsChanged {
            section: "inference".into(),
            by: None,
        });
        assert_eq!(s1, 1);
        assert_eq!(s2, 2);
        assert_eq!(bus.last_seq(), 2);

        let e1 = rx.recv().await.expect("first event");
        let e2 = rx.recv().await.expect("second event");
        assert_eq!(e1.seq, 1);
        assert_eq!(e2.seq, 2);
        assert_eq!(
            e2.event,
            CoreEvent::SettingsChanged {
                section: "inference".into(),
                by: None,
            }
        );
    }

    #[tokio::test]
    async fn a_users_handle_stamps_their_events_on_the_one_stream() {
        let bus = EventBus::new(16);
        let mut rx = bus.subscribe();
        let bobs = bus.for_user(Some("bob"));
        assert_eq!(bobs.user(), Some("bob"));
        bobs.publish(CoreEvent::SettingsChanged {
            section: "a".into(),
            by: None,
        });
        bus.publish(CoreEvent::SettingsChanged {
            section: "b".into(),
            by: None,
        });
        bobs.for_user(None).publish(CoreEvent::SettingsChanged {
            section: "c".into(),
            by: None,
        });

        let got: Vec<_> = (0..3).map(|_| rx.try_recv().unwrap()).collect();
        assert_eq!(
            got.iter()
                .map(|e| (e.seq, e.user_id.as_deref()))
                .collect::<Vec<_>>(),
            [(1, Some("bob")), (2, None), (3, None)]
        );
        // On the wire it's `userId`, and absent when nobody's.
        let wire = serde_json::to_value(&got[0]).unwrap();
        assert_eq!(wire["userId"], "bob");
        assert!(serde_json::to_value(&got[1])
            .unwrap()
            .get("userId")
            .is_none());
    }

    #[tokio::test]
    async fn lagging_subscriber_receives_resync_required() {
        let bus = EventBus::new(2);
        let mut rx = bus.subscribe();

        for i in 0..5 {
            bus.publish(CoreEvent::SettingsChanged {
                section: format!("sec-{i}"),
                by: None,
            });
        }

        let ev = rx.recv().await.expect("resync event");
        assert_eq!(ev.seq, 5);
        assert_eq!(ev.event, CoreEvent::ResyncRequired { last_seq: 5 });
    }
}
