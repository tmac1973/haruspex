//! A stage's step bookkeeping: each step's start and finish, a line of
//! progress on the running step, and the cancel check between steps.
//!
//! Ports the parts of `src/lib/agent/jobs/stepMarkers.ts` a stage uses. A
//! stage that fails leaves its step running; the run marks it failed or
//! cancelled (`fail`). The trait lets the stages run under a recording fake
//! in tests; [`PipelineContext`] is the real one.

use super::stage_error::StageError;
use super::stages::SEQUENCE_STAGES;
use crate::jobs::pipelines::PipelineContext;

/// What a stage marks on the run's steps (`StepMarkers`).
pub trait StepMarks: Send + Sync {
    /// Mark `step` running (`start`).
    fn start(&self, step: usize);
    /// Mark `step` succeeded, with its output (`succeed`).
    fn succeed(&self, step: usize, output: &str);
    /// A line of progress on the running `step` (`patchStep(step, { output })`).
    fn status(&self, step: usize, text: &str);
    /// The run was stopped.
    fn cancelled(&self) -> bool;

    /// `Err(Cancelled)` once the run was stopped (`abortIfCancelled`).
    fn abort_if_cancelled(&self) -> Result<(), StageError> {
        if self.cancelled() {
            Err(StageError::Cancelled)
        } else {
            Ok(())
        }
    }
}

impl StepMarks for PipelineContext {
    fn start(&self, step: usize) {
        let title = SEQUENCE_STAGES.get(step).map_or("", |s| s.title);
        self.start_step(step as i64, title);
        self.emit_progress(title);
    }

    fn succeed(&self, step: usize, output: &str) {
        self.finish_step(step as i64, output, None);
    }

    fn status(&self, _step: usize, text: &str) {
        self.emit_progress(text);
    }

    fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! Steps that record what a stage marked.

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    use super::*;
    use crate::sync_util::LockExt;

    /// One step as the stage left it.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Step {
        /// `""`, `running` or `succeeded`.
        pub status: String,
        pub output: String,
    }

    #[derive(Default)]
    pub struct FakeSteps {
        pub steps: Mutex<[Step; 10]>,
        /// Every line of progress, in order.
        pub said: Mutex<Vec<String>>,
        pub stopped: AtomicBool,
    }

    impl FakeSteps {
        pub fn step(&self, step: usize) -> Step {
            self.steps.lock_or_recover()[step].clone()
        }

        pub fn stop(&self) {
            self.stopped.store(true, Ordering::SeqCst);
        }
    }

    impl StepMarks for FakeSteps {
        fn start(&self, step: usize) {
            self.steps.lock_or_recover()[step].status = "running".into();
        }

        fn succeed(&self, step: usize, output: &str) {
            let mut steps = self.steps.lock_or_recover();
            steps[step].status = "succeeded".into();
            steps[step].output = output.into();
        }

        fn status(&self, step: usize, text: &str) {
            self.steps.lock_or_recover()[step].output = text.into();
            self.said.lock_or_recover().push(text.into());
        }

        fn cancelled(&self) -> bool {
            self.stopped.load(Ordering::SeqCst)
        }
    }
}
