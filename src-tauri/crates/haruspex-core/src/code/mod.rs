//! Code tab turns: the turn orchestrator, what a turn's writes go through
//! (the folder's lease and the files kept for Rewind), deterministic
//! compaction, and parallel `delegate` subtasks.

pub mod compaction;
pub mod delegate_3d;
pub mod read_only_command;
pub mod subtasks;
pub mod turn;
pub mod turn_writes;
pub mod write_guard;

pub use compaction::{build_action_lines, should_compact_code, COMPACT_AT, KEEP_RECENT};
pub use delegate_3d::run_check_3d;
pub use subtasks::SubtaskManager;
pub use turn::{
    load_agents_md, CodeSendTurnRequest, CodeTurnAck, CodeTurnOutcome, CodeTurnService,
    AGENTS_MD_MAX_BYTES,
};
pub use turn_writes::{
    CodeFileChange, CodeWriteHost, LocalCodeWriteHost, TurnWriteGuard, TurnWriteGuardOptions,
};
pub use write_guard::CodeWriteGuard;
