//! Lean mode (Settings → General → Lean mode): Chat and research only, for a
//! model of 9B or smaller or a machine without a fast GPU, where every schema
//! costs prompt time and context room and a long list makes the model pick
//! badly.
//!
//! A Chat turn with its user at it gets the tools listed here and no others,
//! so it has no `load_tools` to reach more with. A guest's turn is held to its
//! own list, and a research job keeps its tools.

use serde_json::Value;

use crate::db::{InstanceDb, UserDb};
use crate::settings::{get_section_value, personal, section_for_app_key};
use crate::tools::settings_gates::{enabled_entries, families_switched_off};
use crate::tools::turn_skills::{LOAD_SKILL, READ_SKILL_FILE};

/// What a lean Chat turn may use, by name. A tool not listed is out, so a new
/// tool stays out of lean mode until someone adds it here on purpose. The
/// skill tools aren't listed: the turn's skills decide on those
/// (`TurnSkills::has_tool`).
///
/// The window holds the tools it hosts to the same two lists
/// (`src/lib/agent/tools/_leanProfile.ts`); `check-constants.mjs` compares
/// them.
const LEAN_CHAT_TOOLS: &[&str] = &[
    "web_search",
    "fetch_url",
    "research_url",
    "image_search",
    "haruspex_docs",
    "remember_this",
    "fs_list_dir",
    "fs_read_text",
    "fs_read_pdf",
    "fs_read_pdf_pages",
    "fs_read_docx",
    "fs_read_xlsx",
    "fs_read_image",
];

/// What Lean + files adds, so research can end in a note or a report. Slides
/// and spreadsheets stay out: their nested schemas cost more than the rest of
/// the lean list together.
const LEAN_WRITE_TOOLS: &[&str] = &["fs_write_text", "fs_write_document"];

/// Lean mode, when it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeanMode {
    /// Lean + files.
    pub file_writes: bool,
}

fn flag(db: &InstanceDb, key: &str) -> bool {
    get_section_value(db, section_for_app_key(key))
        .ok()
        .flatten()
        .and_then(|section| section.get(key).and_then(Value::as_bool))
        .unwrap_or(false)
}

impl LeanMode {
    /// As Settings has it now; `None` while it is off.
    pub fn of(db: &InstanceDb) -> Option<Self> {
        flag(db, "leanMode").then(|| Self {
            file_writes: flag(db, "leanFileWrites"),
        })
    }

    /// Whether a lean Chat turn may use `tool`.
    pub fn offers(self, tool: &str) -> bool {
        matches!(tool, LOAD_SKILL | READ_SKILL_FILE)
            || LEAN_CHAT_TOOLS.contains(&tool)
            || (self.file_writes && LEAN_WRITE_TOOLS.contains(&tool))
    }

    /// The lean section of the turn's system prompt. The guide and the skills
    /// describe the whole app; a lean turn has a few of its tools, and a small
    /// model otherwise answers from the guide.
    pub fn prompt_section(self, db: &InstanceDb, user: &UserDb, has_folder: bool) -> String {
        let files = match (has_folder, self.file_writes) {
            (false, _) => "",
            (true, false) => " reading files in the working folder,",
            (true, true) => " reading and writing text and document files in the working folder,",
        };
        let mut lines = vec![
            "LEAN MODE:".to_string(),
            format!(
                "- Lean mode is on (Settings → General → Lean mode). Your tools are only the ones \
                 you were given: web search and pages, image search,{files} and the Haruspex guide."
            ),
            "- The guide describes the full app. When asked what you can do, answer from the tools \
             you have, not from the guide."
                .to_string(),
            format!(
                "- If a request needs anything else ({}), say that it needs lean mode turned off. \
                 Never say you tried a tool you don't have.",
                self.needs_it_off(db, user).join(", ")
            ),
        ];
        if has_folder {
            lines.push(if self.file_writes {
                "- When the user asks you to save or create a file, call fs_write_document (.pdf, \
                 .docx, .odt) or fs_write_text (.md, .txt, .csv and other text) with the complete \
                 content in the same turn."
                    .to_string()
            } else {
                "- You can read files but not create or change them. Put what the user asked for \
                 in your reply."
                    .to_string()
            });
        }
        lines.join("\n")
    }

