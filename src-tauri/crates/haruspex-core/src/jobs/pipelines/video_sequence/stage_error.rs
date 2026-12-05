//! Why a sequence stage stopped: the user stopped the run, or something it
//! needed failed. The TS throws an `AbortError` for the first and an `Error`
//! for the second.

use crate::jobs::pipelines::CANCELLED;

/// Why a stage stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StageError {
    /// The run was stopped (`isAbortError`). A stage passes this on.
    Cancelled,
    /// Something failed. The message is for the step's output.
    Failed(String),
}

impl std::fmt::Display for StageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str(CANCELLED),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl From<String> for StageError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<StageError> for String {
    fn from(e: StageError) -> Self {
        e.to_string()
    }
}
