//! Tier-aware system prompt builders for Chat, Shell, and Code sessions.

pub mod chat;
pub mod code;
pub mod powershell;
pub mod shell;
pub mod spoken;

pub use chat::{build_chat_system_prompt, build_limited_chat_system_prompt, ChatPromptContext};
pub use code::{build_code_system_prompt, step_limit_line, CodePromptContext, DeployNote, PushBy};
pub use shell::{build_shell_system_prompt, ShellPromptContext};
pub use spoken::{push_spoken_hint, spoken_hint, SPOKEN_REPLY_HINT, WHOLE_REPLY_HINT};

/// The prompt line that names the tool families a deferring turn can load.
pub fn deferred_families_line(families: &[String]) -> Option<String> {
    (!families.is_empty()).then(|| {
        format!(
            "Additional tool families available via `load_tools`: {}. Call `load_tools` to load their schemas and invoke them with `use_tool`.",
            families.join(", ")
        )
    })
}
