//! Refresh notebook: one agent turn, on a schedule, that does what the job's
//! instruction says to its notebook ("update prices and stock in the
//! Speakers table"), with the notebook tools and web search. Its changes are
//! stamped "From Jobs: <job>" with the run (`tools::native::notebooks`), so
//! each card links to the run and its History can undo them.
//!
//! The same pipeline as `src/lib/agent/jobs/types/notebook-refresh/`.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};

use crate::agent::context_budget::RECALL_TOOL;
use crate::jobs::pipelines::{PipelineContext, PipelineOutcome, TurnSpec, TurnTools};
use crate::tools::native::notebooks::{notebook_outline, NOTEBOOK_NOTES};

/// The notebook tools, and the web tools to look things up with.
pub const REFRESH_TOOLS: &[&str] = &[
    "notebook_list",
    "notebook_read",
    "notebook_search",
    "notebook_create",
    "notebook_add_card",
    "notebook_edit_card",
    "notebook_table_rows",
    "notebook_table_columns",
    "notebook_move_card",
    "notebook_delete_card",
    "web_search",
    "research_url",
    "fetch_url",
    RECALL_TOOL,
];
const MAX_ITERATIONS: u32 = 20;
const OUTLINE_CHARS: usize = 6000;
const GONE: &str = "The notebook is in Trash or gone.";

const INSTRUCTIONS: &str = "You keep one of the user's notebooks up to date, on a schedule, with no one watching. Do what the instruction asks and nothing else: change only the cards and rows it names, a row at a time (notebook_table_rows), and look up anything current on the web first. Don't add, delete or rewrite cards the instruction doesn't mention. Finish with a short list of what you changed, or say nothing needed changing.";

pub fn plan_step_prompts() -> Vec<String> {
    vec!["Refresh".into()]
}

/// The turn's message: the instruction and the notebook as it is now.
fn refresh_prompt(title: &str, id: &str, outline: &str, instruction: &str) -> String {
    let outline = if outline.chars().count() > OUTLINE_CHARS {
        let start: String = outline.chars().take(OUTLINE_CHARS).collect();
        format!("{start}\n…(use notebook_read for the rest)")
    } else {
        outline.to_string()
    };
    format!("Notebook \"{title}\" (id {id}):\n\n{outline}\n\nInstruction: {instruction}")
}

/// The cards a run touched, from the notebook tools' results ("card abc123de").
fn touched_cards<'a>(results: impl Iterator<Item = &'a str>) -> Vec<String> {
    static CARD: OnceLock<Regex> = OnceLock::new();
    let card =
        CARD.get_or_init(|| Regex::new(r"(?i)\bcard ([0-9a-f]{8})\b").expect("valid pattern"));
    let mut ids: Vec<String> = Vec::new();
    for result in results {
        for found in card.captures_iter(result) {
            if !ids.iter().any(|id| id == &found[1]) {
                ids.push(found[1].to_string());
            }
        }
    }
    ids
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let cfg = ctx.type_config();
    let text = |key: &str| cfg.get(key).and_then(Value::as_str).unwrap_or_default();
    let detail = ctx
        .scope
        .db
        .notebook_get(text("notebookId"))
        .map_err(|_| GONE.to_string())?;
    if detail.notebook.deleted_at.is_some() {
        return Err(GONE.into());
    }

    ctx.emit_progress("Updating the notebook");
    let mut spec = TurnSpec::new(
        "refresh",
        format!("{INSTRUCTIONS}\n\n{NOTEBOOK_NOTES}"),
        refresh_prompt(
            &detail.notebook.title,
            &detail.notebook.id,
            &notebook_outline(&detail),
            text("instruction"),
        ),
    );
    spec.max_iterations = MAX_ITERATIONS;
    spec.tools = TurnTools::Only(REFRESH_TOOLS);
    let turn = ctx.run(spec).await?;

    let touched = touched_cards(
        turn.tool_steps
            .iter()
            .filter(|s| s.tool_name.starts_with("notebook_"))
            .filter_map(|s| s.result.as_deref()),
    );
    let said = turn.final_answer.trim();
    let mut summary = if said.is_empty() { "Done." } else { said }.to_string();
    if !touched.is_empty() {
        summary.push_str(&format!(
            "\nChanged {} {}.",
            touched.len(),
            if touched.len() == 1 { "card" } else { "cards" }
        ));
    }
    Ok(PipelineOutcome {
        result: Some(json!({
            "notebookId": detail.notebook.id,
            "cards": touched,
            "summary": summary,
        })),
        fallback_step_output: Some(summary),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_cards_the_tools_changed() {
        let results = [
            "Card ab12cd34: updated 2 rows; 5 rows now.",
            "Changed card 00ff00ff.",
            "Added table card ab12cd34 with 3 rows to \"Speakers\".",
            "No card zzzzzzzz in \"Speakers\".",
        ];
        assert_eq!(touched_cards(results.into_iter()), ["ab12cd34", "00ff00ff"]);
    }

    #[test]
    fn cuts_a_long_outline_and_says_how_to_read_the_rest() {
        let prompt = refresh_prompt("Speakers", "n1", &"x".repeat(7000), "Update prices.");
        assert!(prompt.starts_with("Notebook \"Speakers\" (id n1):\n\nxxx"));
        assert!(
            prompt.contains("x\n…(use notebook_read for the rest)\n\nInstruction: Update prices.")
        );
        assert_eq!(prompt.matches('x').count(), OUTLINE_CHARS);
        assert_eq!(
            refresh_prompt("S", "n1", "(no cards yet)", "Go."),
            "Notebook \"S\" (id n1):\n\n(no cards yet)\n\nInstruction: Go."
        );
    }
}
