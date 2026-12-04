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

fn parse_numeric(raw: &str) -> Option<f64> {
    let cleaned = raw.trim().replace([',', ' '], "");
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok().filter(|n| n.is_finite())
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
    let parsed_rows: Vec<Vec<String>> = lines[1..].iter().map(|l| parse_csv_line(l)).collect();
    let mut cols = Vec::new();
    let mut col_ids = Vec::new();
    let mut col_types = Vec::new();
    for (i, raw) in headers.iter().enumerate() {
        let id = format!("c{i}");
        let (name, explicit_type) = match raw.rsplit_once(':') {
            Some((n, t))
                if matches!(
                    t.trim(),
                    "text" | "number" | "currency" | "date" | "checkbox" | "url" | "status"
                ) =>
            {
                (n.trim(), Some(t.trim()))
            }
            _ => (raw.trim(), None),
        };
        let col_type = if let Some(t) = explicit_type {
            t
        } else {
            let non_empty: Vec<&str> = parsed_rows
                .iter()
                .filter_map(|r| r.get(i).map(|s| s.trim()))
                .filter(|s| !s.is_empty())
                .collect();
            if !non_empty.is_empty() && non_empty.iter().all(|s| parse_numeric(s).is_some()) {
                "number"
            } else {
                "text"
            }
        };
        let label = if name.is_empty() {
            format!("Column {}", i + 1)
        } else {
            name.to_string()
        };
        cols.push(json!({ "id": id, "name": label, "type": col_type }));
        col_ids.push(id);
        col_types.push(col_type);
    }
    let mut rows = Vec::new();
    for values in &parsed_rows {
        let mut obj = Map::new();
        for (i, cid) in col_ids.iter().enumerate() {
            let val = values.get(i).map(String::as_str).unwrap_or("");
            let cell = if matches!(col_types[i], "number" | "currency") {
                parse_numeric(val)
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .unwrap_or_else(|| Value::String(val.to_string()))
            } else {
                Value::String(val.to_string())
            };
            obj.insert(cid.clone(), cell);
        }
        rows.push(Value::Object(obj).to_string());
    }
    let meta = json!({ "columns": cols }).to_string();
    Ok((meta, rows))
}

