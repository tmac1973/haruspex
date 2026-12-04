//! `notebook_refresh`, a port in progress. NOT at parity with
//! `src/lib/agent/jobs/types/notebook-refresh/` (#1541): the desktop window
//! runs this job type. Against the TypeScript pipeline it lacks the card
//! outline in the prompt, the family notes, and the "From Jobs: <job>" stamp
//! on what it changes (the Rust notebook tools stamp every change as the
//! agent's), so a card's History can't tell a run's edits apart or undo them.
//!
//! What it does: one turn with the notebook and web tools, told the job's
//! instruction and which notebook it is for. It fails when the notebook is
//! gone, rather than run against nothing.

use serde_json::Value;

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

/// The notebook tools, and the web tools to look things up with.
const REFRESH_TOOLS: &[&str] = &[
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
    "fetch_url",
];
const MAX_ITERATIONS: u32 = 20;
const GONE: &str = "The notebook is in Trash or gone.";

const SYSTEM_PROMPT: &str = "You keep one of the user's notebooks up to date, on a schedule, with no one watching. Do what the instruction asks and nothing else: change only the cards and rows it names, a row at a time (notebook_table_rows), and look up anything current on the web first. Don't add, delete or rewrite cards the instruction doesn't mention. Finish with a short list of what you changed, or say nothing needed changing.";

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let text = |key: &str| cfg.get(key).and_then(Value::as_str).unwrap_or_default();
    let notebook_id = text("notebookId");
    let instruction = text("instruction").trim();
    if instruction.is_empty() {
        return Err("This job has no instruction.".into());
    }
    let detail = ctx
        .core
        .db
        .notebook_get(notebook_id)
        .map_err(|_| GONE.to_string())?;
    if detail.notebook.deleted_at.is_some() {
        return Err(GONE.into());
    }

    ctx.emit_progress("Updating the notebook");
    let user_prompt = format!(
        "Notebook \"{}\" (id {}), {} card(s). Read it with notebook_read first.\n\nInstruction: {instruction}",
        detail.notebook.title,
        detail.notebook.id,
        detail.cards.len()
    );
    let answer = ctx
        .run_turn_with_tools(
            "refresh",
            SYSTEM_PROMPT,
            user_prompt,
            MAX_ITERATIONS,
            REFRESH_TOOLS,
        )
        .await?;
    let summary = if answer.trim().is_empty() {
        "Done.".to_string()
    } else {
        answer.trim().to_string()
    };

    Ok(JobRunOutput {
        kind: "notebook_refresh".into(),
        title: ctx.job.name.clone(),
        summary: summary.chars().take(200).collect(),
        markdown: summary,
        items: Vec::new(),
        notebook_id: Some(detail.notebook.id),
    })
}
