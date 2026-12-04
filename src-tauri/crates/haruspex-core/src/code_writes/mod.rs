//! What a turn's writes go through: the lease on its folder (one writer at a
//! time) and the record of the files it changed, kept for Rewind.
//!
//! A module of its own, below `agent` and `core`: the agent loop asks it
//! before a tool writes, and the core holds the host's implementation. The
//! Code tab's turns (`crate::code`) are one user of it.

pub mod read_only_command;
pub mod turn_writes;
pub mod write_guard;

pub use turn_writes::{
    CodeFileChange, CodeWriteHost, LocalCodeWriteHost, TurnWriteGuard, TurnWriteGuardOptions,
};
pub use write_guard::CodeWriteGuard;
