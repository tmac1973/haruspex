//! A notebook's own chat (the Notebooks tab's side panel): what its turns are
//! told about the notebook, the folder they work in, and their step limit.
//!
//! The folder is the one the user picked for the notebook's chat (kept in
//! Settings as `notebooks.folders`, since a path belongs to this computer,
//! not to the notebook), otherwise the notebook's scratch folder, so the file
//! tools always have somewhere to write and a deck can become an attachment
//! card.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::db::notebooks::NotebookDetail;
use crate::settings::step_limit::{clamp_step_limit, step_limit_from, StepLimitSetting};
use crate::settings::SettingsSection;
use crate::tools::native::notebooks::{notebook_outline, NOTEBOOK_NOTES};

/// How much of the notebook's outline goes in each turn's prompt.
pub const OUTLINE_CHARS: usize = 4000;

/// Settings → Notebooks → Max steps. Kept under the `notebooks` object of the
/// UI section, so read with [`step_limit_from`] on that object.
pub const NOTEBOOK_STEP_LIMIT: StepLimitSetting = StepLimitSetting {
    section: SettingsSection::Ui,
    enabled_key: "chatMaxIterationsEnabled",
    enabled_default: true,
    value_key: "chatMaxIterations",
    value_default: 25,
};

const ATTACH_NOTE: &str = "When the user attaches a document, its text is in their message; when you use it, also keep the file in the notebook with notebook_add_card (kind attachment, file set to the hash shown).";
const SCRATCH_NOTE: &str = "The working folder is this notebook's scratch folder; the user doesn't see it. When you make a file for the user (a deck, a document, a spreadsheet), write it there, then add it to the notebook with notebook_add_card (kind attachment, path set to the file).";
const PICKED_NOTE: &str = "The working folder is one the user picked for this notebook's chat. Files you make stay there; add one to the notebook with notebook_add_card (kind attachment, path) when the user wants it kept with the notes.";

/// The folder a notebook's chat turn works in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotebookFolder {
    /// One the user picked for the notebook's chat.
    Picked,
    /// The notebook's scratch folder.
    Scratch,
    /// None: a core with no scratch root, and no folder picked.
    None,
}

/// The text each turn's system prompt gets: which notebook, what's in it now,
/// and how to work in it.
pub fn notebook_context(detail: &NotebookDetail, folder: NotebookFolder) -> String {
    let nb = &detail.notebook;
    let mut outline = notebook_outline(detail);
    if outline.chars().count() > OUTLINE_CHARS {
        outline = outline.chars().take(OUTLINE_CHARS).collect();
        outline.push_str("\n…(more: use notebook_read)");
    }
    let mut parts = vec![
        format!(
            "You are working in the user's notebook \"{}\" (id {}) in the Notebooks tab. \"This notebook\", \"my notes\" and \"here\" mean it. Its cards as they are now:",
            nb.title, nb.id
        ),
        outline,
        NOTEBOOK_NOTES.to_string(),
        ATTACH_NOTE.to_string(),
    ];
    match folder {
        NotebookFolder::Picked => parts.push(PICKED_NOTE.to_string()),
        NotebookFolder::Scratch => parts.push(SCRATCH_NOTE.to_string()),
        NotebookFolder::None => {}
    }
    parts.join("\n\n")
}

/// What Settings says about a notebook's chat: the folder the user picked for
/// it, and its step limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotebookChatSettings {
    pub picked_folder: Option<String>,
    /// `None`: no limit (the switch is off).
    pub step_limit: Option<u32>,
    /// The limit's value, kept even while the switch is off.
    pub steps: u32,
}

/// Read [`NotebookChatSettings`] for `notebook_id` from the UI section's JSON.
pub fn notebook_chat_settings(ui: Option<&Value>, notebook_id: &str) -> NotebookChatSettings {
    let notebooks = ui.and_then(|v| v.get("notebooks"));
    let picked_folder = notebooks
        .and_then(|n| n.get("folders"))
        .and_then(|f| f.get(notebook_id))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from);
    let steps = notebooks
        .and_then(|n| n.get(NOTEBOOK_STEP_LIMIT.value_key))
        .and_then(Value::as_u64)
        .map_or(NOTEBOOK_STEP_LIMIT.value_default, |n| {
            clamp_step_limit(n.min(u64::from(u32::MAX)) as u32)
        });
    NotebookChatSettings {
        picked_folder,
        step_limit: step_limit_from(notebooks, NOTEBOOK_STEP_LIMIT),
        steps,
    }
}

