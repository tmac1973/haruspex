//! Native Rust notebook tools backed directly by `haruspex_core::db::Database`.
//!
//! Exposes `notebook_list`, `notebook_read`, `notebook_search`, `notebook_create`,
//! `notebook_add_card`, `notebook_edit_card`, and `notebook_delete_card` so Chat,
//! Code, Shell, and Job agents can create and update Haruspex Notebooks directly
//! (instead of writing `.ipynb` files on disk).

use async_trait::async_trait;
use serde_json::{json, Map, Value};

use crate::db::notebooks::{NotebookCard, NotebookSummary};
use crate::db::{Database, NewCard};
use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{NativeTool, ToolExecContext, ToolMeta};
use crate::tools::ToolDefinition;

fn require_db(ctx: &ToolExecContext) -> Result<&Database, ToolOutput> {
    ctx.db
        .as_deref()
        .ok_or_else(|| ToolOutput::err("Notebook database is not available in this context."))
}

fn resolve_notebook(db: &Database, query: &str) -> Result<NotebookSummary, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("Provide a notebook id or title.".into());
    }
    let all = db.notebook_list(false)?;
    if let Some(nb) = all.iter().find(|n| n.id == q) {
        return Ok(nb.clone());
    }
    let q_lower = q.to_lowercase();
    let matches: Vec<&NotebookSummary> = all
        .iter()
        .filter(|n| n.title.to_lowercase() == q_lower)
        .collect();
    if matches.len() == 1 {
        return Ok(matches[0].clone());
    }
    if matches.len() > 1 {
        let ids: Vec<String> = matches
            .iter()
            .map(|n| format!("{} ({})", n.title, n.id))
            .collect();
        return Err(format!(
            "Multiple notebooks match \"{q}\": {}. Pass the exact id.",
            ids.join(", ")
        ));
    }
    Err(format!(
        "No notebook found matching \"{q}\". Call `notebook_list` to see available notebooks or `notebook_create` to create one."
    ))
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == ',' {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    out.push(cur.trim().to_string());
    out
}

fn parse_table_csv(csv: &str) -> Result<(String, Vec<String>), String> {
    let lines: Vec<&str> = csv
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return Err("Table CSV is empty; provide a header row and data rows.".into());
    }
    let headers = parse_csv_line(lines[0]);
    if headers.is_empty() || headers.iter().all(|h| h.is_empty()) {
        return Err("Table CSV header row has no column names.".into());
    }
    let mut cols = Vec::new();
    let mut col_ids = Vec::new();
    for (i, raw) in headers.iter().enumerate() {
        let id = format!("c{i}");
        let (name, col_type) = match raw.rsplit_once(':') {
            Some((n, t)) if matches!(t.trim(), "text" | "number" | "date" | "checkbox" | "url") => {
                (n.trim(), t.trim())
            }
            _ => (raw.trim(), "text"),
        };
        let label = if name.is_empty() {
            format!("Column {}", i + 1)
        } else {
            name.to_string()
        };
        cols.push(json!({ "id": id, "name": label, "type": col_type }));
        col_ids.push(id);
    }
    let mut rows = Vec::new();
    for line in &lines[1..] {
        let values = parse_csv_line(line);
        let mut obj = Map::new();
        for (i, cid) in col_ids.iter().enumerate() {
            let val = values.get(i).cloned().unwrap_or_default();
            obj.insert(cid.clone(), Value::String(val));
        }
        rows.push(Value::Object(obj).to_string());
    }
    let meta = json!({ "columns": cols }).to_string();
    Ok((meta, rows))
}

fn parse_checklist_lines(body: &str) -> Vec<String> {
    body.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|line| {
            let stripped = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .unwrap_or(line);
            let (done, text) = if let Some(rest) = stripped
                .strip_prefix("[x] ")
                .or_else(|| stripped.strip_prefix("[X] "))
            {
                (true, rest.trim())
            } else if let Some(rest) = stripped.strip_prefix("[ ] ") {
                (false, rest.trim())
            } else {
                (false, stripped.trim())
            };
            json!({ "text": text, "done": done, "note": "" }).to_string()
        })
        .collect()
}

