//! Notebook tools: list, read, search, make and change the user's notebooks
//! (the Notebooks tab), straight on `InstanceDb`.
//!
//! The same tools as `src/lib/agent/tools/notebook.ts` and
//! `notebook-table.ts`: flat arguments, tables in and out as CSV with a
//! `row_id` column, short ids to quote back, and row-level edits so changing
//! one price never means rewriting the table. Every change is stamped with
//! where it came from (`source_of`), so the card's badge links back and its
//! History can undo it.
//!
//! What only the window does: `attachment` and `image` cards (they need its
//! file store), running a `python` card, and the numbers a chart draws.

mod chart;
mod chart_data;
pub mod python_card;
mod table;

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use async_trait::async_trait;
use regex::Regex;
use serde_json::{json, Map, Value};

use crate::db::notebook_rows::RowOp;
use crate::db::notebooks::{NotebookCard, NotebookDetail, NotebookSummary};
use crate::db::{InstanceDb, NewCard, UserDb};
use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{NativeTool, ToolExecContext, ToolMeta, ToolModeProfile};
use crate::tools::ToolDefinition;

use table::{
    card_full, card_outline, cells_of, check_csv_widths, checklist_rows, column_id, columns_for,
    find_column, parse_cell, parse_csv, parse_updates, split_header, table_from_csv,
    unknown_column, Column, PAGE_ROWS,
};

/// Every notebook tool, in the order the model is offered them.
pub const NOTEBOOK_TOOLS: &[&str] = &[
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
];

/// What a turn that has the notebook tools is told about using them.
pub const NOTEBOOK_NOTES: &str = "Notebooks: read a notebook (notebook_read) before changing it. Change a table's rows with notebook_table_rows, never by adding a new table. To chart or plot a table card, add a chart card (notebook_add_card, kind chart), which redraws when the table changes; use Python only for a chart it can't draw. When you make or change a notebook, link it in your reply as [title](notebook:<id>).";

/// Every card of a notebook as `notebook_read` outlines it.
pub fn notebook_outline(detail: &NotebookDetail) -> String {
    if detail.cards.is_empty() {
        return "(no cards yet)".into();
    }
    detail
        .cards
        .iter()
        .map(outline_of)
        .collect::<Vec<_>>()
        .join("\n\n")
}

// ── What the tools share ─────────────────────────────────────────────────

/// The notebooks of the user whose turn this is.
fn db_of(ctx: &ToolExecContext) -> Result<&UserDb, String> {
    ctx.user_db
        .as_ref()
        .ok_or_else(|| "Notebooks are not available here.".to_string())
}

/// The instance's settings.
fn settings_of(ctx: &ToolExecContext) -> Result<&InstanceDb, String> {
    ctx.db
        .as_deref()
        .ok_or_else(|| "Notebooks are not available here.".to_string())
}

fn output(result: Result<String, String>) -> ToolOutput {
    match result {
        Ok(text) => ToolOutput::ok(text),
        Err(message) => ToolOutput::err(message),
    }
}

/// An argument as text: a string as it is, nothing as "", anything else as JSON.
fn text_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn given(args: &Value, key: &str) -> bool {
    args.get(key).is_some_and(|v| !v.is_null())
}

fn number_arg(args: &Value, key: &str) -> Option<i64> {
    match args.get(key)? {
        Value::Number(n) => n.as_f64().map(|f| f.floor() as i64),
        Value::String(s) => s.trim().parse::<f64>().ok().map(|f| f.floor() as i64),
        _ => None,
    }
}

fn notebook_arg() -> Value {
    json!({ "type": "string", "description": "The notebook: its id, or its exact title." })
}

fn card_arg() -> Value {
    json!({ "type": "string", "description": "The card id, as notebook_read shows it." })
}

fn meta(name: &str, deferred_on_lean: bool, parallel_safe: bool) -> ToolMeta {
    ToolMeta {
        name: name.into(),
        family: "notebooks".into(),
        deferred_on_lean,
        covering_skill: None,
        parallel_safe,
    }
}

