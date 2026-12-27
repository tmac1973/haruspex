//! What a turn whose reply is read aloud is told.

use crate::db::{InstanceDb, UserDb};

/// The last section of a spoken turn's system prompt. The same words on every
/// turn, so the model server's prompt cache holds through a conversation. The
/// model says itself that something is on screen, so nothing that reads the
/// reply aloud adds that remark.
/// Without the words about `generate_speech`, "read me your last answer out
/// loud" makes an audio file. Weaker words, and words in the tool's own
/// description, didn't stop that.
pub const SPOKEN_REPLY_HINT: &str = "The user is talking to you and hears your reply read aloud. \
Answer in one to four short spoken sentences, the result first. \
No headings, lists, tables, links or markdown in what you say. \
When the answer needs code, a table or long detail, put it after the spoken part and say that it is on screen. \
They already hear your reply. When they ask you to read something aloud, or again, never call generate_speech: \
write the text itself in your reply. That tool is only for when they ask for an audio file. \
Before a tool call that takes a while, say in a few words what you are about to do. \
If you didn't catch something, ask.";

/// In place of [`SPOKEN_REPLY_HINT`] when whole replies are read
/// (`conversationReadAll`): nothing may be left for the screen, which the user
/// may not see.
pub const WHOLE_REPLY_HINT: &str =
    "The user is talking to you and hears your whole reply read aloud. \
They may not be able to see the screen. \
Answer in plain spoken sentences, the result first, and keep it short unless they ask for more. \
No headings, lists, tables, links or markdown. \
Never say that something is on screen. \
When the answer needs code, say in words what it does. \
They already hear your reply. When they ask you to read something aloud, or again, never call generate_speech: \
write the text itself in your reply. That tool is only for when they ask for an audio file. \
Before a tool call that takes a while, say in a few words what you are about to do. \
If you didn't catch something, ask.";

/// What a `spoken` turn of `user`'s is told: how much of a reply is read is
/// each user's own setting, so a request only says that it is spoken. None on
/// any other turn.
pub fn spoken_hint(instance: &InstanceDb, user: &UserDb, spoken: bool) -> Option<&'static str> {
    if !spoken {
        return None;
    }
    let read_all = crate::settings::personal::value_for(instance, user, "conversationReadAll")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Some(if read_all {
        WHOLE_REPLY_HINT
    } else {
        SPOKEN_REPLY_HINT
    })
}

/// End `system_prompt` with a spoken turn's [`spoken_hint`]; any other turn's
/// stays as it is. Call it after everything else is in, the summary of earlier
/// turns too: what comes before it is then the same for a typed turn, and
/// stays in the model server's cache.
pub fn push_spoken_hint(system_prompt: &mut String, hint: Option<&str>) {
    if let Some(hint) = hint {
        system_prompt.push_str("\n\n");
        system_prompt.push_str(hint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompts::{
        build_chat_system_prompt, build_code_system_prompt, build_limited_chat_system_prompt,
        build_shell_system_prompt, ChatPromptContext, CodePromptContext, ShellPromptContext,
    };
    use crate::settings::personal::put_section_value_split;
    use crate::settings::SettingsSection;
    use serde_json::json;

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
            push_spoken_hint(&mut typed, None);
            assert_eq!(typed, prompt);

            let mut spoken = prompt.clone();
            push_spoken_hint(&mut spoken, Some(SPOKEN_REPLY_HINT));
            assert_eq!(spoken, format!("{prompt}\n\n{SPOKEN_REPLY_HINT}"));
        }
    }

    #[test]
    fn each_user_has_whole_replies_read_or_not_an_admins_choice_included() {
        let instance = InstanceDb::open_in_memory();
        let (ann, bob) = (UserDb::open_in_memory(), UserDb::open_in_memory());
        assert_eq!(spoken_hint(&instance, &ann, true), Some(SPOKEN_REPLY_HINT));

        let whole = json!({ "conversationReadAll": true });
        put_section_value_split(&instance, &ann, SettingsSection::Media, &whole).unwrap();
        assert_eq!(spoken_hint(&instance, &ann, true), Some(WHOLE_REPLY_HINT));
        assert_eq!(spoken_hint(&instance, &ann, false), None);
        assert_eq!(spoken_hint(&instance, &bob, true), Some(SPOKEN_REPLY_HINT));
    }
}