fn format_card_outline(card: &NotebookCard) -> String {
    let title = if card.title.is_empty() {
        String::new()
    } else {
        format!(" \"{}\"", card.title)
    };
    let head = format!("[{}] {}{}", card.id, card.kind, title);
    match card.kind.as_str() {
        "text" | "python" => {
            let preview: String = card.body.chars().take(300).collect();
            if card.body.chars().count() > 300 {
                format!("{head}\n{preview}…")
            } else {
                format!("{head}\n{preview}")
            }
        }
        "table" | "checklist" => {
            format!("{head} — {} rows", card.row_count)
        }
        _ => format!("{head} ({})", card.kind),
    }
}

fn source_json(ctx: &ToolExecContext) -> String {
    json!({
        "kind": "chat",
        "ref": ctx.session_id,
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// notebook_list
// ---------------------------------------------------------------------------

pub struct NotebookListTool;

#[async_trait]
impl NativeTool for NotebookListTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_list",
            "List the user's Haruspex Notebooks (the Notebooks tab): id, title, tags, card count.",
            json!({
                "type": "object",
                "properties": {
                    "tag": { "type": "string", "description": "Optional tag filter." }
                }
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "notebook_list".into(),
            family: "notebooks".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let db = match require_db(ctx) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let tag = args.get("tag").and_then(Value::as_str).map(str::trim);
        match db.notebook_list(false) {
            Ok(list) => {
                let filtered: Vec<&NotebookSummary> = list
                    .iter()
                    .filter(|n| match tag {
                        Some(t) if !t.is_empty() => n.tags.iter().any(|x| x == t),
                        _ => true,
                    })
                    .take(50)
                    .collect();
                if filtered.is_empty() {
                    return ToolOutput::ok("No notebooks found.");
                }
                let lines: Vec<String> = filtered
                    .iter()
                    .map(|n| {
                        let tags = if n.tags.is_empty() {
                            String::new()
                        } else {
                            format!(" · tags: {}", n.tags.join(", "))
                        };
                        format!("{} · {}{} · {} cards", n.id, n.title, tags, n.card_count)
                    })
                    .collect();
                ToolOutput::ok(lines.join("\n"))
            }
            Err(e) => ToolOutput::err(e),
        }
    }
}

// ---------------------------------------------------------------------------
// notebook_read
// ---------------------------------------------------------------------------

pub struct NotebookReadTool;

#[async_trait]
impl NativeTool for NotebookReadTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_read",
            "Read a Haruspex Notebook by id or title. Omit `card` for an outline of all cards, or pass `card` id for full card content and table rows.",
            json!({
                "type": "object",
                "properties": {
                    "notebook": { "type": "string", "description": "Notebook id or exact title." },
                    "card": { "type": "string", "description": "Optional card id to read in full." },
                    "offset": { "type": "integer", "description": "Row offset for tables (default 0)." },
                    "limit": { "type": "integer", "description": "Max rows to return (default 100)." }
                },
                "required": ["notebook"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "notebook_read".into(),
            family: "notebooks".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let db = match require_db(ctx) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let nb_ref = args.get("notebook").and_then(Value::as_str).unwrap_or("");
        let nb = match resolve_notebook(db, nb_ref) {
            Ok(n) => n,
            Err(e) => return ToolOutput::err(e),
        };
        let detail = match db.notebook_get(&nb.id) {
            Ok(d) => d,
            Err(e) => return ToolOutput::err(e),
        };
        if let Some(card_id) = args
            .get("card")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let Some(card) = detail.cards.iter().find(|c| c.id == card_id) else {
                return ToolOutput::err(format!("No card {card_id} in notebook \"{}\".", nb.title));
            };
            if card.kind == "table" || card.kind == "checklist" {
                let offset = args.get("offset").and_then(Value::as_i64).unwrap_or(0);
                let limit = args
                    .get("limit")
                    .and_then(Value::as_i64)
                    .unwrap_or(100)
                    .clamp(1, 200);
                let rows = match db.notebook_rows_get(&card.id, offset, limit) {
                    Ok(r) => r,
                    Err(e) => return ToolOutput::err(e),
                };
                let rows_text: Vec<String> = rows
                    .iter()
                    .map(|r| format!("{}: {}", r.id, r.cells))
                    .collect();
                return ToolOutput::ok(format!(
                    "[{}] {} \"{}\"\nmeta: {}\n{}",
                    card.id,
                    card.kind,
                    card.title,
                    card.meta,
                    rows_text.join("\n")
                ));
            }
            return ToolOutput::ok(format!(
                "[{}] {} \"{}\"\n{}",
                card.id, card.kind, card.title, card.body
            ));
        }
        let head = format!(
            "Notebook \"{}\" (id {}) · link: [{}](notebook:{})",
            nb.title, nb.id, nb.title, nb.id
        );
        if detail.cards.is_empty() {
            return ToolOutput::ok(format!("{head}\n(no cards yet)"));
        }
        let cards: Vec<String> = detail.cards.iter().map(format_card_outline).collect();
        ToolOutput::ok(format!("{head}\n\n{}", cards.join("\n\n")))
    }
}

// ---------------------------------------------------------------------------
// notebook_search
// ---------------------------------------------------------------------------

pub struct NotebookSearchTool;

#[async_trait]
impl NativeTool for NotebookSearchTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_search",
            "Search across all Haruspex Notebooks by keyword.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query." },
                    "limit": { "type": "integer", "description": "Max hits (default 20)." }
                },
                "required": ["query"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "notebook_search".into(),
            family: "notebooks".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let db = match require_db(ctx) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let query = args.get("query").and_then(Value::as_str).unwrap_or("");
        let limit = args
            .get("limit")
            .and_then(Value::as_i64)
            .unwrap_or(20)
            .clamp(1, 50);
        match db.notebook_search_keyword(query, limit) {
            Ok(hits) if hits.is_empty() => {
                ToolOutput::ok(format!("No notebook matches for \"{query}\"."))
            }
            Ok(hits) => {
                let lines: Vec<String> = hits
                    .iter()
                    .map(|h| {
                        format!(
                            "[{}] {} (card {}): {}",
                            h.notebook_id,
                            h.notebook_title,
                            h.card_id.as_deref().unwrap_or("-"),
                            h.snippet
                        )
                    })
                    .collect();
                ToolOutput::ok(lines.join("\n"))
            }
            Err(e) => ToolOutput::err(e),
        }
    }
}

