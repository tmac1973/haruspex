//! Jobs in `haruspex-core`: the runner, the scheduler, and the pipelines of
//! the job types that run with no window open (see [`RUST_OWNED_JOB_TYPES`]).

pub mod chain_coding;
pub mod chain_model;
pub mod notebook_output;
pub mod output;
pub mod pipelines;
pub mod runner;
pub mod scheduler;
pub mod specs;

pub use output::JobRunOutput;
pub use pipelines::{is_rust_owned_job_type, RUST_OWNED_JOB_TYPES};
pub use runner::{recover_orphan_runs, ActiveJobRun, JobRunner};
pub use scheduler::{compute_next_due_at, JobScheduler};
