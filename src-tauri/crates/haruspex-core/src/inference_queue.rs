//! Process-wide admission control for inference turns.
//!
//! Every chat / shell / job turn POSTs to an inference provider — the single
//! local `llama-server` (one slot) or a remote OpenAI-compatible server. The
//! frontend used to gate this with a per-webview JS semaphore, but that can't
//! coordinate once shells are detached into their own windows — each webview
//! has its own JS context. So the gate lives here, in Rust, shared across every
//! window.
//!
//! Design:
//!   - FIFO, but admission is scoped per *lane* — an opaque provider key the
//!     frontend supplies (e.g. `"local"` for the single llama-server slot, or
//!     `"remote:<baseUrl>"`, or `"remote:<baseUrl>#<model>"` when the server runs
//!     each model as its own instance). Lanes are independent: a turn
//!     in one lane never blocks a turn in another, so local chat/shell keep
//!     running while a job streams against a remote provider.
//!   - Each lane carries a capacity the frontend supplies on every acquire
//!     (last-writer-wins per lane), mirroring the old "re-read setting at
//!     every acquire" semantics. 1 serializes — the local llama-server lane is
//!     1 unless Settings → Inference → Parallel streams raises it to match the
//!     server's `--parallel`. A parallel-capable remote lane uses the slot count the server
//!     advertises, falling back to unbounded only when that count is unknown
//!     (OpenRouter, whose concurrency is not ours to model). Unbounded against
//!     a server with N slots would let request N+1 queue *inside* the server,
//!     where nothing here can see or report it — losing the "waiting" signal
//!     exactly when contention starts.
//!   - Each waiter holds a client-supplied `req_id` (unique per window) so
//!     it can be cancelled while still queued (abort-before-grant) and
//!     heartbeated while held.
//!   - A ticket acquired with `front` (a turn taking its slot back after a
//!     long tool gave it up) goes ahead of its lane's waiting tickets, after
//!     any earlier `front` ones. It never displaces a running ticket.
//!   - A `background` ticket (a Home card's job) gives way to everything
//!     else on its lane. It waits while a foreground or prompt ticket there
//!     is waiting, and it takes a slot only when one more stays free after
//!     it, so the user's next turn starts at once. A turn that gives its slot
//!     back while a long tool runs leaves a reservation (keyed by the
//!     released request id) that counts as a used slot until it takes the
//!     slot back or finishes. On a serialized lane that keeps card jobs out
//!     for a chat or Code turn's whole life; on a parallel one they run
//!     beside it in the room left over. A lane of one with nothing else on
//!     it still admits a background ticket, or it would never run. A running
//!     background ticket is never pre-empted.
//!   - A `prompt` ticket (a camera event being judged) sits between the two:
//!     it waits while a foreground ticket on its lane is running or waiting,
//!     but not for a reservation, and every waiting background ticket on the
//!     lane gives way to it. A judgement is one short call, so it may run in
//!     the gap a long tool leaves rather than wait out the whole turn.
//!   - Fair between users. When a lane has room, the next ticket in is, of
//!     those that may start: a `front` one first; then the one whose user
//!     has the fewest tickets running on the lane; then the one whose user
//!     the lane served longest ago; then the oldest. With one user (the
//!     desktop, a server with no users) that is plain FIFO, and on a shared
//!     server one person's many job turns don't keep everyone else waiting.
//!   - State changes broadcast a full `inference://queue` snapshot to every
//!     window so each can render who is waiting / running.
//!
//! Orphan cleanup is belt-and-suspenders:
//!   - Primary: a window-destroyed listener (in `lib.rs`) calls
//!     `release_window`, dropping every ticket that window owned.
//!   - Backstop: a lease. A ticket whose holder neither releases nor
//!     heartbeats within `LEASE_TTL_MS` is reclaimed by the sweeper. The
//!     frontend heartbeats from acquire until release (covering the waiting
//!     period too), so a legitimately long multi-tool turn is never falsely
//!     reclaimed.

use crate::sync_util::LockExt;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::sync::oneshot;

/// Backstop lease window. Generous: a long turn can sit minutes between
/// the frontend's heartbeats, and we'd rather leak a slot briefly than
/// yank one out from under a running turn.
const LEASE_TTL_MS: u64 = 5 * 60 * 1000;
/// How often the sweeper scans for expired leases.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
/// Event name carrying the full queue snapshot to all windows.
pub const QUEUE_EVENT: &str = "inference://queue";

use crate::time_util::now_ms_u64 as now_ms;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TicketState {
    Waiting,
    Running,
}

impl TicketState {
    fn as_str(self) -> &'static str {
        match self {
            TicketState::Waiting => "waiting",
            TicketState::Running => "running",
        }
    }
}

/// Whether a ticket gives way to the rest of its lane.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Priority {
    #[default]
    Foreground,
    /// Admitted only when its lane has no foreground ticket; a reservation
    /// doesn't hold it. Goes before the lane's background tickets.
    Prompt,
    /// Admitted only when its lane has no waiting foreground or prompt
    /// ticket, and one slot stays free after it (reservations count as used).
    Background,
}

impl Priority {
    pub fn parse(s: Option<&str>) -> Priority {
        match s {
            Some("background") => Priority::Background,
            Some("prompt") => Priority::Prompt,
            _ => Priority::Foreground,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Priority::Foreground => "foreground",
            Priority::Prompt => "prompt",
            Priority::Background => "background",
        }
    }
}

/// How a ticket joins its lane; see `enqueue_with`.
#[derive(Default)]
pub struct Admission {
    /// A turn taking back a slot it gave up while a tool ran.
    pub front: bool,
    pub priority: Priority,
    /// The request id that turn released; its reservation ends now.
    pub replaces: Option<String>,
    /// Whose turn it is, for fairness between a server's users. None is the
    /// instance's own.
    pub user: Option<String>,
}

/// A slot a turn gave back while a long tool ran, held against background
/// tickets until the turn takes it back or ends.
struct Reservation {
    /// The released request id.
    id: String,
    lane: String,
    owner_window: String,
    lease_expires_at: u64,
}

struct Ticket {
    id: String,
    /// Opaque consumer descriptor from the frontend (`"chat"`, `"shell"`,
    /// or `{kind:"job", jobName}`). Rust never interprets it — just echoes
    /// it back in the snapshot.
    consumer: Value,
    /// Opaque admission lane from the frontend (e.g. `"local"` or
    /// `"remote:<baseUrl>"`). Tickets only contend for capacity within their
    /// own lane. Rust never parses it beyond equality.
    lane: String,
    state: TicketState,
    /// Queued ahead of the lane's ordinary waiters; see `enqueue_with`.
    front: bool,
    priority: Priority,
    /// Whose turn it is; see [`Admission::user`].
    user: Option<String>,
    owner_window: String,
    enqueued_at: u64,
    lease_expires_at: u64,
}