// ---------------------------------------------------------------------------
// notebook_create
// ---------------------------------------------------------------------------

pub struct NotebookCreateTool;

#[async_trait]
impl NativeTool for NotebookCreateTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_create",
            "Create a new Haruspex Notebook (visible in the Notebooks tab). Follow up with `notebook_add_card` to add text, table, or checklist cards.",
            json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Title of the new notebook." },
                    "tags": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional tags."
                    }
                },
                "required": ["title"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "notebook_create".into(),
            family: "notebooks".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let db = match require_db(ctx) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let tags: Vec<String> = args
            .get("tags")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::trim))
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        match db.notebook_create(title, &tags) {
            Ok(nb) => ToolOutput::ok(format!(
                "Created notebook \"{}\" (id {}). Link: [{}](notebook:{})",
                nb.title, nb.id, nb.title, nb.id
            )),
            Err(e) => ToolOutput::err(e),
        }
    }
}

// ---------------------------------------------------------------------------
// notebook_add_card
// ---------------------------------------------------------------------------

pub struct NotebookAddCardTool;

#[async_trait]
impl NativeTool for NotebookAddCardTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_add_card",
            "Add a card to a Haruspex Notebook. Supports `text` (Markdown body), `table` (CSV in `body` with header row and data rows), `checklist` (newline-separated items in `body`), and `python` (Python code in `body`).",
            json!({
                "type": "object",
                "properties": {
                    "notebook": { "type": "string", "description": "Notebook id or exact title." },
                    "kind": {
                        "type": "string",
                        "enum": ["text", "table", "checklist", "python"],
                        "description": "Card kind."
                    },
                    "title": { "type": "string", "description": "Optional card heading." },
                    "body": {
                        "type": "string",
                        "description": "Card content: Markdown for `text`, CSV (header row + data rows) for `table`, newline items for `checklist`, code for `python`."
                    },
                    "after_card_id": { "type": "string", "description": "Optional card id to insert after." }
                },
                "required": ["notebook", "kind", "body"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "notebook_add_card".into(),
            family: "notebooks".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let db = match require_db(ctx) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let nb_ref = args.get("notebook").and_then(Value::as_str).unwrap_or("");
        let nb = match resolve_notebook(db, nb_ref) {
            Ok(n) => n,
            Err(e) => return ToolOutput::err(e),
        };
        let kind = args.get("kind").and_then(Value::as_str).unwrap_or("text");
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let body = args.get("body").and_then(Value::as_str).unwrap_or("");
        let after = args.get("after_card_id").and_then(Value::as_str);

        let new_card = match kind {
            "text" | "python" => NewCard {
                kind: kind.to_string(),
                title,
                body: body.to_string(),
                meta: "{}".to_string(),
                rows: None,
            },
            "table" => match parse_table_csv(body) {
                Ok((meta, rows)) => NewCard {
                    kind: "table".to_string(),
                    title,
                    body: String::new(),
                    meta,
                    rows: Some(rows),
                },
                Err(e) => return ToolOutput::err(e),
            },
            "checklist" => NewCard {
                kind: "checklist".to_string(),
                title,
                body: String::new(),
                meta: "{}".to_string(),
                rows: Some(parse_checklist_lines(body)),
            },
            other => {
                return ToolOutput::err(format!(
                    "Unsupported card kind \"{other}\". Use text, table, checklist, or python."
                ));
            }
        };

        let src = source_json(ctx);
        match db.notebook_card_add(&nb.id, after, &new_card, &src) {
            Ok(card) => ToolOutput::ok(format!(
                "Added {} card \"{}\" (id {}) to notebook \"{}\" ([{}](notebook:{})).",
                card.kind, card.title, card.id, nb.title, nb.title, nb.id
            )),
            Err(e) => ToolOutput::err(e),
        }
    }
}

// ---------------------------------------------------------------------------
// notebook_edit_card
// ---------------------------------------------------------------------------

pub struct NotebookEditCardTool;

#[async_trait]
impl NativeTool for NotebookEditCardTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_edit_card",
            "Update the title or body of an existing Haruspex Notebook card.",
            json!({
                "type": "object",
                "properties": {
                    "card_id": { "type": "string", "description": "Card id to update." },
                    "title": { "type": "string", "description": "New card title." },
                    "body": { "type": "string", "description": "New card body." }
                },
                "required": ["card_id"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "notebook_edit_card".into(),
            family: "notebooks".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let db = match require_db(ctx) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let card_id = args.get("card_id").and_then(Value::as_str).unwrap_or("");
        let existing = match db.notebook_card_get(card_id) {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(e),
        };
        let title = args.get("title").and_then(Value::as_str);
        let body = args.get("body").and_then(Value::as_str);
        let src = source_json(ctx);
        match db.notebook_card_update(card_id, existing.version, title, body, None, &src) {
            Ok(c) => ToolOutput::ok(format!("Updated card \"{}\" (id {}).", c.title, c.id)),
            Err(e) => ToolOutput::err(e),
        }
    }
}

// ---------------------------------------------------------------------------
// notebook_delete_card
// ---------------------------------------------------------------------------

pub struct NotebookDeleteCardTool;

#[async_trait]
impl NativeTool for NotebookDeleteCardTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_delete_card",
            "Move a Haruspex Notebook card to trash.",
            json!({
                "type": "object",
                "properties": {
                    "card_id": { "type": "string", "description": "Card id to delete." }
                },
                "required": ["card_id"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "notebook_delete_card".into(),
            family: "notebooks".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let db = match require_db(ctx) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let card_id = args.get("card_id").and_then(Value::as_str).unwrap_or("");
        match db.notebook_card_set_deleted(card_id, true) {
            Ok(()) => ToolOutput::ok(format!("Deleted card {card_id}.")),
            Err(e) => ToolOutput::err(e),
        }
    }
}