impl NotebookChatSettings {
    /// The turn's limit. A turn from a browser always has one: nobody at the
    /// computer can stop a runaway turn, so the switch being off still
    /// leaves the value.
    pub fn limit_for(&self, remote: bool) -> Option<u32> {
        match self.step_limit {
            Some(n) => Some(n),
            None if remote => Some(self.steps),
            None => None,
        }
    }
}

/// A notebook id as notebooks are made with: short, lowercase hex. The
/// path-traversal guard: nothing else is ever joined to the scratch root.
pub fn is_valid_notebook_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The scratch folder for notebook `id` under `root`, made if it is not there yet.
pub fn notebook_work_dir(root: &Path, id: &str) -> Result<PathBuf, String> {
    if !is_valid_notebook_id(id) {
        return Err(format!("{id} is not a notebook id."));
    }
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::notebooks::{NotebookCard, NotebookSummary};
    use serde_json::json;

    fn detail(cards: Vec<NotebookCard>) -> NotebookDetail {
        NotebookDetail {
            notebook: NotebookSummary {
                id: "ab12".into(),
                title: "Speakers".into(),
                pinned: false,
                tags: vec![],
                card_count: cards.len() as i64,
                created_at: 0,
                updated_at: 0,
                deleted_at: None,
                links_checked_at: None,
            },
            cards,
        }
    }

    fn note(body: String) -> NotebookCard {
        NotebookCard {
            id: "c1".into(),
            notebook_id: "ab12".into(),
            position: 1.0,
            kind: "text".into(),
            title: "Notes".into(),
            body,
            meta: "{}".into(),
            version: 1,
            source: "{}".into(),
            created_at: 0,
            updated_at: 0,
            deleted_at: None,
            row_count: 0,
            rows: vec![],
        }
    }

    #[test]
    fn the_context_names_the_notebook_and_its_folder() {
        let text = notebook_context(&detail(vec![]), NotebookFolder::Scratch);
        assert!(text.starts_with("You are working in the user's notebook \"Speakers\" (id ab12)"));
        assert!(text.contains("(no cards yet)"));
        assert!(text.contains(NOTEBOOK_NOTES));
        assert!(text.contains(SCRATCH_NOTE));
        assert!(!text.contains(PICKED_NOTE));
        assert!(notebook_context(&detail(vec![]), NotebookFolder::Picked).contains(PICKED_NOTE));
        let none = notebook_context(&detail(vec![]), NotebookFolder::None);
        assert!(!none.contains(SCRATCH_NOTE) && !none.contains(PICKED_NOTE));
    }

    #[test]
    fn a_long_outline_is_cut_and_says_where_the_rest_is() {
        let cards = (0..200)
            .map(|i| {
                let mut card = note(format!("line {i} ").repeat(20));
                card.id = format!("c{i}");
                card
            })
            .collect();
        let text = notebook_context(&detail(cards), NotebookFolder::Scratch);
        assert!(text.contains("…(more: use notebook_read)"));
        assert!(text.chars().count() < OUTLINE_CHARS + 2000);
    }

    #[test]
    fn settings_give_the_picked_folder_and_the_limit() {
        let ui = json!({ "notebooks": {
            "folders": { "ab12": "/home/me/talk", "cd34": "" },
            "chatMaxIterations": 12,
            "chatMaxIterationsEnabled": true
        }});
        let s = notebook_chat_settings(Some(&ui), "ab12");
        assert_eq!(s.picked_folder.as_deref(), Some("/home/me/talk"));
        assert_eq!(s.limit_for(false), Some(12));
        assert_eq!(
            notebook_chat_settings(Some(&ui), "cd34").picked_folder,
            None
        );
    }

    #[test]
    fn with_the_limit_off_only_a_browser_turn_has_one() {
        let ui =
            json!({ "notebooks": { "chatMaxIterations": 30, "chatMaxIterationsEnabled": false }});
        let s = notebook_chat_settings(Some(&ui), "ab12");
        assert_eq!(s.limit_for(false), None);
        assert_eq!(s.limit_for(true), Some(30));
    }

    #[test]
    fn with_nothing_saved_the_limit_is_on_at_25() {
        let s = notebook_chat_settings(None, "ab12");
        assert_eq!(s.picked_folder, None);
        assert_eq!(s.limit_for(false), Some(25));
    }

    #[test]
    fn only_a_notebook_id_is_joined_to_the_scratch_root() {
        let root = std::env::temp_dir().join(format!("hx-nb-work-{}", uuid::Uuid::new_v4()));
        let dir = notebook_work_dir(&root, "ab12").unwrap();
        assert!(dir.is_dir());
        assert_eq!(dir, root.join("ab12"));
        for bad in ["", "..", "../x", "a/b", "/etc", "zz", &"a".repeat(33)] {
            assert!(notebook_work_dir(&root, bad).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