    /// What the prompt says needs lean mode off: only what is set up, so a
    /// small model never sends the user to switch lean mode off for music
    /// that Settings has no backend for either.
    fn needs_it_off(self, db: &InstanceDb, user: &UserDb) -> Vec<&'static str> {
        let integrations = personal::value_for(db, user, "integrations").unwrap_or_default();
        let has_account = |kind: &str| {
            integrations[kind]["accounts"]
                .as_array()
                .is_some_and(|all| all.iter().any(|account| account["enabled"] == true))
        };
        let python = !families_switched_off(db, Some(user)).contains(&"python");
        let has_model = |key: &str| !enabled_entries(db, key).is_empty();
        [
            (!self.file_writes, "writing files"),
            (self.file_writes, "spreadsheets, slides"),
            (python, "Python"),
            (has_model("imageModels"), "pictures"),
            (has_model("musicModels"), "music"),
            (has_model("videoModels"), "video"),
            (true, "speech"),
            (has_account("email"), "email"),
            (has_account("dav"), "calendar"),
            (true, "saving skills"),
            (true, "the Code or Shell tabs"),
        ]
        .into_iter()
        .filter_map(|(is_set_up, what)| is_set_up.then_some(what))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::turn_skills::tests::{save, Fixture};
    use serde_json::json;

    #[test]
    fn lean_mode_is_read_from_settings_with_its_file_choice() {
        let f = Fixture::new("lean_settings");
        assert_eq!(LeanMode::of(&f.db), None);
        // The file choice says nothing while lean mode is off.
        save(&f.db, "leanFileWrites", json!(true));
        assert_eq!(LeanMode::of(&f.db), None);
        save(&f.db, "leanMode", json!(true));
        assert_eq!(LeanMode::of(&f.db), Some(LeanMode { file_writes: true }));
    }

    #[test]
    fn files_are_written_only_with_lean_plus_files_and_never_slides() {
        let lean = LeanMode { file_writes: false };
        let files = LeanMode { file_writes: true };
        for tool in ["web_search", "fs_read_docx", LOAD_SKILL, READ_SKILL_FILE] {
            assert!(lean.offers(tool) && files.offers(tool), "{tool}");
        }
        for tool in ["fs_write_text", "fs_write_document"] {
            assert!(!lean.offers(tool) && files.offers(tool), "{tool}");
        }
        for tool in [
            "fs_write_slides",
            "run_python",
            "create_skill",
            "load_tools",
            "mcp__github__list_issues",
        ] {
            assert!(!lean.offers(tool) && !files.offers(tool), "{tool}");
        }
    }

    #[test]
    fn the_prompt_names_only_what_turning_it_off_would_bring() {
        let f = Fixture::new("lean_prompt");
        let user = f.db.user();
        let lean = LeanMode { file_writes: false };
        let text = lean.prompt_section(&f.db, &user, true);
        assert!(text.contains("(writing files, Python, speech, saving skills, the Code"));
        assert!(text.contains("not create or change them"));

        save(&f.db, "sandboxEnabled", json!(false));
        save(&f.db, "imageModels", json!([{ "name": "a" }]));
        let text = LeanMode { file_writes: true }.prompt_section(&f.db, &user, true);
        assert!(
            text.contains("(spreadsheets, slides, pictures, speech,"),
            "{text}"
        );
        assert!(text.contains("call fs_write_document"));

        // No working folder, no word of files it could read or write.
        let text = lean.prompt_section(&f.db, &user, false);
        assert!(!text.contains("working folder") && !text.contains("You can read files"));
    }
}