/// One entry in the broadcast snapshot. `id`/`enqueuedAt` aren't rendered
/// today but round-trip for completeness and future cross-window UI.
#[derive(Clone, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct TicketDto {
    pub id: String,
    pub lane: String,
    #[ts(type = "unknown")]
    pub consumer: Value,
    #[ts(type = "'waiting' | 'running'")]
    pub state: &'static str,
    #[ts(type = "'foreground' | 'prompt' | 'background'")]
    pub priority: &'static str,
    #[ts(type = "number")]
    pub enqueued_at: u64,
}

impl TicketDto {
    fn of(t: &Ticket) -> TicketDto {
        TicketDto {
            id: t.id.clone(),
            lane: t.lane.clone(),
            consumer: t.consumer.clone(),
            state: t.state.as_str(),
            priority: t.priority.as_str(),
            enqueued_at: t.enqueued_at,
        }
    }
}

#[derive(Default)]
struct Inner {
    /// FIFO order is the vec order. Holds both waiting and running tickets
    /// across every lane.
    tickets: Vec<Ticket>,
    /// Wakeups for waiting tickets, keyed by req_id. Removed on admit /
    /// cancel / release. Dropping a sender (without sending) resolves the
    /// waiter's receiver with an error → acquire reports "cancelled".
    senders: HashMap<String, oneshot::Sender<()>>,
    /// How many turns each lane admits at once. Updated on every acquire
    /// (last-writer-wins per lane), mirroring the old per-acquire settings
    /// read. A lane absent from the map defaults to serialized (capacity 1).
    /// `usize::MAX` means "unbounded" — the backend's concurrency is not
    /// something this app models.
    lane_capacity: HashMap<String, usize>,
    /// Ids cancelled before their acquire arrived. The frontend sends
    /// `inference_cancel` and `inference_acquire` as separate calls, and an
    /// abort right after the acquire can overtake it; without this the late
    /// ticket would wait (and show as queued) with nobody left to want it.
    /// Bounded by [`EARLY_CANCEL_CAP`]: ids are never reused.
    cancelled_early: Vec<String>,
    /// Slots turns gave back while a tool ran; they keep background tickets out.
    reservations: Vec<Reservation>,
    /// When each user was last let in on each lane, by [`Self::clock`]: the
    /// one served longest ago goes next among equals.
    served: HashMap<(String, Option<String>), u64>,
    /// Counts admissions, for [`Self::served`].
    clock: u64,
}

/// How many early cancellations are remembered.
const EARLY_CANCEL_CAP: usize = 64;

impl Inner {
    /// Capacity for a single lane, as last supplied by the frontend. Defaults
    /// to 1 so an unknown lane serializes rather than admitting everyone.
    fn capacity(&self, lane: &str) -> usize {
        self.lane_capacity.get(lane).copied().unwrap_or(1)
    }

    /// Count currently-running tickets per lane.
    fn running_by_lane(&self) -> HashMap<String, usize> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for t in &self.tickets {
            if t.state == TicketState::Running {
                *counts.entry(t.lane.clone()).or_insert(0) += 1;
            }
        }
        counts
    }

    /// Whether a prompt ticket on `lane` must keep waiting: a foreground
    /// ticket there is running or waiting.
    fn lane_busy_for_prompt(&self, lane: &str) -> bool {
        self.tickets
            .iter()
            .any(|t| t.lane == lane && t.priority == Priority::Foreground)
    }

    /// Whether a background ticket on `lane` must keep waiting, given the
    /// `running` count there: a foreground or prompt ticket is waiting, or
    /// taking a slot would not leave one free. A reservation counts as a used
    /// slot. A lane of one needs no spare: there, a background ticket runs
    /// only when nothing else is running or reserved.
    fn lane_busy_for_background(&self, lane: &str, running: usize) -> bool {
        let others_waiting = self.tickets.iter().any(|t| {
            t.lane == lane
                && t.state == TicketState::Waiting
                && matches!(t.priority, Priority::Foreground | Priority::Prompt)
        });
        if others_waiting {
            return true;
        }
        let reserved = self.reservations.iter().filter(|r| r.lane == lane).count();
        let cap = self.capacity(lane);
        let spare = usize::from(cap > 1);
        running
            .saturating_add(reserved)
            .saturating_add(1)
            .saturating_add(spare)
            > cap
    }

    /// Admit waiting tickets one at a time, the fairest first (see
    /// [`Self::pump_once`]), while their lane has capacity, waking each via
    /// its oneshot sender. Lanes are independent: a full local lane never
    /// blocks a waiting remote ticket and vice versa. A background or prompt
    /// ticket is passed over while its lane is busy for it, and looked at
    /// again after each admission, in case the lane still has room.
    fn pump(&mut self) {
        while self.pump_once() {}
    }

    /// Let one ticket in, the fairest of those that may start now (see the
    /// module's notes); whether there was one.
    fn pump_once(&mut self) -> bool {
        let running = self.running_by_lane();
        let next = (0..self.tickets.len())
            .filter(|&i| self.may_start(i, &running))
            .min_by_key(|&i| {
                let t = &self.tickets[i];
                let theirs_running = self
                    .tickets
                    .iter()
                    .filter(|o| {
                        o.state == TicketState::Running && o.lane == t.lane && o.user == t.user
                    })
                    .count();
                let served = self
                    .served
                    .get(&(t.lane.clone(), t.user.clone()))
                    .copied()
                    .unwrap_or(0);
                (!t.front, theirs_running, served, i)
            });
        let Some(i) = next else {
            return false;
        };
        self.clock += 1;
        let t = &mut self.tickets[i];
        t.state = TicketState::Running;
        self.served
            .insert((t.lane.clone(), t.user.clone()), self.clock);
        let id = t.id.clone();
        if let Some(tx) = self.senders.remove(&id) {
            let _ = tx.send(());
        }
        true
    }

    /// Whether waiting ticket `i` may start now, given the `running` count of
    /// each lane: its lane has room, and nothing it gives way to holds it.
    fn may_start(&self, i: usize, running: &HashMap<String, usize>) -> bool {
        let t = &self.tickets[i];
        if t.state != TicketState::Waiting {
            return false;
        }
        let now = running.get(&t.lane).copied().unwrap_or(0);
        if now >= self.capacity(&t.lane) {
            return false;
        }
        match t.priority {
            Priority::Foreground => true,
            Priority::Prompt => !self.lane_busy_for_prompt(&t.lane),
            Priority::Background => !self.lane_busy_for_background(&t.lane, now),
        }
    }

    fn snapshot(&self) -> Vec<TicketDto> {
        self.tickets.iter().map(TicketDto::of).collect()
    }
}