/// A notebook by id, or by its exact title (any case).
fn resolve_notebook(db: &UserDb, reference: &str) -> Result<NotebookSummary, String> {
    let want = reference.trim();
    let list = db.notebook_list(false)?;
    if let Some(by_id) = list.iter().find(|n| n.id == want) {
        return Ok(by_id.clone());
    }
    let named: Vec<&NotebookSummary> = list
        .iter()
        .filter(|n| n.title.to_lowercase() == want.to_lowercase())
        .collect();
    match named.as_slice() {
        [one] => Ok((*one).clone()),
        [] => {
            let all: Vec<String> = list
                .iter()
                .map(|n| format!("{} ({})", n.title, n.id))
                .collect();
            Err(format!(
                "No notebook \"{want}\". Notebooks: {}.",
                if all.is_empty() {
                    "none yet".to_string()
                } else {
                    all.join("; ")
                }
            ))
        }
        several => Err(format!(
            "Several notebooks are called \"{want}\": {}. Use an id.",
            several
                .iter()
                .map(|n| n.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Who a tool call's changes come from: the tab and conversation it runs in.
/// The shapes are `NotebookSource`'s (`src/lib/notebooks/source.ts`): a job's
/// ref is `<jobId>:<runId>`, which is what lets History undo one run.
fn source_of(ctx: &ToolExecContext) -> String {
    static JOB: OnceLock<Regex> = OnceLock::new();
    let db = ctx.user_db.as_ref();
    let session = ctx.session_id.as_str();
    let mut source = Map::new();
    let mut set = |kind: &str, reference: Option<String>, label: Option<String>| {
        source.insert("kind".into(), json!(kind));
        if let Some(r) = reference {
            source.insert("ref".into(), json!(r));
        }
        if let Some(l) = label.filter(|l| !l.trim().is_empty()) {
            source.insert("label".into(), json!(l));
        }
    };
    let job = JOB
        .get_or_init(|| Regex::new(r"^job-(\d+)-run-(\d+)").expect("valid pattern"))
        .captures(session);
    let notebook = session
        .strip_prefix("notebook-")
        .and_then(|id| db.and_then(|d| d.notebook_get(id).ok()));
    if let Some(found) = notebook {
        set(
            "notebook_chat",
            Some(session.to_string()),
            Some(found.notebook.title),
        );
    } else if let Some(found) = job {
        let name = found[1]
            .parse::<i64>()
            .ok()
            .and_then(|id| ctx.user_db.as_ref().and_then(|u| u.get_job(id).ok()))
            .map_or_else(|| "a job".to_string(), |j| j.name);
        set(
            "job",
            Some(format!("{}:{}", &found[1], &found[2])),
            Some(name),
        );
    } else {
        match ctx.profile {
            ToolModeProfile::Job => set("job", None, None),
            ToolModeProfile::Code => {
                let title = ctx
                    .user_db
                    .as_ref()
                    .and_then(|d| d.list_code_sessions().ok())
                    .and_then(|all| all.into_iter().find(|s| s.id == session))
                    .map(|s| s.title);
                set("code", Some(session.to_string()), title);
            }
            ToolModeProfile::Shell => set("shell", None, None),
            _ if session.is_empty() => set("chat", None, None),
            _ => {
                let title = ctx
                    .user_db
                    .as_ref()
                    .and_then(|d| d.get_conversation(session).ok())
                    .map(|c| c.title);
                set("chat", Some(session.to_string()), title);
            }
        }
    }
    Value::Object(source).to_string()
}

/// Run a write against the card's current version. A clash with an edit made
/// in between gets one fresh read and retry; a second clash is an error.
fn write_card(
    db: &UserDb,
    card_id: &str,
    mut write: impl FnMut(&NotebookCard) -> Result<NotebookCard, String>,
) -> Result<NotebookCard, String> {
    let mut attempt = 0;
    loop {
        let card = db.notebook_card_get(card_id)?;
        if card.deleted_at.is_some() {
            return Err(format!("Card {card_id} is in Trash."));
        }
        match write(&card) {
            Err(e) if e == "conflict" && attempt == 0 => attempt += 1,
            Err(e) if e == "conflict" => {
                return Err("The card changed while you were editing; read it again.".into())
            }
            other => return other,
        }
    }
}

fn when(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn tags_part(tags: &[String]) -> String {
    if tags.is_empty() {
        String::new()
    } else {
        format!(" · tags: {}", tags.join(", "))
    }
}

/// A chart card with what it draws, read from its stored settings.
fn chart_line(card: &NotebookCard) -> String {
    let spec: Value = serde_json::from_str(&card.meta).unwrap_or(Value::Null);
    let text = |key: &str| spec.get(key).and_then(Value::as_str).unwrap_or("");
    let names = spec.get("names").and_then(Value::as_object);
    let name_of = |id: &str| {
        names
            .and_then(|n| n.get(id))
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string()
    };
    let inputs: Vec<String> = spec
        .get("inputs")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(key, v)| {
            let cols: Vec<String> = match v {
                Value::Array(a) => a.iter().filter_map(Value::as_str).map(&name_of).collect(),
                Value::String(s) => vec![name_of(s)],
                _ => Vec::new(),
            };
            format!("{key}={}", cols.join("+"))
        })
        .collect();
    let group = spec.get("group");
    let grouped = group
        .and_then(|g| g.get("on"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let summary = if grouped {
        format!(
            ", grouped by {}",
            group
                .and_then(|g| g.get("summary"))
                .and_then(Value::as_str)
                .unwrap_or("sum")
        )
    } else {
        String::new()
    };
    let title = if card.title.is_empty() {
        String::new()
    } else {
        format!(" \"{}\"", card.title)
    };
    let table = if text("tableTitle").is_empty() {
        text("table").to_string()
    } else {
        format!("\"{}\" ({})", text("tableTitle"), text("table"))
    };
    format!(
        "[{}] chart{title} — a {} chart of table {table}: {}{summary}",
        card.id,
        if text("type").is_empty() {
            "bar"
        } else {
            text("type")
        },
        inputs.join(", ")
    )
}

/// A chart card with the numbers it draws, at most `limit` records, as the
/// window's tools show it (`chartOutline`).
fn chart_with_numbers(
    db: &UserDb,
    card: &NotebookCard,
    cards: &[NotebookCard],
    limit: usize,
) -> String {
    match chart_data::chart_numbers(db, card, cards, limit) {
        Ok(numbers) => format!("{}\n{numbers}", chart_line(card)),
        Err(e) => format!("{}\n(Its numbers couldn't be read: {e})", chart_line(card)),
    }
}

/// How many records a chart shows among a notebook's other cards.
const CHART_OUTLINE_RECORDS: usize = 20;

fn outline_of(card: &NotebookCard) -> String {
    if card.kind == "chart" {
        chart_line(card)
    } else {
        card_outline(card)
    }
}

// ── notebook_list ────────────────────────────────────────────────────────

pub struct NotebookListTool;

#[async_trait]
impl NativeTool for NotebookListTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_list",
            "List the user's notebooks (the Notebooks tab): id, title, tags, card count, last edited.",
            json!({
                "type": "object",
                "properties": {
                    "tag": { "type": "string", "description": "Only notebooks with this tag." }
                }
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        meta("notebook_list", true, true)
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        output((|| {
            let db = db_of(ctx)?;
            let tag = text_arg(&args, "tag").trim().to_string();
            let list: Vec<NotebookSummary> = db
                .notebook_list(false)?
                .into_iter()
                .filter(|n| tag.is_empty() || n.tags.contains(&tag))
                .take(50)
                .collect();
            if list.is_empty() {
                return Ok(if tag.is_empty() {
                    "No notebooks yet.".to_string()
                } else {
                    format!("No notebooks tagged \"{tag}\".")
                });
            }
            Ok(list
                .iter()
                .map(|n| {
                    format!(
                        "{} · {}{}{} · {} cards · edited {}",
                        n.id,
                        n.title,
                        if n.pinned { " (pinned)" } else { "" },
                        tags_part(&n.tags),
                        n.card_count,
                        when(n.updated_at)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        })())
    }
}

// ── notebook_read ────────────────────────────────────────────────────────

pub struct NotebookReadTool;

#[async_trait]
impl NativeTool for NotebookReadTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_read",
            "Read a notebook. Without card: an outline of every card (text starts, the first rows of tables as CSV). With card: that card in full; tables come as CSV with a row_id column, 100 rows at a time.",
            json!({
                "type": "object",
                "properties": {
                    "notebook": notebook_arg(),
                    "card": card_arg(),
                    "offset": { "type": "number", "description": "Table rows: start here (0 first)." },
                    "limit": { "type": "number", "description": "Table rows: how many (at most 100)." }
                },
                "required": ["notebook"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        meta("notebook_read", true, true)
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        output((|| {
            let db = db_of(ctx)?;
            let nb = resolve_notebook(db, &text_arg(&args, "notebook"))?;
            let detail = db.notebook_get(&nb.id)?;
            let card_id = text_arg(&args, "card").trim().to_string();
            if !card_id.is_empty() {
                let card = detail
                    .cards
                    .iter()
                    .find(|c| c.id == card_id)
                    .ok_or_else(|| format!("No card {card_id} in \"{}\".", nb.title))?;
                if card.kind == "chart" {
                    return Ok(chart_with_numbers(db, card, &detail.cards, usize::MAX));
                }
                let offset = number_arg(&args, "offset").unwrap_or(0).max(0);
                let limit = number_arg(&args, "limit")
                    .filter(|l| *l != 0)
                    .unwrap_or(PAGE_ROWS)
                    .clamp(1, PAGE_ROWS);
                let rows = if card.kind == "table" || card.kind == "checklist" {
                    db.notebook_rows_get(&card.id, offset, limit)?
                } else {
                    Vec::new()
                };
                return Ok(card_full(card, &rows, offset));
            }
            let head = format!(
                "Notebook \"{}\" (id {}){} · link: [{}](notebook:{})",
                nb.title,
                nb.id,
                tags_part(&nb.tags),
                nb.title,
                nb.id
            );
            let cards: Vec<String> = detail
                .cards
                .iter()
                .map(|c| {
                    if c.kind == "chart" {
                        chart_with_numbers(db, c, &detail.cards, CHART_OUTLINE_RECORDS)
                    } else {
                        outline_of(c)
                    }
                })
                .collect();
            Ok(format!(
                "{head}\n\n{}",
                if cards.is_empty() {
                    "(no cards yet)".to_string()
                } else {
                    cards.join("\n\n")
                }
            ))
        })())
    }
}

// ── notebook_search ──────────────────────────────────────────────────────

/// Keyword search, merged with meaning-based hits when Settings → Notebooks
/// → Semantic search is on and the host's embedding model is on disk, as the
/// window's `notebook_search` command does. Semantic trouble falls back to
/// keyword alone.
pub struct NotebookSearchTool {
    embedder: crate::memory_embedder::MemoryEmbedderSlot,
}

impl NotebookSearchTool {
    pub fn new(embedder: crate::memory_embedder::MemoryEmbedderSlot) -> Self {
        Self { embedder }
    }

    /// The embedder to search with, when semantic search should run.
    fn semantic_embedder(
        &self,
        settings: &InstanceDb,
    ) -> Option<std::sync::Arc<dyn crate::memory_embedder::MemoryEmbedder>> {
        if !semantic_search_on(settings) {
            return None;
        }
        crate::memory_embedder::embedder_in(&self.embedder)
    }
}

/// Settings → Notebooks → Semantic search. Off when never saved.
fn semantic_search_on(db: &InstanceDb) -> bool {
    use crate::settings::{get_section_value, section_for_app_key};
    get_section_value(db, section_for_app_key("notebooks"))
        .ok()
        .flatten()
        .and_then(|s| s.get("notebooks")?.get("semanticSearch")?.as_bool())
        .unwrap_or(false)
}

/// Keyword hits, merged with semantic ones from `embedder` when it is there.
/// Also what a browser's Notebooks search gets (`http_api/rpc_notebooks.rs`).
pub(crate) async fn search_hits(
    db: &UserDb,
    embedder: Option<std::sync::Arc<dyn crate::memory_embedder::MemoryEmbedder>>,
    query: &str,
    limit: i64,
) -> Result<Vec<crate::db::notebook_search::NotebookSearchHit>, String> {
    let keyword = db.notebook_search_keyword(query, limit)?;
    let Some(embedder) = embedder else {
        return Ok(keyword);
    };
    let (db, query) = (db.clone(), query.to_string());
    let semantic = tokio::task::spawn_blocking(move || {
        if !embedder.available() {
            return Ok(None);
        }
        let embed = |t: &[String]| embedder.embed(t);
        db.notebook_search_semantic(&embed, embedder.model_name(), &query, limit as usize)
            .map(Some)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    match semantic {
        Ok(Some(semantic)) => Ok(crate::db::notebook_semantic::merge_hits(
            keyword,
            semantic,
            limit as usize,
        )),
        Ok(None) => Ok(keyword),
        Err(e) => {
            log::warn!("notebook semantic search failed: {e}");
            Ok(keyword)
        }
    }
}

#[async_trait]
impl NativeTool for NotebookSearchTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_search",
            "Search every notebook's titles, text, table cells and file names. Returns where each match is.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Words to look for." }
                },
                "required": ["query"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        meta("notebook_search", true, true)
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let hits = match db_of(ctx) {
            Ok(db) => {
                let embedder = settings_of(ctx)
                    .ok()
                    .and_then(|settings| self.semantic_embedder(settings));
                search_hits(db, embedder, &text_arg(&args, "query"), 20).await
            }
            Err(e) => Err(e),
        };
        output((|| {
            let hits = hits?;
            if hits.is_empty() {
                return Ok("No matches.".to_string());
            }
            Ok(hits
                .iter()
                .map(|h| {
                    let place = match h.card_id.as_deref().filter(|id| !id.is_empty()) {
                        Some(card) => format!(
                            "card {card}{}{}",
                            h.card_title
                                .as_deref()
                                .filter(|t| !t.is_empty())
                                .map(|t| format!(" \"{t}\""))
                                .unwrap_or_default(),
                            h.row_id
                                .as_deref()
                                .filter(|r| !r.is_empty())
                                .map(|r| format!(", row {r}"))
                                .unwrap_or_default()
                        ),
                        None => "title".to_string(),
                    };
                    format!(
                        "{} ({}) · {place} · {}",
                        h.notebook_title,
                        h.notebook_id,
                        h.snippet.replace("[[", "").replace("]]", "")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        })())
    }
}

// ── notebook_create ──────────────────────────────────────────────────────

pub struct NotebookCreateTool;

#[async_trait]
impl NativeTool for NotebookCreateTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_create",
            "Make a new notebook. Then add cards with notebook_add_card. Link it in your reply as [title](notebook:<id>).",
            json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Its title." },
                    "tags": { "type": "string", "description": "Tags, separated by commas." }
                },
                "required": ["title"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        meta("notebook_create", false, false)
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        output((|| {
            let db = db_of(ctx)?;
            let tags: Vec<String> = match args.get("tags") {
                Some(Value::Array(list)) => list
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
                _ => text_arg(&args, "tags")
                    .split(',')
                    .map(str::to_string)
                    .collect(),
            };
            let tags: Vec<String> = tags
                .iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            let nb = db.notebook_create(&text_arg(&args, "title"), &tags)?;
            notebook_changed(&ctx.bus, &nb.id, &[]);
            Ok(format!(
                "Made notebook \"{}\", id {}. Link: [{}](notebook:{})",
                nb.title, nb.id, nb.title, nb.id
            ))
        })())
    }
}

/// Tell the window and remote clients that `notebook_id` changed, so an open
/// notebook reads its cards again.
pub fn notebook_changed(bus: &crate::events::EventBus, notebook_id: &str, card_ids: &[&str]) {
    bus.publish(crate::events::CoreEvent::NotebookChanged {
        notebook_id: notebook_id.to_string(),
        card_ids: card_ids.iter().map(|c| (*c).to_string()).collect(),
    });
}

// ── notebook_add_card ────────────────────────────────────────────────────

/// `notebook_add_card`. An attachment or image card keeps its file in the
/// turn's user's notebook file store (`crate::notebook_files`).
pub struct NotebookAddCardTool {
    python: std::sync::Arc<dyn crate::tools::native::python::PythonSandboxRunner>,
}

impl NotebookAddCardTool {
    pub fn new(
        python: std::sync::Arc<dyn crate::tools::native::python::PythonSandboxRunner>,
    ) -> Self {
        Self { python }
    }

    /// The file an attachment or image card keeps: `path` in the working
    /// folder (a full path with none, as in the Shell), or `image`, a
    /// picture an image tool made.
    fn file_for_card(
        &self,
        args: &Value,
        ctx: &ToolExecContext,
    ) -> Result<crate::notebook_files::StoredFile, String> {
        if !text_arg(args, "file").trim().is_empty() {
            return Err(
                "A file dropped in the chat can only be added in the Haruspex window. Give its path instead."
                    .into(),
            );
        }
        let image = text_arg(args, "image");
        if !image.trim().is_empty() {
            let hash = image_hash_re()
                .find(&image)
                .map(|m| m.as_str().to_string())
                .ok_or("image must be a haruspex-img:// URL.")?;
            let user = ctx
                .user_db
                .as_ref()
                .ok_or("Pictures can be kept only in a user's turn.")?;
            return crate::notebook_files::store_from_image(user, &user_root(ctx)?, &hash);
        }
        let path = text_arg(args, "path");
        if path.trim().is_empty() {
            return Err("Give path or image for an attachment or image card.".into());
        }
        let resolved = crate::tools::native::fs::resolve_path(path.trim(), ctx.workdir.as_deref())?;
        crate::notebook_files::store_named_path(
            &crate::notebook_files::dir(&user_root(ctx)?)?,
            &resolved,
        )
    }
}

/// The turn's user's data folder, where their notebook files and cached
/// pictures are.
fn user_root(ctx: &ToolExecContext) -> Result<std::path::PathBuf, String> {
    ctx.user_paths
        .as_ref()
        .map(|p| p.root.clone())
        .ok_or_else(|| "Files can be kept only in a user's turn.".to_string())
}

/// A cached picture's hash, as an image tool's URL carries it.
fn image_hash_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new("[0-9a-f]{64}").expect("valid regex"))
}

#[async_trait]
impl NativeTool for NotebookAddCardTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_add_card",
            "Add a card to a notebook. kind text: give text (Markdown, links allowed). kind table: give csv with a header row; a header may name its type as Name:type (text, number, currency, url, date, checkbox, status). kind checklist: give items, one per line, \"[x] \" in front of done ones. kind python: give code (the notebook tables are pandas DataFrames in tables[\"Title\"]; leave a DataFrame in result to offer it as a table). kind attachment or image: give path to a file, or image. kind chart: give chart; it draws a table card of this notebook and redraws when the table changes.",
            json!({
                "type": "object",
                "properties": {
                    "notebook": notebook_arg(),
                    "kind": {
                        "type": "string",
                        "enum": ["text", "table", "checklist", "python", "attachment", "image", "chart"]
                    },
                    "title": { "type": "string", "description": "The card's title." },
                    "text": { "type": "string", "description": "kind text: the Markdown." },
                    "csv": { "type": "string", "description": "kind table: CSV with a header row." },
                    "items": { "type": "string", "description": "kind checklist: one item per line." },
                    "code": { "type": "string", "description": "kind python: the Python code." },
                    "path": { "type": "string", "description": "kind attachment or image: a file in the working folder (a full path in the Shell tab)." },
                    "image": { "type": "string", "description": "kind image: a haruspex-img:// URL from an image tool, instead of path." },
                    "chart": chart::chart_arg_schema(),
                    "after": { "type": "string", "description": "Put it after this card id; omit for the end." }
                },
                "required": ["notebook", "kind"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        meta("notebook_add_card", false, false)
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let added = (|| {
            let db = db_of(ctx)?;
            let nb = resolve_notebook(db, &text_arg(&args, "notebook"))?;
            let kind = text_arg(&args, "kind");
            let mut card = NewCard {
                kind: kind.clone(),
                title: text_arg(&args, "title"),
                body: String::new(),
                meta: "{}".into(),
                rows: None,
            };
            match kind.as_str() {
                "text" => card.body = text_arg(&args, "text"),
                "table" => {
                    let (meta, rows) = table_from_csv(&text_arg(&args, "csv"))?;
                    card.meta = meta;
                    card.rows = Some(rows);
                }
                "checklist" => card.rows = Some(checklist_rows(&text_arg(&args, "items"))),
                "python" => {
                    card.body = text_arg(&args, "code");
                    if card.body.trim().is_empty() {
                        return Err("Give code for a python card.".into());
                    }
                }
                "chart" => {
                    let arg = args.get("chart").cloned().unwrap_or_else(|| json!({}));
                    card.meta = chart::build_chart_meta(db, &nb.id, &arg)?;
                }
                "attachment" | "image" => {
                    let file = self.file_for_card(&args, ctx)?;
                    if card.title.trim().is_empty() {
                        card.title = match file.name.rsplit_once('.') {
                            Some((stem, _)) if !stem.is_empty() => stem.to_string(),
                            _ => file.name.clone(),
                        };
                    }
                    card.meta = serde_json::to_string(&file).map_err(|e| e.to_string())?;
                }
                other => return Err(format!("Unknown kind \"{other}\".")),
            }
            let after = text_arg(&args, "after");
            let after = Some(after.trim()).filter(|a| !a.is_empty());
            let added = db.notebook_card_add(&nb.id, after, &card, &source_of(ctx))?;
            notebook_changed(&ctx.bus, &nb.id, &[&added.id]);
            let rows = kind == "table" || kind == "checklist";
            let what = if rows {
                format!(" with {} rows", added.row_count)
            } else {
                String::new()
            };
            // The rows with their ids, so a later change names real ones.
            let shown = match kind.as_str() {
                "chart" => {
                    let cards = db.notebook_get(&nb.id)?.cards;
                    format!(
                        "\n{}",
                        chart_with_numbers(db, &added, &cards, CHART_OUTLINE_RECORDS)
                    )
                }
                "table" | "checklist" => format!("\n{}", outline_of(&added)),
                _ => String::new(),
            };
            let said = format!(
                "Added {kind} card {}{what} to \"{}\". Link: [{}](notebook:{}#{}){shown}",
                added.id, nb.title, nb.title, nb.id, added.id
            );
            Ok((said, added))
        })();
        let (said, added) = match added {
            Ok(done) => done,
            Err(e) => return ToolOutput::err(e),
        };
        if added.kind != "python" {
            return ToolOutput::ok(said);
        }
        // A python card runs once, as in the window, so the agent sees it.
        let Ok(db) = db_of(ctx) else {
            return ToolOutput::ok(said);
        };
        let (ran, saved) =
            python_card::run_for_agent(&self.python, db, &added, ctx, &source_of(ctx)).await;
        if let Some(saved) = saved {
            notebook_changed(&ctx.bus, &saved.notebook_id, &[&saved.id]);
        }
        ToolOutput::ok(format!("{said}\n{ran}"))
    }
}

// ── notebook_edit_card ───────────────────────────────────────────────────

/// A chart card's stored settings as the `chart` argument would give them,
/// so an edit that leaves something out keeps it.
fn chart_arg_from(meta: &str) -> Map<String, Value> {
    let spec: Value = serde_json::from_str(meta).unwrap_or(Value::Null);
    let mut arg = Map::new();
    for key in ["table", "type", "inputs"] {
        if let Some(v) = spec.get(key) {
            arg.insert(key.into(), v.clone());
        }
    }
    if let Some(group) = spec.get("group") {
        let on = group.get("on").and_then(Value::as_bool).unwrap_or(false);
        let summary = group.get("summary").cloned().unwrap_or(json!("sum"));
        arg.insert("group".into(), if on { summary } else { json!("none") });
        if let Some(dates) = group.get("dates") {
            arg.insert("dates".into(), dates.clone());
        }
    }
    arg
}

/// `notebook_edit_card`. A python card whose code changed runs again, as in
/// the window.
pub struct NotebookEditCardTool {
    python: std::sync::Arc<dyn crate::tools::native::python::PythonSandboxRunner>,
}

impl NotebookEditCardTool {
    pub fn new(
        python: std::sync::Arc<dyn crate::tools::native::python::PythonSandboxRunner>,
    ) -> Self {
        Self { python }
    }
}

#[async_trait]
impl NativeTool for NotebookEditCardTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_edit_card",
            "Change a card: its title, a text card's Markdown (text replaces it, append_text adds to the end), a python card's code, or a chart card's chart (what you leave out stays). For table rows use notebook_table_rows.",
            json!({
                "type": "object",
                "properties": {
                    "card": card_arg(),
                    "title": { "type": "string" },
                    "text": { "type": "string", "description": "Text cards: the new Markdown, whole." },
                    "append_text": { "type": "string", "description": "Text cards: Markdown to add at the end." },
                    "code": { "type": "string", "description": "Python cards: the new code, whole." },
                    "chart": chart::chart_arg_schema()
                },
                "required": ["card"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        meta("notebook_edit_card", true, false)
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let changed = (|| -> Result<(String, NotebookCard), String> {
            let db = db_of(ctx)?;
            let source = source_of(ctx);
            let saved = write_card(db, text_arg(&args, "card").trim(), |card| {
                let title = given(&args, "title").then(|| text_arg(&args, "title"));
                let text = given(&args, "text").then(|| text_arg(&args, "text"));
                let append = given(&args, "append_text").then(|| text_arg(&args, "append_text"));
                if (text.is_some() || append.is_some()) && card.kind != "text" {
                    return Err(format!(
                        "Card {} is a {} card; only text cards take text.",
                        card.id, card.kind
                    ));
                }
                let mut body = text;
                if given(&args, "code") {
                    if card.kind != "python" {
                        return Err(format!(
                            "Card {} is a {} card; only python cards take code.",
                            card.id, card.kind
                        ));
                    }
                    body = Some(text_arg(&args, "code"));
                }
                if let Some(more) = append {
                    let base = body.as_deref().unwrap_or(&card.body).trim_end().to_string();
                    body = Some(format!("{base}\n\n{more}"));
                }
                let mut meta = None;
                if given(&args, "chart") {
                    if card.kind != "chart" {
                        return Err(format!(
                            "Card {} is a {} card; only chart cards take chart.",
                            card.id, card.kind
                        ));
                    }
                    let mut arg = chart_arg_from(&card.meta);
                    if let Some(new) = args.get("chart").and_then(Value::as_object) {
                        for (key, v) in new {
                            arg.insert(key.clone(), v.clone());
                        }
                    }
                    meta = Some(chart::build_chart_meta(
                        db,
                        &card.notebook_id,
                        &Value::Object(arg),
                    )?);
                }
                if title.is_none() && body.is_none() && meta.is_none() {
                    return Err(
                        "Nothing to change: give title, text, append_text, code or chart.".into(),
                    );
                }
                db.notebook_card_update(
                    &card.id,
                    card.version,
                    title.as_deref(),
                    body.as_deref(),
                    meta.as_deref(),
                    &source,
                )
            })?;
            notebook_changed(&ctx.bus, &saved.notebook_id, &[&saved.id]);
            let more = match saved.kind.as_str() {
                "chart" => {
                    let cards = db.notebook_get(&saved.notebook_id)?.cards;
                    format!(
                        "\n{}",
                        chart_with_numbers(db, &saved, &cards, CHART_OUTLINE_RECORDS)
                    )
                }
                _ => String::new(),
            };
            Ok((format!("Changed card {}.{more}", saved.id), saved))
        })();
        let (said, saved) = match changed {
            Ok(done) => done,
            Err(e) => return ToolOutput::err(e),
        };
        if saved.kind != "python" || !given(&args, "code") {
            return ToolOutput::ok(said);
        }
        // New code runs again, as in the window.
        let Ok(db) = db_of(ctx) else {
            return ToolOutput::ok(said);
        };
        let (ran, kept) =
            python_card::run_for_agent(&self.python, db, &saved, ctx, &source_of(ctx)).await;
        if let Some(kept) = kept {
            notebook_changed(&ctx.bus, &kept.notebook_id, &[&kept.id]);
        }
        ToolOutput::ok(format!("{said}\n{ran}"))
    }
}

// ── notebook_table_rows ──────────────────────────────────────────────────

pub struct NotebookTableRowsTool;

#[async_trait]
impl NativeTool for NotebookTableRowsTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_table_rows",
            "Change rows of a table or checklist card without rewriting it. add_csv: rows to add at the end, as CSV with the header row; quote a value that has a comma. update: one line per row, \"row_id: Column=value; Column=value\", or JSON {\"row_id\": {\"Column\": \"value\"}} when a value has \";\". delete: row ids, separated by commas. Checklists have the columns text, done and note (a note under the item, such as how a step went).",
            json!({
                "type": "object",
                "properties": {
                    "card": card_arg(),
                    "add_csv": { "type": "string" },
                    "update": { "type": "string" },
                    "delete": { "type": "string" }
                },
                "required": ["card"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        meta("notebook_table_rows", true, false)
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        output((|| {
            let db = db_of(ctx)?;
            let source = source_of(ctx);
            let mut summary = String::new();
            let saved = write_card(db, text_arg(&args, "card").trim(), |card| {
                if card.kind != "table" && card.kind != "checklist" {
                    return Err(format!(
                        "Card {} is a {} card, not a table.",
                        card.id, card.kind
                    ));
                }
                let cols = columns_for(card);
                let mut ops: Vec<RowOp> = Vec::new();
                let delete: Vec<String> = text_arg(&args, "delete")
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|id| !id.is_empty())
                    .map(str::to_string)
                    .collect();
                let update = args.get("update").cloned().unwrap_or(Value::Null);
                let has_updates = match &update {
                    Value::String(s) => !s.trim().is_empty(),
                    Value::Object(_) => true,
                    _ => false,
                };
                if has_updates {
                    let mut current: HashMap<String, Map<String, Value>> = db
                        .notebook_rows_get(&card.id, 0, 5000)?
                        .iter()
                        .map(|r| (r.id.clone(), cells_of(r)))
                        .collect();
                    ops.extend(parse_updates(&update, &cols, &mut current)?);
                }
                let updated = ops.len();
                for row_id in &delete {
                    ops.push(RowOp::Delete {
                        row_id: row_id.clone(),
                    });
                }
                let csv = text_arg(&args, "add_csv");
                let mut added = 0;
                if !csv.trim().is_empty() {
                    let parsed = parse_csv(&csv);
                    let (header, body) = parsed
                        .split_first()
                        .map_or((&[][..], &[][..]), |(h, b)| (h.as_slice(), b));
                    check_csv_widths(header, body)?;
                    let mut map: Vec<Option<&Column>> = Vec::new();
                    for h in header {
                        let (name, _) = split_header(h);
                        if name.to_lowercase() == "row_id" {
                            map.push(None);
                            continue;
                        }
                        map.push(Some(
                            find_column(&cols, &name)
                                .ok_or_else(|| unknown_column(&name, &cols))?,
                        ));
                    }
                    for fields in body {
                        let mut cells = Map::new();
                        for (i, field) in fields.iter().enumerate() {
                            if let Some(Some(col)) = map.get(i) {
                                if !field.trim().is_empty() {
                                    cells.insert(col.id.clone(), parse_cell(col, field));
                                }
                            }
                        }
                        ops.push(RowOp::Add {
                            after: None,
                            cells: Value::Object(cells).to_string(),
                        });
                        added += 1;
                    }
                }
                if ops.is_empty() {
                    return Err("Nothing to change: give add_csv, update or delete.".into());
                }
                summary = [
                    (added, "added"),
                    (updated, "updated"),
                    (delete.len(), "deleted"),
                ]
                .iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, what)| format!("{what} {n}"))
                .collect::<Vec<_>>()
                .join(", ");
                db.notebook_rows_apply(&card.id, card.version, &ops, &source)
            })?;
            notebook_changed(&ctx.bus, &saved.notebook_id, &[&saved.id]);
            Ok(format!(
                "Card {}: {summary} rows; {} rows now.",
                saved.id, saved.row_count
            ))
        })())
    }
}

// ── notebook_table_columns ───────────────────────────────────────────────

pub struct NotebookTableColumnsTool;

fn lines_of(args: &Value, key: &str) -> Vec<String> {
    text_arg(args, key)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

#[async_trait]
impl NativeTool for NotebookTableColumnsTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_table_columns",
            "Change a table's columns. add: \"Name:type\" lines (types: text, number, currency, url, date, checkbox, status). rename: \"Old=New\" lines. retype: \"Name:type\" lines. remove: column names, one per line (their values go too).",
            json!({
                "type": "object",
                "properties": {
                    "card": card_arg(),
                    "add": { "type": "string" },
                    "rename": { "type": "string" },
                    "retype": { "type": "string" },
                    "remove": { "type": "string" }
                },
                "required": ["card"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        meta("notebook_table_columns", true, false)
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        output((|| {
            let db = db_of(ctx)?;
            let source = source_of(ctx);
            let saved = write_card(db, text_arg(&args, "card").trim(), |card| {
                if card.kind != "table" {
                    return Err(format!("Card {} is not a table.", card.id));
                }
                let mut cols = columns_for(card);
                let mut taken: HashSet<String> = cols.iter().map(|c| c.id.clone()).collect();
                let index = |cols: &[Column], name: &str| {
                    find_column(cols, name).and_then(|c| cols.iter().position(|x| x.id == c.id))
                };
                for line in lines_of(&args, "add") {
                    let (name, kind) = split_header(&line);
                    if find_column(&cols, &name).is_some() {
                        return Err(format!("There's already a column \"{name}\"."));
                    }
                    let id = column_id(&name, &mut taken);
                    cols.push(Column::new(&id, &name, kind.as_deref().unwrap_or("text")));
                }
                for line in lines_of(&args, "rename") {
                    let mut parts = line.split('=').map(str::trim);
                    let from = parts.next().unwrap_or("");
                    let to = parts.next().unwrap_or("");
                    match index(&cols, from) {
                        Some(i) if !to.is_empty() => cols[i].name = to.to_string(),
                        _ => return Err(unknown_column(from, &cols)),
                    }
                }
                for line in lines_of(&args, "retype") {
                    let (name, kind) = split_header(&line);
                    let i = index(&cols, &name).ok_or_else(|| unknown_column(&name, &cols))?;
                    cols[i].kind =
                        kind.ok_or_else(|| format!("\"{line}\" needs a type: Name:type."))?;
                }
                let mut removed = HashSet::new();
                for line in lines_of(&args, "remove") {
                    let col =
                        find_column(&cols, &line).ok_or_else(|| unknown_column(&line, &cols))?;
                    removed.insert(col.id.clone());
                }
                let kept: Vec<Value> = cols
                    .iter()
                    .filter(|c| !removed.contains(&c.id))
                    .map(Column::to_json)
                    .collect();
                db.notebook_columns_set(
                    &card.id,
                    card.version,
                    &Value::Array(kept).to_string(),
                    &source,
                )
            })?;
            notebook_changed(&ctx.bus, &saved.notebook_id, &[&saved.id]);
            let cols: Vec<String> = columns_for(&saved)
                .iter()
                .map(|c| format!("{}:{}", c.name, c.kind))
                .collect();
            Ok(format!("Card {} columns: {}.", saved.id, cols.join(", ")))
        })())
    }
}

// ── notebook_move_card, notebook_delete_card ─────────────────────────────

pub struct NotebookMoveCardTool;

#[async_trait]
impl NativeTool for NotebookMoveCardTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_move_card",
            "Move a card: after another card, or to the start when after is omitted.",
            json!({
                "type": "object",
                "properties": {
                    "card": card_arg(),
                    "after": { "type": "string", "description": "A card id." }
                },
                "required": ["card"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        meta("notebook_move_card", true, false)
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        output((|| {
            let db = db_of(ctx)?;
            let card = db.notebook_card_get(text_arg(&args, "card").trim())?;
            let after = text_arg(&args, "after");
            db.notebook_card_move(&card.id, Some(after.trim()).filter(|a| !a.is_empty()))?;
            notebook_changed(&ctx.bus, &card.notebook_id, &[&card.id]);
            Ok(format!("Moved card {}.", card.id))
        })())
    }
}

pub struct NotebookDeleteCardTool;

#[async_trait]
impl NativeTool for NotebookDeleteCardTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_delete_card",
            "Delete a card. It goes to the Notebooks Trash, where the user can restore it.",
            json!({
                "type": "object",
                "properties": { "card": card_arg() },
                "required": ["card"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        meta("notebook_delete_card", true, false)
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        output((|| {
            let db = db_of(ctx)?;
            let card = db.notebook_card_get(text_arg(&args, "card").trim())?;
            db.notebook_card_set_deleted(&card.id, true)?;
            notebook_changed(&ctx.bus, &card.notebook_id, &[&card.id]);
            Ok(format!("Moved card {} to Trash.", card.id))
        })())
    }
}

#[cfg(test)]
mod tests;
