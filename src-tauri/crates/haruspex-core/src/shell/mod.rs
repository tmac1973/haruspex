//! Shell tab turn orchestration, live terminal state notes, nested-session guards,
//! and shell history compaction.

pub mod compaction;
pub mod terminal_note;
pub mod turn;

pub use crate::tools::native::interaction::ShellRunCommandTool;
pub use compaction::{trim_shell_history, SHELL_TRIM_NOTE};
pub use terminal_note::{
    build_shell_terminal_note, detect_nested_session, shell_syntax_hint, ShellTerminalState,
};
pub use turn::{
    shell_allowed_tools, ShellSendTurnRequest, ShellTurnAck, ShellTurnOutcome, ShellTurnService,
};
