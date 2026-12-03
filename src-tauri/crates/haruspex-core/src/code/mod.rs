//! Code tab turn orchestrator, per-folder `CodeWriteGuard`, deterministic
//! compaction, parallel `delegate` subtasks, and `delegate_3d` / `check_3d`.

pub mod compaction;
pub mod delegate_3d;
pub mod subtasks;
pub mod turn;
pub mod write_guard;

pub use compaction::{build_action_lines, should_compact_code, COMPACT_AT, KEEP_RECENT};
pub use delegate_3d::run_check_3d;
pub use subtasks::SubtaskManager;
pub use turn::{
    load_agents_md, CodeSendTurnRequest, CodeTurnAck, CodeTurnService, AGENTS_MD_MAX_BYTES,
};
pub use write_guard::CodeWriteGuard;
