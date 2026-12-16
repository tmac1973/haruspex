//! A running tool call's progress line on its step ("Queued (2 ahead)… 8 s"),
//! for a tool that takes long enough for a spinner alone to look stuck.
//!
//! It goes out as a `ToolStep` event with status `progress`: the step stays
//! running, and a client shows `detail` beside it until the step is done.
//! Nothing of it is saved: the finished step's result replaces it.

use std::sync::{Arc, Mutex};

use crate::events::{CoreEvent, EventBus};
use crate::secrets::SecretRedactor;
use crate::sync_util::LockExt;

/// Where a running call reports its progress. Cheap to clone; a clone may be
/// moved into a spawned task, which the task-local scope does not reach.
#[derive(Clone)]
pub struct StepProgress {
    inner: Arc<Inner>,
}

struct Inner {
    bus: EventBus,
    redactor: SecretRedactor,
    session_id: String,
    turn_id: String,
    step_id: String,
    tool_name: String,
    label: String,
    /// The last line sent, so a line said again is not sent again.
    last: Mutex<Option<String>>,
}

impl StepProgress {
    pub fn new(
        bus: EventBus,
        redactor: SecretRedactor,
        session_id: impl Into<String>,
        turn_id: impl Into<String>,
        step_id: impl Into<String>,
        tool_name: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                bus,
                redactor,
                session_id: session_id.into(),
                turn_id: turn_id.into(),
                step_id: step_id.into(),
                tool_name: tool_name.into(),
                label: label.into(),
                last: Mutex::new(None),
            }),
        }
    }

    /// Show `line` on the step. Blank lines and repeats send nothing.
    pub fn report(&self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let line = self.inner.redactor.redact(line);
        {
            let mut last = self.inner.last.lock_or_recover();
            if last.as_deref() == Some(line.as_str()) {
                return;
            }
            *last = Some(line.clone());
        }
        self.inner.bus.publish(CoreEvent::ToolStep {
            session_id: self.inner.session_id.clone(),
            turn_id: self.inner.turn_id.clone(),
            step_id: self.inner.step_id.clone(),
            tool_name: self.inner.tool_name.clone(),
            status: PROGRESS_STATUS.into(),
            label: Some(self.inner.label.clone()),
            detail: Some(line),
            images: None,
            args: None,
            task: None,
        });
    }
}

/// The `ToolStep` status of a progress line.
pub const PROGRESS_STATUS: &str = "progress";

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_line_goes_out_once_as_a_progress_step() {
        let bus = EventBus::default();
        let mut rx = bus.subscribe();
        let p = StepProgress::new(
            bus.clone(),
            SecretRedactor::default(),
            "s",
            "t",
            "call_1",
            "generate_image",
            "draw: a lighthouse",
        );
        p.report("Queued… 1 s");
        p.report("Queued… 1 s");
        p.report("  ");
        p.report("Drawing… 2 s");
        let mut seen = Vec::new();
        while let Some(ev) = rx.try_recv() {
            let ev = ev.event;
            if let CoreEvent::ToolStep {
                status,
                detail,
                step_id,
                label,
                ..
            } = ev
            {
                assert_eq!(status, "progress");
                assert_eq!(step_id, "call_1");
                assert_eq!(label.as_deref(), Some("draw: a lighthouse"));
                seen.push(detail.unwrap());
            }
        }
        assert_eq!(seen, ["Queued… 1 s", "Drawing… 2 s"]);
    }
}
