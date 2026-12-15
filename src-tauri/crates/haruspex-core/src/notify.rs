//! Desktop notifications from the core: a job that ran while nobody watched
//! says how it ended. The host shows them (the app through its notification
//! plugin); a core with no host shows none.
//!
//! A host with more than one way to tell someone (the server's log and an
//! email to its admin, say) hands core a [`FanOut`]. A way that costs the
//! reader something per message, such as an email, goes behind [`Batched`],
//! which gathers notices into digests and caps how many go out an hour.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::Instant;

/// Shows a notification. Best effort: one that can't be shown is dropped.
pub trait Notifier: Send + Sync {
    fn notify(&self, title: &str, body: &str);
}

/// Every notice to each of several notifiers, in order.
pub struct FanOut(Vec<Arc<dyn Notifier>>);

impl FanOut {
    pub fn new(notifiers: Vec<Arc<dyn Notifier>>) -> Self {
        FanOut(notifiers)
    }
}

impl Notifier for FanOut {
    fn notify(&self, title: &str, body: &str) {
        for n in &self.0 {
            n.notify(title, body);
        }
    }
}

/// One notice, as a [`Batched`] notifier holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    /// When it came, epoch ms.
    pub at_ms: i64,
}

/// What one send carries: the notices gathered since the last, oldest
/// first, and how many more came that weren't kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Digest {
    pub notices: Vec<Notice>,
    pub dropped: usize,
}

/// Sends a digest: one email, one push. A failure is logged and the digest
/// is not tried again.
#[async_trait::async_trait]
pub trait DigestSender: Send + Sync {
    /// What it is, for the log ("email to a@b.c").
    fn describe(&self) -> String;
    async fn send(&self, digest: Digest) -> Result<(), String>;
}

/// How a [`Batched`] notifier paces its sends.
#[derive(Clone, Copy, Debug)]
pub struct BatchPolicy {
    /// How long it gathers after the first notice before it sends.
    pub window: Duration,
    /// The most sends in any hour. Past it, notices wait for the next free
    /// send and go in it.
    pub per_hour: usize,
    /// The most notices one digest keeps; the rest are counted.
    pub max_held: usize,
}

impl Default for BatchPolicy {
    fn default() -> Self {
        BatchPolicy {
            window: Duration::from_secs(60),
            per_hour: 6,
            max_held: 100,
        }
    }
}

const HOUR: Duration = Duration::from_secs(3600);

/// The most notices waiting to be gathered; past it they are counted, never
/// waited for.
const QUEUE: usize = 256;

/// A notifier that gathers notices into digests and sends them on a
/// background task, so [`Notifier::notify`] never waits on the network.
pub struct Batched {
    tx: mpsc::Sender<Notice>,
    /// Notices the queue had no room for.
    overflow: Arc<AtomicUsize>,
}

impl Batched {
    /// Start the sending task. Needs a Tokio runtime; the task ends when
    /// this is dropped, after sending what it holds.
    pub fn spawn(sender: Arc<dyn DigestSender>, policy: BatchPolicy) -> Self {
        let (tx, rx) = mpsc::channel(QUEUE);
        let overflow = Arc::new(AtomicUsize::new(0));
        tokio::spawn(run(rx, overflow.clone(), sender, policy));
        Batched { tx, overflow }
    }
}

