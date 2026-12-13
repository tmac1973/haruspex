//! A slow host tool's progress line on its step, as the window's tools show
//! theirs: "Queued (2 ahead)… 8 s", then "Drawing… 31 s".
//!
//! [`ticking`] runs the work and, once a second, puts what it is doing and
//! how long it has taken on the model turn's step. Whatever runs inside it
//! (a ComfyUI poll loop) may say what it is doing now with [`set_phase`].
//! Outside a model turn's tool call (a job, a background task) both do
//! nothing.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use haruspex_core::agent::iteration::current_step_progress;
use haruspex_core::agent::step_progress::StepProgress;

tokio::task_local! {
    static PHASE: Arc<Mutex<String>>;
}

/// How often the line moves.
const TICK: Duration = Duration::from_secs(1);

/// Stops the ticker when the work ends, or is dropped with a stopped turn.
struct Ticker(tokio::task::JoinHandle<()>);

impl Drop for Ticker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The line for `what` after `seconds`.
fn line(what: &str, seconds: u64) -> String {
    format!("{what}… {seconds} s")
}

/// Run `work`, showing "`first`… N s" on the calling step every second
/// until it ends, or what [`set_phase`] said last in place of `first`.
pub async fn ticking<F: Future>(first: &str, work: F) -> F::Output {
    match current_step_progress() {
        Some(progress) => ticking_on(progress, first, TICK, work).await,
        None => work.await,
    }
}

async fn ticking_on<F: Future>(
    progress: StepProgress,
    first: &str,
    every: Duration,
    work: F,
) -> F::Output {
    let phase = Arc::new(Mutex::new(first.to_string()));
    let shown = phase.clone();
    let started = Instant::now();
    let _ticker = Ticker(tokio::spawn(async move {
        let mut tick = tokio::time::interval(every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let what = shown.lock().unwrap_or_else(|e| e.into_inner()).clone();
            progress.report(&line(&what, started.elapsed().as_secs()));
        }
    }));
    PHASE.scope(phase, work).await
}

/// Whether a step shows what this work is doing: worth asking a server
/// how far along it is only then.
pub fn watched() -> bool {
    PHASE.try_with(|_| ()).is_ok()
}

/// Say what the work inside [`ticking`] is doing now ("Queued (2 ahead)",
/// "Drawing"). Nothing outside it.
pub fn set_phase(what: &str) {
    let _ = PHASE.try_with(|phase| {
        *phase.lock().unwrap_or_else(|e| e.into_inner()) = what.to_string();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::events::{CoreEvent, EventBus};
    use haruspex_core::secrets::SecretRedactor;

    fn details(rx: &mut haruspex_core::events::EventReceiver) -> Vec<String> {
        let mut seen = Vec::new();
        while let Some(ev) = rx.try_recv() {
            if let CoreEvent::ToolStep { status, detail, .. } = ev.event {
                assert_eq!(status, "progress");
                seen.push(detail.unwrap_or_default());
            }
        }
        seen
    }

    #[tokio::test]
    async fn the_line_follows_the_phase_and_stops_with_the_work() {
        let bus = EventBus::default();
        let mut rx = bus.subscribe();
        let progress = StepProgress::new(
            bus.clone(),
            SecretRedactor::default(),
            "s",
            "t",
            "call_1",
            "generate_image",
            "draw: a lighthouse",
        );
        let every = Duration::from_millis(20);
        let out = ticking_on(progress, "Drawing", every, async {
            assert!(watched());
            set_phase("Queued (2 ahead)");
            tokio::time::sleep(every * 3).await;
            set_phase("Drawing");
            tokio::time::sleep(every * 3).await;
            7
        })
        .await;
        assert_eq!(out, 7);
        let seen = details(&mut rx);
        assert!(
            seen.iter().any(|l| l.starts_with("Queued (2 ahead)… ")),
            "{seen:?}"
        );
        assert!(seen.last().unwrap().starts_with("Drawing… "), "{seen:?}");

        // Nothing more once the work has ended.
        tokio::time::sleep(every * 3).await;
        assert!(details(&mut rx).is_empty());
    }

    #[tokio::test]
    async fn outside_a_tool_call_the_work_just_runs() {
        assert!(!watched());
        set_phase("Queued");
        assert_eq!(ticking("Drawing", async { 3 }).await, 3);
    }
}
