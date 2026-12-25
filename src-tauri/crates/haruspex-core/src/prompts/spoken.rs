//! What a turn whose reply is read aloud is told.

/// The last section of a spoken turn's system prompt. The same words on every
/// turn, so the model server's prompt cache holds through a conversation. The
/// model says itself that something is on screen, so nothing that reads the
/// reply aloud adds that remark.
pub const SPOKEN_REPLY_HINT: &str = "The user is talking to you and hears your reply read aloud. \
Answer in one to four short spoken sentences, the result first. \
No headings, lists, tables, links or markdown in what you say. \
When the answer needs code, a table or long detail, put it after the spoken part and say that it is on screen. \
Before a tool call that takes a while, say in a few words what you are about to do. \
If you didn't catch something, ask.";

/// End `system_prompt` with [`SPOKEN_REPLY_HINT`] on a `spoken` turn; any
/// other turn's stays as it is. Call it after everything else is in, the
/// summary of earlier turns too: what comes before it is then the same for a
/// typed turn, and stays in the model server's cache.
pub fn push_spoken_hint(system_prompt: &mut String, spoken: bool) {
    if spoken {
        system_prompt.push_str("\n\n");
        system_prompt.push_str(SPOKEN_REPLY_HINT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompts::{
        build_chat_system_prompt, build_code_system_prompt, build_limited_chat_system_prompt,
        build_shell_system_prompt, ChatPromptContext, CodePromptContext, ShellPromptContext,
    };

    #[test]
    fn it_ends_a_spoken_turns_prompt_and_leaves_any_other_alone() {
        let chat = ChatPromptContext {
            custom_instructions: Some("Answer in French.".into()),
            ..Default::default()
        };
        for prompt in [
            build_chat_system_prompt(&chat),
            build_limited_chat_system_prompt(&chat, &["web_search".to_string()]),
            build_shell_system_prompt(&ShellPromptContext::default()),
            build_code_system_prompt(&CodePromptContext::default()),
        ] {
            let mut typed = prompt.clone();
            push_spoken_hint(&mut typed, false);
            assert_eq!(typed, prompt);

            let mut spoken = prompt.clone();
            push_spoken_hint(&mut spoken, true);
            assert_eq!(spoken, format!("{prompt}\n\n{SPOKEN_REPLY_HINT}"));
        }
    }
}
