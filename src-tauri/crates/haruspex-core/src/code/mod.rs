//! Code tab turns: the turn orchestrator, what a turn's writes go through
//! (the folder's lease and the files kept for Rewind), deterministic
//! compaction, and parallel `delegate` subtasks.

pub mod compaction;
pub mod delegate_3d;
pub mod live;
pub mod notice;
pub mod notice_prompts;
pub mod session_title;
pub mod subtask_write;
pub mod subtasks;
pub mod turn;

pub use compaction::{build_action_lines, should_compact_code, COMPACT_AT, KEEP_RECENT};
pub use live::CodeTurnLive;
pub use notice::{unattended_policy, NoticeEnd};
pub use subtasks::SubtaskManager;
pub use turn::{
    load_agents_md, CodeSendTurnRequest, CodeTurnAck, CodeTurnOutcome, CodeTurnService,
    AGENTS_MD_MAX_BYTES,
};
// What a turn's writes go through lives in `crate::code_writes`, below the
// agent loop that asks it. These names stay here for the Code tab's callers.
pub use crate::code_writes::{
    read_only_command, turn_writes, write_guard, CodeFileChange, CodeWriteGuard, CodeWriteHost,
    LocalCodeWriteHost, TurnWriteGuard, TurnWriteGuardOptions,
};