impl Notifier for Batched {
    fn notify(&self, title: &str, body: &str) {
        let notice = Notice {
            title: title.to_string(),
            body: body.to_string(),
            at_ms: crate::time_util::now_ms(),
        };
        if self.tx.try_send(notice).is_err() {
            self.overflow.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// What the sending task holds between sends.
struct Held {
    digest: Digest,
    max: usize,
}

impl Held {
    fn push(&mut self, notice: Notice) {
        if self.digest.notices.len() < self.max {
            self.digest.notices.push(notice);
        } else {
            self.digest.dropped += 1;
        }
    }

    fn is_empty(&self) -> bool {
        self.digest.notices.is_empty() && self.digest.dropped == 0
    }
}

/// Gather into `held` until `deadline`. False once the notifier is gone.
async fn gather(rx: &mut mpsc::Receiver<Notice>, held: &mut Held, deadline: Instant) -> bool {
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => return true,
            n = rx.recv() => match n {
                Some(n) => held.push(n),
                None => return false,
            },
        }
    }
}

async fn run(
    mut rx: mpsc::Receiver<Notice>,
    overflow: Arc<AtomicUsize>,
    sender: Arc<dyn DigestSender>,
    policy: BatchPolicy,
) {
    let mut sent: VecDeque<Instant> = VecDeque::new();
    let mut open = true;
    while open {
        let Some(first) = rx.recv().await else {
            break;
        };
        let mut held = Held {
            digest: Digest::default(),
            max: policy.max_held.max(1),
        };
        held.push(first);
        open = gather(&mut rx, &mut held, Instant::now() + policy.window).await;
        // Past the hourly cap, keep gathering until the oldest send in the
        // last hour is an hour old.
        let now = Instant::now();
        while sent.front().is_some_and(|t| now.duration_since(*t) >= HOUR) {
            sent.pop_front();
        }
        if open && sent.len() >= policy.per_hour.max(1) {
            if let Some(oldest) = sent.front().copied() {
                open = gather(&mut rx, &mut held, oldest + HOUR).await;
                sent.pop_front();
            }
        }
        held.digest.dropped += overflow.swap(0, Ordering::Relaxed);
        if held.is_empty() {
            continue;
        }
        let count = held.digest.notices.len() + held.digest.dropped;
        sent.push_back(Instant::now());
        if let Err(e) = sender.send(held.digest).await {
            log::warn!(
                "[notice] {count} notice(s) not sent by {}: {e}",
                sender.describe()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        sent: Mutex<Vec<(Instant, Digest)>>,
        fail: bool,
    }

    #[async_trait::async_trait]
    impl DigestSender for Fake {
        fn describe(&self) -> String {
            "fake".into()
        }
        async fn send(&self, digest: Digest) -> Result<(), String> {
            self.sent.lock().unwrap().push((Instant::now(), digest));
            if self.fail {
                Err("down".into())
            } else {
                Ok(())
            }
        }
    }

    fn titles(d: &Digest) -> Vec<&str> {
        d.notices.iter().map(|n| n.title.as_str()).collect()
    }

    /// Let the sending task run until it waits on time again.
    async fn settle() {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    struct Seen(Arc<Mutex<Vec<String>>>);

    impl Notifier for Seen {
        fn notify(&self, title: &str, body: &str) {
            self.0.lock().unwrap().push(format!("{title}: {body}"));
        }
    }

    #[test]
    fn fan_out_tells_each_notifier() {
        let (a, b) = (Arc::default(), Arc::default());
        let fan = FanOut::new(vec![
            Arc::new(Seen(Arc::clone(&a))),
            Arc::new(Seen(Arc::clone(&b))),
        ]);
        fan.notify("Job done", "It worked");
        assert_eq!(*a.lock().unwrap(), ["Job done: It worked"]);
        assert_eq!(*b.lock().unwrap(), ["Job done: It worked"]);
    }

    #[tokio::test(start_paused = true)]
    async fn notices_within_the_window_go_in_one_digest() {
        let fake = Arc::new(Fake::default());
        let n = Batched::spawn(fake.clone(), BatchPolicy::default());
        n.notify("one", "a");
        settle().await;
        tokio::time::sleep(Duration::from_secs(30)).await;
        n.notify("two", "b");
        n.notify("three", "c");
        settle().await;
        assert!(
            fake.sent.lock().unwrap().is_empty(),
            "nothing before the window ends"
        );
        tokio::time::sleep(Duration::from_secs(31)).await;
        settle().await;
        let sent = fake.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(titles(&sent[0].1), ["one", "two", "three"]);
        assert_eq!(sent[0].1.notices[1].body, "b");
    }

    #[tokio::test(start_paused = true)]
    async fn a_digest_keeps_at_most_max_held_and_counts_the_rest() {
        let fake = Arc::new(Fake::default());
        let policy = BatchPolicy {
            max_held: 2,
            ..BatchPolicy::default()
        };
        let n = Batched::spawn(fake.clone(), policy);
        for t in ["a", "b", "c", "d"] {
            n.notify(t, "");
        }
        tokio::time::sleep(Duration::from_secs(61)).await;
        settle().await;
        let sent = fake.sent.lock().unwrap();
        assert_eq!(titles(&sent[0].1), ["a", "b"]);
        assert_eq!(sent[0].1.dropped, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn past_the_hourly_cap_notices_wait_for_the_next_free_send() {
        let fake = Arc::new(Fake::default());
        let policy = BatchPolicy {
            per_hour: 2,
            ..BatchPolicy::default()
        };
        let start = Instant::now();
        let n = Batched::spawn(fake.clone(), policy);
        // Two sends, a minute apart: the cap.
        for t in ["first", "second"] {
            n.notify(t, "");
            settle().await;
            tokio::time::sleep(Duration::from_secs(61)).await;
            settle().await;
        }
        assert_eq!(fake.sent.lock().unwrap().len(), 2);
        // A busy queue: notices all through the rest of the hour.
        for i in 0..70 {
            n.notify(&format!("busy {i}"), "");
            settle().await;
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
        settle().await;
        let sent = fake.sent.lock().unwrap();
        // Never more than two in any hour.
        for w in sent.windows(3) {
            assert!(w[2].0.duration_since(w[0].0) >= HOUR);
        }
        // The third went when the first was an hour old, carrying everything
        // that waited.
        let (at, third) = &sent[2];
        let after_first = at.duration_since(sent[0].0);
        assert!(after_first >= HOUR && after_first < HOUR + Duration::from_secs(5));
        assert!(sent[0].0.duration_since(start) >= policy.window);
        assert!(third.notices.len() > 50);
        assert_eq!(third.notices[0].title, "busy 0");
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_send_is_logged_and_the_next_notices_still_go() {
        let fake = Arc::new(Fake {
            fail: true,
            ..Fake::default()
        });
        let n = Batched::spawn(fake.clone(), BatchPolicy::default());
        n.notify("one", "");
        tokio::time::sleep(Duration::from_secs(61)).await;
        settle().await;
        n.notify("two", "");
        tokio::time::sleep(Duration::from_secs(61)).await;
        settle().await;
        let sent = fake.sent.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(titles(&sent[1].1), ["two"]);
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_the_notifier_sends_what_it_held() {
        let fake = Arc::new(Fake::default());
        let n = Batched::spawn(fake.clone(), BatchPolicy::default());
        n.notify("last", "");
        drop(n);
        settle().await;
        assert_eq!(titles(&fake.sent.lock().unwrap()[0].1), ["last"]);
    }

    #[tokio::test(start_paused = true)]
    async fn notify_never_waits_and_counts_what_the_queue_had_no_room_for() {
        let fake = Arc::new(Fake::default());
        let policy = BatchPolicy {
            max_held: 10_000,
            ..BatchPolicy::default()
        };
        let n = Batched::spawn(fake.clone(), policy);
        // Without yielding, the task can't drain the queue.
        for _ in 0..QUEUE + 5 {
            n.notify("x", "");
        }
        tokio::time::sleep(Duration::from_secs(61)).await;
        settle().await;
        let sent = fake.sent.lock().unwrap();
        assert_eq!(sent[0].1.notices.len(), QUEUE);
        assert_eq!(sent[0].1.dropped, 5);
    }
}