#[derive(Default)]
pub struct InferenceQueue {
    inner: Mutex<Inner>,
}

impl InferenceQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a waiting ticket at the back of the queue; see `enqueue_with`.
    #[cfg(test)]
    fn enqueue(
        &self,
        req_id: String,
        consumer: Value,
        lane: String,
        max_parallel: Option<u32>,
        window_label: String,
    ) -> Result<oneshot::Receiver<()>, String> {
        self.enqueue_with(
            req_id,
            consumer,
            lane,
            max_parallel,
            window_label,
            Admission::default(),
        )
    }

    /// Register a waiting ticket and return its wakeup receiver. The caller
    /// awaits the receiver; `pump` may have admitted it before this returns
    /// (oneshot buffers the value, so the await still resolves immediately).
    ///
    /// A `front` ticket is a turn coming back for a slot it gave up while a
    /// tool ran: it goes before the lane's first ordinary waiter, so turns
    /// coming back keep their own order and all go ahead of new turns. Its
    /// `replaces` names the request it released, whose reservation ends here.
    pub fn enqueue_with(
        &self,
        req_id: String,
        consumer: Value,
        lane: String,
        max_parallel: Option<u32>,
        window_label: String,
        admission: Admission,
    ) -> Result<oneshot::Receiver<()>, String> {
        let Admission {
            front,
            priority,
            replaces,
            user,
        } = admission;
        let mut inner = self.inner.lock_or_recover();
        if inner.tickets.iter().any(|t| t.id == req_id) {
            return Err("duplicate inference request id".into());
        }
        if let Some(pos) = inner.cancelled_early.iter().position(|id| *id == req_id) {
            inner.cancelled_early.remove(pos);
            return Err("inference request cancelled".into());
        }
        let now = now_ms();
        // None means unbounded; a supplied count is floored at 1 so a server
        // reporting 0 slots cannot deadlock the lane.
        inner.lane_capacity.insert(
            lane.clone(),
            max_parallel.map_or(usize::MAX, |n| (n as usize).max(1)),
        );
        if let Some(old) = &replaces {
            inner.reservations.retain(|r| r.id != *old);
        }
        let (tx, rx) = oneshot::channel();
        inner.senders.insert(req_id.clone(), tx);
        let at = if front {
            inner
                .tickets
                .iter()
                .position(|t| t.lane == lane && t.state == TicketState::Waiting && !t.front)
        } else {
            None
        };
        let ticket = Ticket {
            id: req_id,
            consumer,
            lane,
            state: TicketState::Waiting,
            front,
            priority,
            user,
            owner_window: window_label,
            enqueued_at: now,
            lease_expires_at: now + LEASE_TTL_MS,
        };
        match at {
            Some(i) => inner.tickets.insert(i, ticket),
            None => inner.tickets.push(ticket),
        }
        inner.pump();
        Ok(rx)
    }

    /// Cancel a still-waiting ticket (abort-before-grant). No-op once the
    /// ticket is running — that path goes through `release`.
    pub fn cancel(&self, req_id: &str) -> bool {
        {
            let mut inner = self.inner.lock_or_recover();
            if !inner.tickets.iter().any(|t| t.id == req_id) {
                // Not here yet: refuse it when it comes.
                inner.cancelled_early.push(req_id.to_string());
                let excess = inner.cancelled_early.len().saturating_sub(EARLY_CANCEL_CAP);
                inner.cancelled_early.drain(..excess);
                return false;
            }
        }
        self.remove_ticket_where(|t| t.id == req_id && t.state == TicketState::Waiting)
    }

    /// Release a held (or still-waiting) slot and admit the next waiter in the
    /// freed lane; see `release_with`.
    #[cfg(test)]
    fn release(&self, req_id: &str) -> bool {
        self.release_with(req_id, false)
    }

    /// Release a slot. With `reserve`, a turn is giving its slot back while a
    /// tool runs: its lane keeps a reservation under this id against
    /// background tickets. Without it, a reservation under this id ends too,
    /// as when a turn finishes without taking its slot back.
    pub fn release_with(&self, req_id: &str, reserve: bool) -> bool {
        let mut inner = self.inner.lock_or_recover();
        let had_reservation = inner.reservations.iter().any(|r| r.id == req_id);
        inner.reservations.retain(|r| r.id != req_id);
        let removed = match inner.tickets.iter().position(|t| t.id == req_id) {
            Some(pos) => {
                let t = inner.tickets.remove(pos);
                inner.senders.remove(&t.id);
                if reserve {
                    inner.reservations.push(Reservation {
                        id: t.id,
                        lane: t.lane,
                        owner_window: t.owner_window,
                        lease_expires_at: now_ms() + LEASE_TTL_MS,
                    });
                }
                true
            }
            None => false,
        };
        if removed || had_reservation {
            inner.pump();
        }
        removed || had_reservation
    }

    /// A guard that releases `req_id` when it drops, so a caller that panics
    /// or whose task is aborted still frees its slot. Take it right after
    /// `enqueue_with`: it covers the wait for the slot too.
    pub fn hold(&self, req_id: String) -> SlotGuard<'_> {
        SlotGuard {
            queue: self,
            req_id,
        }
    }

    /// Shared removal core for `cancel` / `release`: drop the first ticket
    /// matching `pred` (ids are unique, so there is at most one), drop its
    /// sender (if it was still waiting, its receiver errors → "cancelled"),
    /// and pump the freed lane. Returns whether a ticket was removed.
    fn remove_ticket_where(&self, pred: impl Fn(&Ticket) -> bool) -> bool {
        let mut inner = self.inner.lock_or_recover();
        let pos = inner.tickets.iter().position(pred);
        match pos {
            Some(pos) => {
                let removed = inner.tickets.remove(pos);
                inner.senders.remove(&removed.id);
                inner.pump();
                true
            }
            None => false,
        }
    }

    /// Refresh a ticket's lease, or a reservation's: a turn keeps
    /// heartbeating the id it released while its tool runs. Cheap, no
    /// snapshot/emit (lease isn't part of the broadcast).
    pub fn heartbeat(&self, req_id: &str) {
        let mut inner = self.inner.lock_or_recover();
        let now = now_ms();
        if let Some(t) = inner.tickets.iter_mut().find(|t| t.id == req_id) {
            t.lease_expires_at = now + LEASE_TTL_MS;
        }
        if let Some(r) = inner.reservations.iter_mut().find(|r| r.id == req_id) {
            r.lease_expires_at = now + LEASE_TTL_MS;
        }
    }

    /// Drop every ticket and reservation owned by an opaque owner id (e.g. a
    /// Tauri window label or remote client id). Returns whether anything changed.
    pub fn release_owner(&self, owner_id: &str) -> bool {
        self.reclaim(|owner, _| owner == owner_id)
    }

    /// Backwards-compatible alias for [`Self::release_owner`].
    pub fn release_window(&self, label: &str) -> bool {
        self.release_owner(label)
    }

    /// Reclaim tickets and reservations whose lease has expired as of `now`
    /// (backstop).
    pub fn sweep_expired_at(&self, now: u64) -> bool {
        self.reclaim(|_, lease| lease < now)
    }

    /// Shared removal core: drop every ticket and reservation matching
    /// `pred(owner_window, lease_expires_at)`, then pump each freed lane's
    /// next waiter. Dropping the senders of waiting victims resolves their
    /// receivers with an error.
    fn reclaim(&self, pred: impl Fn(&str, u64) -> bool) -> bool {
        let mut inner = self.inner.lock_or_recover();
        let reservations_before = inner.reservations.len();
        inner
            .reservations
            .retain(|r| !pred(&r.owner_window, r.lease_expires_at));
        let freed_reservation = inner.reservations.len() != reservations_before;
        let victims: Vec<String> = inner
            .tickets
            .iter()
            .filter(|t| pred(&t.owner_window, t.lease_expires_at))
            .map(|t| t.id.clone())
            .collect();
        if victims.is_empty() {
            if freed_reservation {
                inner.pump();
            }
            return freed_reservation;
        }
        inner
            .tickets
            .retain(|t| !pred(&t.owner_window, t.lease_expires_at));
        for id in &victims {
            inner.senders.remove(id);
        }
        inner.pump();
        true
    }

    pub fn snapshot(&self) -> Vec<TicketDto> {
        self.inner.lock_or_recover().snapshot()
    }

    /// DTO for a single (presumably just-admitted) ticket.
    pub fn ticket_dto(&self, req_id: &str) -> Option<TicketDto> {
        let inner = self.inner.lock_or_recover();
        inner
            .tickets
            .iter()
            .find(|t| t.id == req_id)
            .map(TicketDto::of)
    }
}