fn build_chart_meta(db: &Database, notebook_id: &str, chart_arg: &Value) -> Result<String, String> {
    let detail = db.notebook_get(notebook_id)?;
    let tables: Vec<&NotebookCard> = detail
        .cards
        .iter()
        .filter(|c| c.kind == "table" && c.deleted_at.is_none())
        .collect();
    if tables.is_empty() {
        return Err("This notebook has no table card to chart; add a `table` card first.".into());
    }
    let table_ref = chart_arg
        .get("table")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let table = if table_ref.is_empty() {
        *tables.last().unwrap()
    } else {
        tables
            .iter()
            .copied()
            .find(|t| t.id == table_ref)
            .or_else(|| {
                tables
                    .iter()
                    .copied()
                    .find(|t| t.title.trim().eq_ignore_ascii_case(table_ref))
            })
            .ok_or_else(|| {
                let avail: Vec<String> = tables
                    .iter()
                    .map(|t| format!("{} \"{}\"", t.id, t.title))
                    .collect();
                format!(
                    "No table \"{table_ref}\" in this notebook. Available tables: {}.",
                    avail.join(", ")
                )
            })?
    };

    let meta_val: Value = serde_json::from_str(&table.meta).unwrap_or(json!({}));
    let cols: Vec<(String, String, String)> = meta_val
        .get("columns")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let id = c.get("id")?.as_str()?.to_string();
                    let name = c.get("name")?.as_str()?.to_string();
                    let ty = c
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("text")
                        .to_string();
                    Some((id, name, ty))
                })
                .collect()
        })
        .unwrap_or_default();

    let find_col = |q: &str| -> Option<(String, String)> {
        let q = q.trim();
        cols.iter()
            .find(|(id, name, _)| id == q || name.eq_ignore_ascii_case(q))
            .map(|(id, name, _)| (id.clone(), name.clone()))
    };

    let chart_type = chart_arg
        .get("type")
        .and_then(Value::as_str)
        .filter(|t| matches!(*t, "bar" | "line" | "pie" | "scatter" | "bubble"))
        .unwrap_or("bar");

    let mut inputs = Map::new();
    let mut names = Map::new();
    if let Some(raw_inputs) = chart_arg.get("inputs").and_then(Value::as_object) {
        for (k, v) in raw_inputs {
            let key = if k == "value" && matches!(chart_type, "bar" | "line") {
                "values"
            } else if k == "values" && chart_type == "pie" {
                "value"
            } else {
                k.as_str()
            };
            let is_many = key == "values";
            let raw_list: Vec<String> = match v {
                Value::String(s) => s
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect(),
                Value::Array(arr) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
                _ => Vec::new(),
            };
            let mut resolved_ids = Vec::new();
            for col_q in raw_list {
                if let Some((cid, cname)) = find_col(&col_q) {
                    names.insert(cid.clone(), Value::String(cname));
                    resolved_ids.push(cid);
                }
            }
            if is_many && !resolved_ids.is_empty() {
                inputs.insert(
                    key.to_string(),
                    Value::Array(resolved_ids.into_iter().map(Value::String).collect()),
                );
            } else if let Some(first) = resolved_ids.into_iter().next() {
                inputs.insert(key.to_string(), Value::String(first));
            }
        }
    }

    // Auto-fill sensible defaults if the model omitted inputs.
    if inputs.is_empty() {
        let first_label = cols
            .iter()
            .find(|(_, _, t)| matches!(t.as_str(), "text" | "status" | "date" | "checkbox"))
            .or_else(|| cols.first());
        let first_num = cols
            .iter()
            .find(|(_, _, t)| matches!(t.as_str(), "number" | "currency"));
        if let Some((cid, cname, _)) = first_label {
            names.insert(cid.clone(), Value::String(cname.clone()));
            inputs.insert("label".into(), Value::String(cid.clone()));
        }
        if let Some((cid, cname, _)) = first_num {
            names.insert(cid.clone(), Value::String(cname.clone()));
            if chart_type == "pie" {
                inputs.insert("value".into(), Value::String(cid.clone()));
            } else {
                inputs.insert("values".into(), json!([cid]));
            }
        }
    }

    let group_raw = chart_arg
        .get("group")
        .and_then(Value::as_str)
        .unwrap_or("none");
    let group_on = matches!(group_raw, "sum" | "average" | "count" | "min" | "max");
    let summary = if group_on { group_raw } else { "sum" };
    let dates = chart_arg
        .get("dates")
        .and_then(Value::as_str)
        .filter(|d| matches!(*d, "day" | "week" | "month" | "year"))
        .unwrap_or("month");

    Ok(json!({
        "table": table.id,
        "type": chart_type,
        "inputs": inputs,
        "group": { "on": group_on, "summary": summary, "dates": dates },
        "names": names,
        "tableTitle": table.title,
    })
    .to_string())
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
            "Add a card to a Haruspex Notebook. Supports `text` (Markdown body), `table` (CSV in `body` with header row and data rows), `chart` (draws a bar/line/pie/scatter/bubble chart from an existing `table` card in the same notebook via `chart`), `checklist` (newline-separated items in `body`), and `python` (Python code in `body`).",
            json!({
                "type": "object",
                "properties": {
                    "notebook": { "type": "string", "description": "Notebook id or exact title." },
                    "kind": {
                        "type": "string",
                        "enum": ["text", "table", "chart", "checklist", "python"],
                        "description": "Card kind."
                    },
                    "title": { "type": "string", "description": "Optional card heading." },
                    "body": {
                        "type": "string",
                        "description": "Card content: Markdown for `text`, CSV (header row + data rows) for `table`, newline items for `checklist`, code for `python`. Omit for `chart`."
                    },
                    "chart": {
                        "type": "object",
                        "description": "Required for `kind: \"chart\"`: configures which table card in this notebook to plot and how.",
                        "properties": {
                            "table": { "type": "string", "description": "Table card id or exact title (defaults to the most recent table card)." },
                            "type": { "type": "string", "enum": ["bar", "line", "pie", "scatter", "bubble"], "description": "Chart type (default bar)." },
                            "inputs": {
                                "type": "object",
                                "description": "Map of chart inputs to column names, e.g. {\"label\": \"Family\", \"values\": [\"Species\"]} for bar/line, {\"label\": \"Family\", \"value\": \"Species\"} for pie, or {\"x\": \"ColA\", \"y\": \"ColB\"} for scatter."
                            },
                            "group": { "type": "string", "enum": ["none", "sum", "average", "count", "min", "max"] },
                            "dates": { "type": "string", "enum": ["day", "week", "month", "year"] }
                        }
                    },
                    "after_card_id": { "type": "string", "description": "Optional card id to insert after." }
                },
                "required": ["notebook", "kind"]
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
            "chart" => {
                let chart_arg = args.get("chart").cloned().unwrap_or_else(|| json!({}));
                match build_chart_meta(db, &nb.id, &chart_arg) {
                    Ok(meta) => NewCard {
                        kind: "chart".to_string(),
                        title,
                        body: String::new(),
                        meta,
                        rows: None,
                    },
                    Err(e) => return ToolOutput::err(e),
                }
            }
            "checklist" => NewCard {
                kind: "checklist".to_string(),
                title,
                body: String::new(),
                meta: "{}".to_string(),
                rows: Some(parse_checklist_lines(body)),
            },
            other => {
                return ToolOutput::err(format!(
                    "Unsupported card kind \"{other}\". Use text, table, chart, checklist, or python."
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

pub struct NotebookMoveCardTool;

#[async_trait]
impl NativeTool for NotebookMoveCardTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_move_card",
            "Reorder a card within its notebook, placing it right after another card (or at the top when after_card_id is omitted).",
            json!({
                "type": "object",
                "properties": {
                    "card_id": { "type": "string" },
                    "after_card_id": { "type": "string", "description": "Card id to place this card after; omit to move first" }
                },
                "required": ["card_id"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "notebook_move_card".into(),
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
        let Some(card_id) = args.get("card_id").and_then(Value::as_str) else {
            return ToolOutput::err("Error: missing required argument 'card_id'");
        };
        let after = args.get("after_card_id").and_then(Value::as_str);
        match db.notebook_card_move(card_id, after) {
            Ok(()) => ToolOutput::ok(format!("Moved card {card_id}.")),
            Err(e) => ToolOutput::err(e),
        }
    }
}

pub struct NotebookTableRowsTool;

#[async_trait]
impl NativeTool for NotebookTableRowsTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_table_rows",
            "Read or mutate rows on a notebook table card (supports action: 'get' or 'apply' with RowOp entries).",
            json!({
                "type": "object",
                "properties": {
                    "card_id": { "type": "string" },
                    "action": { "type": "string", "enum": ["get", "apply"], "description": "Default 'get' when ops is omitted" },
                    "offset": { "type": "integer" },
                    "limit": { "type": "integer" },
                    "ops": { "type": "array", "items": { "type": "object" } }
                },
                "required": ["card_id"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "notebook_table_rows".into(),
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
        let Some(card_id) = args.get("card_id").and_then(Value::as_str) else {
            return ToolOutput::err("Error: missing required argument 'card_id'");
        };
        if let Some(ops_val) = args.get("ops") {
            let ops: Vec<crate::db::notebook_rows::RowOp> =
                match serde_json::from_value(ops_val.clone()) {
                    Ok(v) => v,
                    Err(e) => return ToolOutput::err(format!("Error parsing ops: {e}")),
                };
            let card = match db.notebook_card_get(card_id) {
                Ok(c) => c,
                Err(e) => return ToolOutput::err(e),
            };
            match db.notebook_rows_apply(card_id, card.version, &ops, r#"{"kind":"agent"}"#) {
                Ok(updated) => ToolOutput::ok(format!(
                    "Updated table card {} (now {} rows, version {}).",
                    updated.id, updated.row_count, updated.version
                )),
                Err(e) => ToolOutput::err(e),
            }
        } else {
            let offset = args.get("offset").and_then(Value::as_i64).unwrap_or(0);
            let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(50);
            match db.notebook_rows_get(card_id, offset, limit) {
                Ok(rows) => ToolOutput::ok(
                    serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".into()),
                ),
                Err(e) => ToolOutput::err(e),
            }
        }
    }
}

pub struct NotebookTableColumnsTool;

#[async_trait]
impl NativeTool for NotebookTableColumnsTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "notebook_table_columns",
            "Read or update the column definitions of a notebook table card.",
            json!({
                "type": "object",
                "properties": {
                    "card_id": { "type": "string" },
                    "columns": { "type": "array", "items": { "type": "object" } }
                },
                "required": ["card_id"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "notebook_table_columns".into(),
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
        let Some(card_id) = args.get("card_id").and_then(Value::as_str) else {
            return ToolOutput::err("Error: missing required argument 'card_id'");
        };
        let card = match db.notebook_card_get(card_id) {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(e),
        };
        let mut parsed: Value = serde_json::from_str(&card.body).unwrap_or_else(|_| json!({}));
        if let Some(cols) = args.get("columns") {
            if let Some(obj) = parsed.as_object_mut() {
                obj.insert("columns".into(), cols.clone());
            }
            let body_str = serde_json::to_string(&parsed).unwrap_or_else(|_| card.body.clone());
            match db.notebook_card_update(
                card_id,
                card.version,
                None,
                Some(&body_str),
                None,
                r#"{"kind":"agent"}"#,
            ) {
                Ok(updated) => ToolOutput::ok(format!(
                    "Updated columns on card {} (version {}).",
                    updated.id, updated.version
                )),
                Err(e) => ToolOutput::err(e),
            }
        } else {
            let cols = parsed.get("columns").cloned().unwrap_or_else(|| json!([]));
            ToolOutput::ok(serde_json::to_string_pretty(&cols).unwrap_or_else(|_| "[]".into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::events::EventBus;
    use crate::secrets::SecretRedactor;
    use crate::tools::{HeadlessInteractionDelegate, NoopScreenCaptureService};
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    fn test_ctx(db: Arc<Database>) -> ToolExecContext {
        ToolExecContext {
            session_id: "nb-test".into(),
            turn_id: "t1".into(),
            profile: crate::tools::ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: None,
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            screen: Arc::new(NoopScreenCaptureService),
            db: Some(db),
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            cancel: CancellationToken::new(),
        }
    }

    #[tokio::test]
    async fn notebook_tools_crud_table_csv_and_chart_card() {
        let db = Arc::new(Database::open_in_memory());
        let ctx = test_ctx(db.clone());

        let created = NotebookCreateTool
            .execute(json!({ "title": "Whales", "tags": ["marine"] }), &ctx)
            .await;
        assert!(!created.is_error, "{}", created.content);
        let listed = NotebookListTool.execute(json!({}), &ctx).await;
        assert!(listed.content.contains("Whales"));

        let nbs = db.notebook_list(false).unwrap();
        let nb_id = nbs[0].id.clone();

        let text_card = NotebookAddCardTool
            .execute(
                json!({
                    "notebook": nb_id,
                    "kind": "text",
                    "title": "Overview",
                    "body": "Baleen whales are huge."
                }),
                &ctx,
            )
            .await;
        assert!(!text_card.is_error, "{}", text_card.content);

        let table_card = NotebookAddCardTool
            .execute(
                json!({
                    "notebook": nb_id,
                    "kind": "table",
                    "title": "Species",
                    "body": "Species,Length_m\nBlue Whale,30\nFin Whale,25\n"
                }),
                &ctx,
            )
            .await;
        assert!(!table_card.is_error, "{}", table_card.content);

        let detail = db.notebook_get(&nb_id).unwrap();
        let tbl = detail.cards.iter().find(|c| c.kind == "table").unwrap();
        assert!(tbl.meta.contains("\"number\""), "meta={}", tbl.meta);

        let chart_card = NotebookAddCardTool
            .execute(
                json!({
                    "notebook": nb_id,
                    "kind": "chart",
                    "title": "Lengths",
                    "source_card_id": tbl.id,
                    "chart_type": "bar",
                    "x_column": "Species",
                    "y_columns": ["Length_m"]
                }),
                &ctx,
            )
            .await;
        assert!(!chart_card.is_error, "{}", chart_card.content);

        let read_out = NotebookReadTool
            .execute(json!({ "notebook": nb_id }), &ctx)
            .await;
        assert!(
            read_out.content.contains("Baleen whales"),
            "{}",
            read_out.content
        );
        assert!(read_out.content.contains("Species"), "{}", read_out.content);

        let search_out = NotebookSearchTool
            .execute(json!({ "query": "Baleen" }), &ctx)
            .await;
        assert!(search_out.content.contains("Overview"));

        let text_id = detail
            .cards
            .iter()
            .find(|c| c.kind == "text")
            .unwrap()
            .id
            .clone();
        let edited = NotebookEditCardTool
            .execute(
                json!({ "card_id": text_id, "title": "Summary", "body": "Updated." }),
                &ctx,
            )
            .await;
        assert!(!edited.is_error, "{}", edited.content);

        let deleted = NotebookDeleteCardTool
            .execute(json!({ "card_id": text_id }), &ctx)
            .await;
        assert!(!deleted.is_error, "{}", deleted.content);
    }
}