/// Releases its ticket on drop (see [`InferenceQueue::hold`]). Core has no
/// lease sweeper, so without it a panicked or aborted model call held its
/// slot until the app restarted.
pub struct SlotGuard<'a> {
    queue: &'a InferenceQueue,
    req_id: String,
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        self.queue.release_with(&self.req_id, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn admitted(rx: &mut oneshot::Receiver<()>) -> bool {
        matches!(rx.try_recv(), Ok(()))
    }

    fn cancelled(rx: &mut oneshot::Receiver<()>) -> bool {
        matches!(rx.try_recv(), Err(oneshot::error::TryRecvError::Closed))
    }

    /// Enqueue a serialized ticket on the `"local"` lane — the common case in
    /// these tests. Lane-specific behaviour gets its own helpers inline.
    fn enqueue_local(q: &InferenceQueue, id: &str, consumer: Value) -> oneshot::Receiver<()> {
        q.enqueue(id.into(), consumer, "local".into(), Some(1), "main".into())
            .unwrap()
    }

    /// A turn coming back for its slot after a long tool.
    fn enqueue_local_front(q: &InferenceQueue, id: &str) -> oneshot::Receiver<()> {
        q.enqueue_with(
            id.into(),
            json!("code"),
            "local".into(),
            Some(1),
            "main".into(),
            Admission {
                front: true,
                ..Default::default()
            },
        )
        .unwrap()
    }

    /// `user`'s ticket on a lane of `cap`, joining as `admission` says.
    fn enqueue_as(
        q: &InferenceQueue,
        id: &str,
        user: &str,
        cap: u32,
        admission: Admission,
    ) -> oneshot::Receiver<()> {
        q.enqueue_with(
            id.into(),
            json!("job"),
            "shared".into(),
            Some(cap),
            "core".into(),
            Admission {
                user: Some(user.into()),
                ..admission
            },
        )
        .unwrap()
    }

    /// On a lane of one, users take turns, however many each has waiting.
    #[test]
    fn users_take_turns_on_a_serialized_lane() {
        let q = InferenceQueue::new();
        let mut a1 = enqueue_as(&q, "a1", "ann", 1, Admission::default());
        let mut a2 = enqueue_as(&q, "a2", "ann", 1, Admission::default());
        let mut a3 = enqueue_as(&q, "a3", "ann", 1, Admission::default());
        let mut b1 = enqueue_as(&q, "b1", "bob", 1, Admission::default());
        let mut b2 = enqueue_as(&q, "b2", "bob", 1, Admission::default());
        assert!(admitted(&mut a1));
        q.release("a1");
        assert!(admitted(&mut b1), "Bob's turn, ahead of Ann's earlier ones");
        q.release("b1");
        assert!(admitted(&mut a2));
        q.release("a2");
        assert!(admitted(&mut b2));
        q.release("b2");
        assert!(admitted(&mut a3));
    }

    /// With room for two, the next slot goes to whoever has fewer running.
    #[test]
    fn a_free_slot_goes_to_the_user_with_fewer_running() {
        let q = InferenceQueue::new();
        let mut a1 = enqueue_as(&q, "a1", "ann", 2, Admission::default());
        let mut a2 = enqueue_as(&q, "a2", "ann", 2, Admission::default());
        let mut a3 = enqueue_as(&q, "a3", "ann", 2, Admission::default());
        let mut b1 = enqueue_as(&q, "b1", "bob", 2, Admission::default());
        assert!(admitted(&mut a1) && admitted(&mut a2));
        q.release("a1");
        assert!(admitted(&mut b1), "Ann still has one running");
        assert!(!admitted(&mut a3));
        q.release("a2");
        assert!(admitted(&mut a3));
    }

    /// Fairness never overrides the lane's own order of priority: a turn
    /// taking its slot back still goes first, and one user's background
    /// ticket still gives way to another's waiting foreground one.
    #[test]
    fn fairness_keeps_front_and_priority() {
        let q = InferenceQueue::new();
        let mut a1 = enqueue_as(&q, "a1", "ann", 1, Admission::default());
        let mut b1 = enqueue_as(&q, "b1", "bob", 1, Admission::default());
        let mut back = enqueue_as(
            &q,
            "a-back",
            "ann",
            1,
            Admission {
                front: true,
                ..Default::default()
            },
        );
        assert!(admitted(&mut a1));
        q.release("a1");
        assert!(admitted(&mut back), "Ann's turn takes its slot back");
        q.release("a-back");
        assert!(admitted(&mut b1));

        let q = InferenceQueue::new();
        let mut a1 = enqueue_as(&q, "a1", "ann", 1, Admission::default());
        let mut card = enqueue_as(
            &q,
            "b-card",
            "bob",
            1,
            Admission {
                priority: Priority::Background,
                ..Default::default()
            },
        );
        let mut a2 = enqueue_as(&q, "a2", "ann", 1, Admission::default());
        assert!(admitted(&mut a1));
        q.release("a1");
        assert!(
            admitted(&mut a2),
            "Bob's card job waits for foreground work"
        );
        q.release("a2");
        assert!(admitted(&mut card));
    }

    #[test]
    fn admits_first_caller_immediately() {
        let q = InferenceQueue::new();
        let mut rx = enqueue_local(&q, "w-1", json!("chat"));
        assert!(admitted(&mut rx));
        assert_eq!(q.snapshot().len(), 1);
        assert_eq!(q.snapshot()[0].state, "running");
    }

    #[test]
    fn a_held_slot_is_freed_when_its_holder_panics() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut b = enqueue_local(&q, "b", json!("chat"));
        assert!(admitted(&mut a));
        let held = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _slot = q.hold("a".into());
            panic!("model call panicked");
        }));
        assert!(held.is_err());
        assert!(admitted(&mut b));
        assert_eq!(q.snapshot().len(), 1);
    }

    #[test]
    fn a_waiting_ticket_is_withdrawn_when_its_guard_drops() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut b = enqueue_local(&q, "b", json!("chat"));
        assert!(admitted(&mut a));
        drop(q.hold("b".into()));
        assert!(cancelled(&mut b));
        assert_eq!(q.snapshot().len(), 1);
        drop(q.hold("a".into()));
        assert!(q.snapshot().is_empty());
    }

    #[test]
    fn serializes_second_caller_behind_first() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut b = enqueue_local(&q, "b", json!({"kind":"job","jobName":"Headlines"}));
        assert!(admitted(&mut a));
        assert!(!admitted(&mut b));
        let states: Vec<_> = q.snapshot().iter().map(|t| t.state).collect();
        assert_eq!(states, vec!["running", "waiting"]);

        // Releasing the head admits the next in FIFO order.
        assert!(q.release("a"));
        assert!(admitted(&mut b));
        assert_eq!(
            q.snapshot().iter().map(|t| t.state).collect::<Vec<_>>(),
            vec!["running"]
        );
    }

    #[test]
    fn fifo_admission_order() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut b = enqueue_local(&q, "b", json!("chat"));
        let mut c = enqueue_local(&q, "c", json!("chat"));
        assert!(admitted(&mut a));
        assert!(!admitted(&mut b));
        q.release("a");
        assert!(admitted(&mut b));
        assert!(!admitted(&mut c));
        q.release("b");
        assert!(admitted(&mut c));
    }

    #[test]
    fn a_cancel_that_overtakes_its_acquire_refuses_it() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        assert!(admitted(&mut a));
        // Stop pressed while the acquire for "b" is still on its way.
        assert!(!q.cancel("b"));
        assert!(q
            .enqueue(
                "b".into(),
                json!("code"),
                "local".into(),
                Some(1),
                "main".into()
            )
            .is_err());
        assert_eq!(q.snapshot().len(), 1);
        // Remembered once: an id is never reused, but the slot isn't held.
        assert!(q.release("a"));
        assert!(q.snapshot().is_empty());
    }

    #[test]
    fn cancel_waiting_unblocks_nothing_but_clears_ticket() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut b = enqueue_local(&q, "b", json!("chat"));
        assert!(admitted(&mut a));
        // Cancel the waiting one: its receiver closes, head keeps its slot.
        assert!(q.cancel("b"));
        assert!(cancelled(&mut b));
        assert_eq!(q.snapshot().len(), 1);
        // Cancelling a running ticket is a no-op (use release).
        assert!(!q.cancel("a"));
    }

    #[test]
    fn release_admits_waiter_after_cancelled_sibling() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut b = enqueue_local(&q, "b", json!("chat"));
        let mut c = enqueue_local(&q, "c", json!("chat"));
        assert!(admitted(&mut a));
        q.cancel("b");
        assert!(cancelled(&mut b));
        q.release("a");
        // c was behind b; with b gone it's next.
        assert!(admitted(&mut c));
    }

    #[test]
    fn release_window_drops_all_owned_tickets() {
        let q = InferenceQueue::new();
        let mut a = q
            .enqueue(
                "a".into(),
                json!("shell"),
                "local".into(),
                Some(1),
                "win-2".into(),
            )
            .unwrap();
        let mut b = enqueue_local(&q, "b", json!("chat"));
        assert!(admitted(&mut a));
        assert!(!admitted(&mut b));
        // The window holding the running slot dies.
        assert!(q.release_window("win-2"));
        assert!(cancelled(&mut a));
        // Its slot is freed and the main-window waiter is admitted.
        assert!(admitted(&mut b));
        assert_eq!(q.snapshot().len(), 1);
        assert_eq!(q.snapshot()[0].id, "b");
    }

    #[test]
    fn lease_sweep_reclaims_expired_slot() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut b = enqueue_local(&q, "b", json!("chat"));
        assert!(admitted(&mut a));
        // Far future: every lease is expired.
        let future = now_ms() + LEASE_TTL_MS + 1;
        assert!(q.sweep_expired_at(future));
        // Both reclaimed; receivers close.
        assert!(cancelled(&mut a));
        assert!(cancelled(&mut b));
        assert_eq!(q.snapshot().len(), 0);
    }

    #[test]
    fn heartbeat_prevents_reclaim() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        assert!(admitted(&mut a));
        // Sweep at a time the original lease would cover (just after enqueue).
        // Heartbeat pushes the lease further out, so a sweep at "now" is a no-op.
        q.heartbeat("a");
        assert!(!q.sweep_expired_at(now_ms()));
        assert_eq!(q.snapshot().len(), 1);
    }

    /// A server that advertises N slots must admit exactly N. Unbounded here
    /// would let the extra request queue *inside* the server, where nothing in
    /// the app can see it — so the user loses the "waiting" signal at the exact
    /// moment contention starts.
    #[test]
    fn lane_admits_up_to_its_advertised_slots() {
        let q = InferenceQueue::new();
        let mut tickets: Vec<_> = ["a", "b", "c"]
            .iter()
            .map(|id| {
                q.enqueue(
                    (*id).into(),
                    json!("chat"),
                    "remote:x".into(),
                    Some(2),
                    "main".into(),
                )
                .unwrap()
            })
            .collect();

        assert!(admitted(&mut tickets[0]));
        assert!(admitted(&mut tickets[1]));
        assert!(
            !admitted(&mut tickets[2]),
            "third turn must wait on a two-slot server"
        );

        // Releasing one lets the queued turn through.
        q.release("a");
        assert!(admitted(&mut tickets[2]));
    }

    /// A server reporting zero slots must not deadlock its lane.
    #[test]
    fn zero_slots_is_floored_to_one() {
        let q = InferenceQueue::new();
        let mut a = q
            .enqueue(
                "a".into(),
                json!("chat"),
                "remote:x".into(),
                Some(0),
                "main".into(),
            )
            .unwrap();
        assert!(admitted(&mut a));
    }

    /// No advertised count means unbounded, which is right for a hosted API.
    #[test]
    fn parallel_lane_admits_everyone() {
        let q = InferenceQueue::new();
        let mut a = q
            .enqueue(
                "a".into(),
                json!("chat"),
                "remote:x".into(),
                None,
                "main".into(),
            )
            .unwrap();
        let mut b = q
            .enqueue(
                "b".into(),
                json!("chat"),
                "remote:x".into(),
                None,
                "main".into(),
            )
            .unwrap();
        assert!(admitted(&mut a));
        assert!(admitted(&mut b));
        let states: Vec<_> = q.snapshot().iter().map(|t| t.state).collect();
        assert_eq!(states, vec!["running", "running"]);
    }

    #[test]
    fn duplicate_id_rejected() {
        let q = InferenceQueue::new();
        let _a = enqueue_local(&q, "dup", json!("chat"));
        assert!(q
            .enqueue(
                "dup".into(),
                json!("chat"),
                "local".into(),
                Some(1),
                "main".into()
            )
            .is_err());
    }

    /// The core fix: a turn on one lane never blocks a turn on another, even
    /// when both lanes are serialized (capacity 1). Local chat keeps running
    /// while a job streams against a remote provider.
    #[test]
    fn distinct_lanes_run_concurrently_even_when_serialized() {
        let q = InferenceQueue::new();
        let mut local = enqueue_local(&q, "chat", json!("chat"));
        let mut remote = q
            .enqueue(
                "job".into(),
                json!({"kind":"job","jobName":"Audit"}),
                "remote:https://api.example.com".into(),
                Some(1),
                "main".into(),
            )
            .unwrap();
        // Neither waits on the other despite both lanes being capacity 1.
        assert!(admitted(&mut local));
        assert!(admitted(&mut remote));
        let states: Vec<_> = q.snapshot().iter().map(|t| t.state).collect();
        assert_eq!(states, vec!["running", "running"]);
    }

    /// Capacity is enforced per lane: a second local turn waits behind the
    /// first (one llama-server slot) while an unrelated remote turn runs.
    #[test]
    fn local_lane_serializes_independently_of_remote() {
        let q = InferenceQueue::new();
        let mut local_a = enqueue_local(&q, "chat", json!("chat"));
        let mut local_b = enqueue_local(&q, "shell", json!("shell"));
        let mut remote = q
            .enqueue(
                "job".into(),
                json!("chat"),
                "remote:y".into(),
                Some(1),
                "main".into(),
            )
            .unwrap();
        assert!(admitted(&mut local_a));
        assert!(!admitted(&mut local_b)); // serialized behind local_a
        assert!(admitted(&mut remote)); // different lane — runs anyway
                                        // Freeing the local head admits the waiting local turn.
        q.release("chat");
        assert!(admitted(&mut local_b));
    }

    /// The parallel flag is scoped to its lane: turning it on for the remote
    /// lane lets remote turns share, while the local lane still serializes.
    #[test]
    fn parallel_flag_is_per_lane() {
        let q = InferenceQueue::new();
        let mut remote_a = q
            .enqueue(
                "ra".into(),
                json!("chat"),
                "remote:z".into(),
                None,
                "main".into(),
            )
            .unwrap();
        let mut remote_b = q
            .enqueue(
                "rb".into(),
                json!("chat"),
                "remote:z".into(),
                None,
                "main".into(),
            )
            .unwrap();
        let mut local_a = enqueue_local(&q, "la", json!("chat"));
        let mut local_b = enqueue_local(&q, "lb", json!("chat"));
        // Remote lane is parallel — both run.
        assert!(admitted(&mut remote_a));
        assert!(admitted(&mut remote_b));
        // Local lane is serialized — second waits.
        assert!(admitted(&mut local_a));
        assert!(!admitted(&mut local_b));
    }

    #[test]
    fn front_ticket_goes_ahead_of_waiters() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut b = enqueue_local(&q, "b", json!("chat"));
        let mut c = enqueue_local(&q, "c", json!("chat"));
        let mut d = enqueue_local_front(&q, "d");
        assert!(admitted(&mut a));
        // A full lane: the front ticket waits, and the running one keeps its slot.
        assert!(!admitted(&mut d));
        assert_eq!(q.snapshot()[0].state, "running");
        q.release("a");
        assert!(admitted(&mut d));
        assert!(!admitted(&mut b));
        q.release("d");
        assert!(admitted(&mut b));
        assert!(!admitted(&mut c));
    }

    #[test]
    fn front_tickets_keep_their_own_order() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut b = enqueue_local(&q, "b", json!("chat"));
        let mut d = enqueue_local_front(&q, "d");
        let mut e = enqueue_local_front(&q, "e");
        assert!(admitted(&mut a));
        let ids: Vec<_> = q.snapshot().iter().map(|t| t.id.clone()).collect();
        assert_eq!(ids, vec!["a", "d", "e", "b"]);
        q.release("a");
        assert!(admitted(&mut d));
        q.release("d");
        assert!(admitted(&mut e));
        q.release("e");
        assert!(admitted(&mut b));
    }

    #[test]
    fn front_ticket_stays_in_its_lane() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut b = enqueue_local(&q, "b", json!("chat"));
        let mut r1 = q
            .enqueue(
                "r1".into(),
                json!("chat"),
                "remote:x".into(),
                Some(1),
                "main".into(),
            )
            .unwrap();
        let mut r2 = q
            .enqueue_with(
                "r2".into(),
                json!("code"),
                "remote:x".into(),
                Some(1),
                "main".into(),
                Admission {
                    front: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(admitted(&mut a));
        assert!(admitted(&mut r1));
        assert!(!admitted(&mut r2));
        // The remote turn coming back doesn't move ahead of the local waiter.
        let ids: Vec<_> = q.snapshot().iter().map(|t| t.id.clone()).collect();
        assert_eq!(ids, vec!["a", "b", "r1", "r2"]);
        q.release("a");
        assert!(admitted(&mut b));
        assert!(!admitted(&mut r2));
    }

    #[test]
    fn front_ticket_on_a_free_lane_is_admitted_at_once() {
        let q = InferenceQueue::new();
        let mut d = enqueue_local_front(&q, "d");
        assert!(admitted(&mut d));
    }
    /// A Home card's job on a lane.
    fn enqueue_background(q: &InferenceQueue, id: &str, lane: &str) -> oneshot::Receiver<()> {
        q.enqueue_with(
            id.into(),
            json!({"kind": "job", "jobName": "Important emails"}),
            lane.into(),
            Some(1),
            "main".into(),
            Admission {
                priority: Priority::Background,
                ..Default::default()
            },
        )
        .unwrap()
    }

    /// A turn taking back the slot it released as `old`.
    fn take_back(q: &InferenceQueue, id: &str, old: &str) -> oneshot::Receiver<()> {
        q.enqueue_with(
            id.into(),
            json!("chat"),
            "local".into(),
            Some(1),
            "main".into(),
            Admission {
                front: true,
                replaces: Some(old.into()),
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn background_waits_for_a_running_or_waiting_foreground_ticket() {
        let q = InferenceQueue::new();
        let mut chat = enqueue_local(&q, "chat", json!("chat"));
        let mut job = enqueue_background(&q, "job", "local");
        assert!(admitted(&mut chat));
        assert!(!admitted(&mut job));

        // A foreground turn that arrives after the job still goes first.
        let mut shell = enqueue_local(&q, "shell", json!("shell"));
        q.release("chat");
        assert!(admitted(&mut shell));
        assert!(!admitted(&mut job));

        q.release("shell");
        assert!(admitted(&mut job));
        assert_eq!(q.snapshot()[0].priority, "background");
    }

    /// A ticket on the parallel lane `pool`, which admits `cap` at once
    /// (`None`: unbounded).
    fn enqueue_pool(
        q: &InferenceQueue,
        id: &str,
        cap: Option<u32>,
        priority: Priority,
    ) -> oneshot::Receiver<()> {
        q.enqueue_with(
            id.into(),
            json!("code"),
            "pool".into(),
            cap,
            "main".into(),
            Admission {
                priority,
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn background_runs_beside_a_turn_on_a_parallel_lane_and_leaves_a_slot_free() {
        let q = InferenceQueue::new();
        let mut code = enqueue_pool(&q, "code", Some(4), Priority::Foreground);
        assert!(admitted(&mut code));
        let mut j1 = enqueue_pool(&q, "j1", Some(4), Priority::Background);
        let mut j2 = enqueue_pool(&q, "j2", Some(4), Priority::Background);
        let mut j3 = enqueue_pool(&q, "j3", Some(4), Priority::Background);
        assert!(admitted(&mut j1));
        assert!(admitted(&mut j2));
        // A fourth running ticket would leave no room for the user's next turn.
        assert!(!admitted(&mut j3));

        // The spare slot goes to the user's next turn at once.
        let mut chat = enqueue_pool(&q, "chat", Some(4), Priority::Foreground);
        assert!(admitted(&mut chat));

        q.release("code");
        q.release("chat");
        assert!(admitted(&mut j3));
    }

    #[test]
    fn background_on_a_lane_of_two_waits_for_a_running_turn() {
        let q = InferenceQueue::new();
        let mut code = enqueue_pool(&q, "code", Some(2), Priority::Foreground);
        assert!(admitted(&mut code));
        let mut job = enqueue_pool(&q, "job", Some(2), Priority::Background);
        assert!(!admitted(&mut job));
        q.release("code");
        assert!(admitted(&mut job));
    }

    #[test]
    fn background_keeps_a_slot_free_on_an_idle_parallel_lane() {
        let q = InferenceQueue::new();
        let mut jobs: Vec<_> = (0..4)
            .map(|i| enqueue_pool(&q, &format!("j{i}"), Some(4), Priority::Background))
            .collect();
        let ran: Vec<bool> = jobs.iter_mut().map(admitted).collect();
        assert_eq!(ran, [true, true, true, false]);
    }

    #[test]
    fn background_waits_for_a_waiting_foreground_ticket_on_a_parallel_lane() {
        let q = InferenceQueue::new();
        let mut held: Vec<_> = (0..4)
            .map(|i| enqueue_pool(&q, &format!("f{i}"), Some(4), Priority::Foreground))
            .collect();
        assert!(held.iter_mut().all(admitted));
        let mut job = enqueue_pool(&q, "job", Some(4), Priority::Background);
        let mut late = enqueue_pool(&q, "late", Some(4), Priority::Foreground);

        // The job is ahead in line, but the waiting turn goes first.
        q.release("f0");
        assert!(!admitted(&mut job));
        assert!(admitted(&mut late));
    }

    #[test]
    fn a_reservation_counts_as_a_used_slot_on_a_parallel_lane() {
        let q = InferenceQueue::new();
        let mut code = enqueue_pool(&q, "c1", Some(3), Priority::Foreground);
        assert!(admitted(&mut code));
        // A long tool: the slot is given back, but the turn will want it.
        assert!(q.release_with("c1", true));
        let mut j1 = enqueue_pool(&q, "j1", Some(3), Priority::Background);
        let mut j2 = enqueue_pool(&q, "j2", Some(3), Priority::Background);
        assert!(admitted(&mut j1));
        assert!(!admitted(&mut j2));
    }

    #[test]
    fn background_on_an_unbounded_lane_runs_beside_a_turn() {
        let q = InferenceQueue::new();
        let mut code = enqueue_pool(&q, "code", None, Priority::Foreground);
        assert!(admitted(&mut code));
        let mut job = enqueue_pool(&q, "job", None, Priority::Background);
        assert!(admitted(&mut job));
    }

    #[test]
    fn a_running_background_ticket_is_not_pre_empted() {
        let q = InferenceQueue::new();
        let mut job = enqueue_background(&q, "job", "local");
        assert!(admitted(&mut job));
        let mut chat = enqueue_local(&q, "chat", json!("chat"));
        assert!(!admitted(&mut chat));
        q.release("job");
        assert!(admitted(&mut chat));
    }

    #[test]
    fn background_on_another_lane_is_not_blocked() {
        let q = InferenceQueue::new();
        let mut chat = enqueue_local(&q, "chat", json!("chat"));
        let mut job = enqueue_background(&q, "job", "remote:x");
        assert!(admitted(&mut chat));
        assert!(admitted(&mut job));
    }

    #[test]
    fn a_reservation_holds_background_until_the_turn_takes_its_slot_back_and_ends() {
        let q = InferenceQueue::new();
        let mut chat = enqueue_local(&q, "c1", json!("chat"));
        assert!(admitted(&mut chat));
        let mut job = enqueue_background(&q, "job", "local");

        // A long tool: the turn gives its slot back but keeps the lane.
        assert!(q.release_with("c1", true));
        assert!(!admitted(&mut job));

        // It takes the slot back under a new id; the reservation ends then.
        let mut again = take_back(&q, "c2", "c1");
        assert!(admitted(&mut again));
        assert!(!admitted(&mut job));

        q.release("c2");
        assert!(admitted(&mut job));
    }

    #[test]
    fn a_final_release_of_the_reserved_id_ends_the_reservation() {
        let q = InferenceQueue::new();
        let mut chat = enqueue_local(&q, "c1", json!("chat"));
        assert!(admitted(&mut chat));
        let mut job = enqueue_background(&q, "job", "local");
        q.release_with("c1", true);
        assert!(!admitted(&mut job));

        // The turn ends while its tool was still the last thing it did.
        assert!(q.release("c1"));
        assert!(admitted(&mut job));
    }

    #[test]
    fn a_reservation_ends_with_its_window_and_with_its_lease() {
        let q = InferenceQueue::new();
        let mut chat = enqueue_local(&q, "c1", json!("chat"));
        assert!(admitted(&mut chat));
        let mut job = q
            .enqueue_with(
                "job".into(),
                json!("job"),
                "local".into(),
                Some(1),
                "other-window".into(),
                Admission {
                    priority: Priority::Background,
                    ..Default::default()
                },
            )
            .unwrap();
        q.release_with("c1", true);
        assert!(q.release_window("main"));
        assert!(admitted(&mut job));
        q.release("job");

        let mut chat = enqueue_local(&q, "c3", json!("chat"));
        assert!(admitted(&mut chat));
        let mut job = enqueue_background(&q, "job2", "local");
        q.release_with("c3", true);
        // A heartbeat keeps the reservation past the first lease.
        q.heartbeat("c3");
        assert!(!q.sweep_expired_at(now_ms()));
        assert!(!admitted(&mut job));
        // Past every lease the reservation goes (with the waiting job, whose
        // lease runs out too); a new background ticket then gets the lane.
        assert!(q.sweep_expired_at(now_ms() + LEASE_TTL_MS + 1));
        assert!(cancelled(&mut job));
        let mut next = enqueue_background(&q, "job3", "local");
        assert!(admitted(&mut next));
    }

    #[test]
    fn a_reservation_does_not_hold_foreground_tickets() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("code"));
        assert!(admitted(&mut a));
        q.release_with("a", true);
        let mut chat = enqueue_local(&q, "chat", json!("chat"));
        assert!(admitted(&mut chat));
    }

    /// A camera event being judged.
    fn enqueue_prompt(q: &InferenceQueue, id: &str, lane: &str) -> oneshot::Receiver<()> {
        q.enqueue_with(
            id.into(),
            json!("camera"),
            lane.into(),
            Some(1),
            "main".into(),
            Admission {
                priority: Priority::Prompt,
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn prompt_goes_before_a_background_ticket_queued_earlier() {
        let q = InferenceQueue::new();
        let mut chat = enqueue_local(&q, "chat", json!("chat"));
        let mut job = enqueue_background(&q, "job", "local");
        let mut judge = enqueue_prompt(&q, "judge", "local");
        assert!(admitted(&mut chat));
        assert!(!admitted(&mut job));
        assert!(!admitted(&mut judge));

        q.release("chat");
        assert!(admitted(&mut judge));
        assert!(!admitted(&mut job));
        assert_eq!(q.snapshot()[1].priority, "prompt");

        q.release("judge");
        assert!(admitted(&mut job));
    }

    #[test]
    fn prompt_waits_for_a_running_or_waiting_foreground_ticket() {
        let q = InferenceQueue::new();
        let mut a = enqueue_local(&q, "a", json!("chat"));
        let mut judge = enqueue_prompt(&q, "judge", "local");
        // A foreground turn that arrives after the judgement still goes first.
        let mut b = enqueue_local(&q, "b", json!("shell"));
        assert!(admitted(&mut a));
        assert!(!admitted(&mut judge));
        q.release("a");
        assert!(admitted(&mut b));
        assert!(!admitted(&mut judge));
        q.release("b");
        assert!(admitted(&mut judge));
    }

    #[test]
    fn a_turn_taking_its_slot_back_goes_before_a_waiting_prompt() {
        let q = InferenceQueue::new();
        let mut chat = enqueue_local(&q, "c1", json!("chat"));
        assert!(admitted(&mut chat));
        let mut other = enqueue_local(&q, "other", json!("shell"));
        let mut judge = enqueue_prompt(&q, "judge", "local");
        q.release_with("c1", true);
        assert!(admitted(&mut other));
        let mut again = take_back(&q, "c2", "c1");
        q.release("other");
        assert!(admitted(&mut again));
        assert!(!admitted(&mut judge));
        q.release("c2");
        assert!(admitted(&mut judge));
    }

    #[test]
    fn a_reservation_does_not_hold_a_prompt_ticket() {
        let q = InferenceQueue::new();
        let mut chat = enqueue_local(&q, "c1", json!("code"));
        assert!(admitted(&mut chat));
        let mut job = enqueue_background(&q, "job", "local");
        let mut judge = enqueue_prompt(&q, "judge", "local");
        q.release_with("c1", true);
        assert!(admitted(&mut judge));
        q.release("judge");
        // The reservation still keeps the card job out.
        assert!(!admitted(&mut job));
    }

    #[test]
    fn prompt_on_one_lane_does_not_block_another() {
        let q = InferenceQueue::new();
        let mut chat = enqueue_local(&q, "chat", json!("chat"));
        let mut judge = enqueue_prompt(&q, "judge", "local");
        let mut job = enqueue_background(&q, "job", "remote:x");
        assert!(admitted(&mut chat));
        assert!(!admitted(&mut judge));
        assert!(admitted(&mut job));
    }

    #[test]
    fn a_background_ticket_passed_over_gets_room_left_after_a_prompt() {
        let q = InferenceQueue::new();
        // Three slots: the job is passed over for the waiting judgement, then
        // admitted in the same pump once the judgement runs, with one slot
        // still free after it.
        let mk = |id: &str, priority| {
            q.enqueue_with(
                id.into(),
                json!("x"),
                "local".into(),
                Some(3),
                "main".into(),
                Admission {
                    priority,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let mut chat = mk("chat", Priority::Foreground);
        let mut code = mk("code", Priority::Foreground);
        let mut job = mk("job", Priority::Background);
        let mut judge = mk("judge", Priority::Prompt);
        assert!(admitted(&mut chat));
        assert!(admitted(&mut code));
        assert!(!admitted(&mut job));
        assert!(!admitted(&mut judge));
        q.release("chat");
        assert!(!admitted(&mut job));
        assert!(!admitted(&mut judge));
        q.release("code");
        assert!(admitted(&mut judge));
        assert!(admitted(&mut job));
    }
}
