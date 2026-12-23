//! How the notebook tools show notebooks to a model and read its edits:
//! outlines, tables as CSV with a `row_id` column, and the small text formats
//! (`row_id: Column=value`, checklist `[x]` lines) the tools take.
//!
//! Ported from `src/lib/notebooks/{columns,csv}.ts` and
//! `src/lib/agent/tools/_notebookFormat.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::db::notebook_rows::RowOp;
use crate::db::notebooks::{NotebookCard, NotebookRow};

const OUTLINE_TEXT: usize = 300;
const OUTLINE_ROWS: usize = 10;
/// The most rows `notebook_read` returns at a time.
pub(super) const PAGE_ROWS: i64 = 100;

pub(super) const COLUMN_TYPES: &[&str] = &[
    "text", "number", "currency", "url", "date", "checkbox", "status",
];

/// One column of a table card.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Column {
    pub id: String,
    pub name: String,
    pub kind: String,
    /// What the column's stored JSON holds beyond id, name and type
    /// (a currency code, a status column's options).
    pub rest: Map<String, Value>,
}

impl Column {
    pub fn new(id: &str, name: &str, kind: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            rest: Map::new(),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut out = self.rest.clone();
        out.insert("id".into(), json!(self.id));
        out.insert("name".into(), json!(self.name));
        out.insert("type".into(), json!(self.kind));
        Value::Object(out)
    }
}

fn pattern(cell: &'static OnceLock<Regex>, source: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(source).expect("valid pattern"))
}

/// A table card's columns from its meta, tolerating anything malformed.
pub(super) fn columns_of(meta: &str) -> Vec<Column> {
    let meta: Value = serde_json::from_str(meta).unwrap_or(Value::Null);
    meta.get("columns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let obj = c.as_object()?;
            let id = obj.get("id")?.as_str()?.to_string();
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let kind = obj
                .get("type")
                .and_then(Value::as_str)
                .filter(|t| COLUMN_TYPES.contains(t))
                .unwrap_or("text")
                .to_string();
            let mut rest = obj.clone();
            for key in ["id", "name", "type"] {
                rest.remove(key);
            }
            Some(Column {
                id,
                name,
                kind,
                rest,
            })
        })
        .collect()
}

fn checklist_columns() -> Vec<Column> {
    vec![
        Column::new("text", "text", "text"),
        Column::new("done", "done", "checkbox"),
        Column::new("note", "note", "text"),
    ]
}

pub(super) fn columns_for(card: &NotebookCard) -> Vec<Column> {
    if card.kind == "checklist" {
        checklist_columns()
    } else {
        columns_of(&card.meta)
    }
}

pub(super) fn cells_of(row: &NotebookRow) -> Map<String, Value> {
    serde_json::from_str(&row.cells).unwrap_or_default()
}

// ── Cells ────────────────────────────────────────────────────────────────

/// The codes read as money; any other three letters are part of the text.
const CURRENCY_CODES: &[&str] = &[
    "USD", "EUR", "GBP", "JPY", "INR", "CAD", "AUD", "NZD", "CHF", "CNY", "HKD", "SGD", "TWD",
    "KRW", "THB", "MYR", "IDR", "PHP", "VND", "SEK", "NOK", "DKK", "ISK", "PLN", "CZK", "HUF",
    "RON", "BGN", "TRY", "UAH", "ILS", "AED", "SAR", "EGP", "ZAR", "NGN", "KES", "BRL", "MXN",
    "ARS", "CLP", "COP", "PEN",
];

/// The currency a sign stands for ($ and ¥ are shared; the commonest wins).
fn sign_currency(sign: &str) -> Option<String> {
    let code = match sign {
        "$" => "USD",
        "€" => "EUR",
        "£" => "GBP",
        "¥" => "JPY",
        "₹" => "INR",
        _ => return None,
    };
    Some(code.to_string())
}

/// `raw` without its currency sign or code, and the currency that named.
fn split_currency(raw: &str) -> (String, Option<String>) {
    static CODE: OnceLock<Regex> = OnceLock::new();
    static SIGN: OnceLock<Regex> = OnceLock::new();
    static AFTER: OnceLock<Regex> = OnceLock::new();
    let mut amount = raw.trim().to_string();
    let mut currency = None;
    if let Some(m) =
        pattern(&CODE, r"(?i)^([A-Z]{3})\s*([-+.0-9$€£¥₹].*)$").captures(&amount.clone())
    {
        let code = m[1].to_uppercase();
        if CURRENCY_CODES.contains(&code.as_str()) {
            currency = Some(code);
            amount = m[2].to_string();
        }
    }
    if let Some(m) = pattern(&SIGN, r"^([-+]?)\s*([$€£¥₹])\s*(.*)$").captures(&amount.clone())
    {
        currency = currency.or_else(|| sign_currency(&m[2]));
        amount = format!("{}{}", &m[1], &m[3]);
    } else if let Some(m) = pattern(&AFTER, r"^(.*?)\s*([$€£¥₹])$").captures(&amount.clone())
    {
        currency = currency.or_else(|| sign_currency(&m[2]));
        amount = m[1].to_string();
    }
    (amount, currency)
}

/// A number in `raw`, allowing currency signs, thousands commas and spaces.
/// `None` when a number couldn't hold what was written: a leading zero (a ZIP
/// code) or more than 15 digits (a long ID). `columns.ts` has the same rules;
/// change both.
fn parse_number(raw: &str) -> Option<f64> {
    static NUMBER: OnceLock<Regex> = OnceLock::new();
    let (amount, _) = split_currency(raw);
    // Sign, whole part (its thousands split by commas or spaces), fraction, exponent.
    let m = pattern(
        &NUMBER,
        r"(?i)^([-+]?)\s*([0-9]{1,3}(?:,[0-9]{3})+|[0-9]{1,3}(?:\s[0-9]{3})+|[0-9]*)(\.[0-9]*)?(e[-+]?[0-9]+)?\s*%?$",
    )
    .captures(&amount)?;
    let part = |i: usize| m.get(i).map_or("", |p| p.as_str());
    let whole: String = part(2).chars().filter(char::is_ascii_digit).collect();
    let fraction = part(3);
    if whole.is_empty() && fraction.len() < 2 {
        return None;
    }
    if (whole.len() > 1 && whole.starts_with('0')) || whole.len() > 15 {
        return None;
    }
    format!("{}{whole}{fraction}{}", part(1), part(4))
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
}

/// An ISO date (YYYY-MM-DD) from `raw`, or `None`.
fn parse_date(raw: &str) -> Option<String> {
    let t = raw.trim();
    for format in [
        "%Y-%m-%d",
        "%Y/%m/%d",
        "%b %d %Y",
        "%B %d %Y",
        "%b %d, %Y",
        "%B %d, %Y",
        "%d %b %Y",
        "%d %B %Y",
    ] {
        if let Ok(date) = chrono::NaiveDate::parse_from_str(t, format) {
            return Some(date.format("%Y-%m-%d").to_string());
        }
    }
    None
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_lowercase().as_str() {
        "true" | "yes" | "y" | "x" | "✓" | "✔" | "1" | "done" | "[x]" => Some(true),
        "false" | "no" | "n" | "" | "0" | "[ ]" => Some(false),
        _ => None,
    }
}

fn number_value(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

/// `raw` as `column` stores it: a number, ISO date, boolean, URL or text.
/// What doesn't parse comes back as the trimmed text.
pub(super) fn parse_cell(column: &Column, raw: &str) -> Value {
    let t = raw.trim();
    match column.kind.as_str() {
        "number" | "currency" => parse_number(t).map_or_else(|| json!(t), number_value),
        "date" => json!(parse_date(t).unwrap_or_else(|| t.to_string())),
        "checkbox" => parse_bool(t).map_or_else(|| json!(t), Value::Bool),
        "url" if t.to_lowercase().starts_with("www.") => json!(format!("https://{t}")),
        _ => json!(t),
    }
}

/// A value as an editor or CSV shows it: no thousands separators or symbols.
pub(super) fn raw_cell(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// The one currency the samples name, or `None` when they name none or several.
fn infer_currency(samples: &[&str]) -> Option<String> {
    let named: HashSet<String> = samples.iter().filter_map(|s| split_currency(s).1).collect();
    if named.len() == 1 {
        named.into_iter().next()
    } else {
        None
    }
}

/// The likeliest type for a column of sample values (text unless all agree).
fn infer_type(samples: &[&str]) -> &'static str {
    static URL: OnceLock<Regex> = OnceLock::new();
    static CODE_LIKE: OnceLock<Regex> = OnceLock::new();
    static ISO: OnceLock<Regex> = OnceLock::new();
    let vals: Vec<&str> = samples
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if vals.is_empty() {
        return "text";
    }
    let all = |pred: &dyn Fn(&str) -> bool| vals.iter().all(|v| pred(v));
    if all(&|s| pattern(&URL, r"(?i)^(https?://|www\.)\S+$").is_match(s)) {
        return "url";
    }
    if all(&|s| parse_number(s).is_some()) {
        if infer_currency(&vals).is_some() {
            return "currency";
        }
        // Several currencies in one column would lose which is which, and
        // `+15550101234`, `555 010` or `12E4` is as likely a code as a number.
        let code_like = pattern(&CODE_LIKE, r"(?i)^\+[0-9]{7,}$|[0-9] [0-9]|^[0-9]+e[0-9]+$");
        if vals
            .iter()
            .any(|s| split_currency(s).1.is_some() || code_like.is_match(s))
        {
            return "text";
        }
        return "number";
    }
    if all(&|s| pattern(&ISO, r"^\d{4}-\d{2}-\d{2}$").is_match(s)) {
        return "date";
    }
    if all(&|s| {
        matches!(
            s.to_lowercase().as_str(),
            "true" | "false" | "yes" | "no" | "✓" | "✔"
        )
    }) {
        return "checkbox";
    }
    "text"
}

// ── CSV ──────────────────────────────────────────────────────────────────

/// Parse CSV text into rows of fields (RFC 4180: quoted fields, doubled
/// quotes, newlines inside quotes, a leading BOM ignored). Blank lines are
/// skipped.
pub(super) fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let src: Vec<char> = text.trim_start_matches('\u{feff}').chars().collect();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut i = 0;
    fn end_row(rows: &mut Vec<Vec<String>>, row: &mut Vec<String>, field: &mut String) {
        row.push(std::mem::take(field));
        if !(row.len() == 1 && row[0].is_empty()) {
            rows.push(std::mem::take(row));
        } else {
            row.clear();
        }
    }
    while i < src.len() {
        let ch = src[i];
        if quoted {
            if ch == '"' {
                if src.get(i + 1) == Some(&'"') {
                    field.push('"');
                    i += 2;
                    continue;
                }
                quoted = false;
            } else {
                field.push(ch);
            }
            i += 1;
            continue;
        }
        match ch {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {
                if src.get(i + 1) == Some(&'\n') {
                    i += 1;
                }
                end_row(&mut rows, &mut row, &mut field);
            }
            '\n' => end_row(&mut rows, &mut row, &mut field),
            other => field.push(other),
        }
        i += 1;
    }
    if !field.is_empty() || !row.is_empty() {
        end_row(&mut rows, &mut row, &mut field);
    }
    rows
}

fn quote(field: &str) -> String {
    let needs = field.contains(['"', ',', '\r', '\n'])
        || field.starts_with(char::is_whitespace)
        || field.ends_with(char::is_whitespace);
    if needs {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// Rows of fields as CSV text, one `\n` per row.
pub(super) fn write_csv(rows: &[Vec<String>]) -> String {
    rows.iter()
        .map(|r| r.iter().map(|f| quote(f)).collect::<Vec<_>>().join(","))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A short column id from a name, unique among `taken`.
pub(super) fn column_id(name: &str, taken: &mut HashSet<String>) -> String {
    static OTHER: OnceLock<Regex> = OnceLock::new();
    let lowered = name.to_lowercase();
    let slug = pattern(&OTHER, r"[^a-z0-9]+").replace_all(&lowered, "_");
    let base: String = slug.trim_matches('_').chars().take(24).collect();
    let base = if base.is_empty() {
        "col".to_string()
    } else {
        base
    };
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id) {
        id = format!("{base}_{n}");
        n += 1;
    }
    taken.insert(id.clone());
    id
}

/// `Price:currency` → name Price, type currency; an unknown type stays in
/// the name.
pub(super) fn split_header(header: &str) -> (String, Option<String>) {
    static TYPED: OnceLock<Regex> = OnceLock::new();
    let trimmed = header.trim();
    if let Some(found) = pattern(&TYPED, r"(?i)^(.*?):\s*([a-z]+)\s*$").captures(trimmed) {
        let kind = found[2].to_lowercase();
        if COLUMN_TYPES.contains(&kind.as_str()) {
            let name = found[1].trim();
            let name = if name.is_empty() { "Column" } else { name };
            return (name.to_string(), Some(kind));
        }
    }
    (trimmed.to_string(), None)
}

/// Refuse CSV rows with more fields than the header: an unquoted comma in a
/// value split it, and adding it would shift text into the wrong columns.
/// Trailing empty fields (a trailing comma) are fine.
pub(super) fn check_csv_widths(header: &[String], body: &[Vec<String>]) -> Result<(), String> {
    let bad: Vec<String> = body
        .iter()
        .enumerate()
        .filter(|(_, fields)| {
            fields
                .iter()
                .skip(header.len())
                .any(|f| !f.trim().is_empty())
        })
        .map(|(i, fields)| format!("row {} has {} fields", i + 1, fields.len()))
        .collect();
    if bad.is_empty() {
        return Ok(());
    }
    let shown = if bad.len() > 5 {
        let mut first: Vec<String> = bad[..5].to_vec();
        first.push(format!("{} more", bad.len() - 5));
        first
    } else {
        bad
    };
    Err(format!(
        "The header has {} columns, but {}. A value with a comma needs quotes: \"Paris, France\". Nothing was changed.",
        header.len(),
        shown.join(", ")
    ))
}

/// A table card's meta and rows from CSV (typed `Name:type` headers allowed;
/// an untyped column takes the type its first 50 values agree on).
pub(super) fn table_from_csv(csv: &str) -> Result<(String, Vec<String>), String> {
    let parsed = parse_csv(csv);
    let Some((header, body)) = parsed.split_first() else {
        return Err("The CSV needs a header row.".into());
    };
    check_csv_widths(header, body)?;
    let mut taken = HashSet::new();
    let columns: Vec<Column> = header
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let fallback = format!("Column {}", i + 1);
            let (name, kind) = split_header(if h.is_empty() { &fallback } else { h });
            let samples: Vec<&str> = body
                .iter()
                .take(50)
                .map(|r| r.get(i).map_or("", String::as_str))
                .collect();
            let kind = kind.unwrap_or_else(|| infer_type(&samples).to_string());
            let id = column_id(if name.is_empty() { &fallback } else { &name }, &mut taken);
            let mut column = Column::new(&id, &name, &kind);
            if kind == "currency" {
                if let Some(code) = infer_currency(&samples) {
                    column.rest.insert("currency".into(), json!(code));
                }
            }
            column
        })
        .collect();
    let rows = body
        .iter()
        .map(|r| {
            let mut cells = Map::new();
            for (i, c) in columns.iter().enumerate() {
                let raw = r.get(i).map_or("", String::as_str);
                if !raw.is_empty() {
                    cells.insert(c.id.clone(), parse_cell(c, raw));
                }
            }
            Value::Object(cells).to_string()
        })
        .collect();
    let meta = json!({ "columns": columns.iter().map(Column::to_json).collect::<Vec<_>>() });
    Ok((meta.to_string(), rows))
}

/// Checklist `items`: one per line, `[x] ` for done.
pub(super) fn checklist_rows(items: &str) -> Vec<String> {
    static BULLET: OnceLock<Regex> = OnceLock::new();
    static BOX: OnceLock<Regex> = OnceLock::new();
    items
        .lines()
        .map(|l| pattern(&BULLET, r"^\s*[-*]\s*").replace(l, "").into_owned())
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            match pattern(&BOX, r"^\s*\[([ xX✓])\]\s*(.*)$").captures(&l) {
                Some(m) => json!({ "text": m[2].trim(), "done": &m[1] != " " }),
                None => json!({ "text": l.trim(), "done": false }),
            }
            .to_string()
        })
        .collect()
}

// ── What a model reads ───────────────────────────────────────────────────

/// Rows as CSV with a `row_id` first column and `Name:type` headers.
pub(super) fn rows_to_csv(card: &NotebookCard, rows: &[NotebookRow]) -> String {
    let cols = columns_for(card);
    let mut out = vec![std::iter::once("row_id".to_string())
        .chain(cols.iter().map(|c| format!("{}:{}", c.name, c.kind)))
        .collect::<Vec<_>>()];
    for row in rows {
        let cells = cells_of(row);
        out.push(
            std::iter::once(row.id.clone())
                .chain(cols.iter().map(|c| raw_cell(cells.get(&c.id))))
                .collect(),
        );
    }
    write_csv(&out)
}

fn card_heading(card: &NotebookCard) -> String {
    let title = if card.title.is_empty() {
        String::new()
    } else {
        format!(" \"{}\"", card.title)
    };
    format!("[{}] {}{title}", card.id, card.kind)
}

fn file_line(card: &NotebookCard) -> String {
    let m: Value = serde_json::from_str(&card.meta).unwrap_or(Value::Null);
    format!(
        "{} ({}, {} bytes)",
        m.get("name").and_then(Value::as_str).unwrap_or("file"),
        m.get("mime")
            .and_then(Value::as_str)
            .unwrap_or("unknown type"),
        m.get("size").and_then(Value::as_i64).unwrap_or(0)
    )
}

/// The start of a long text or code body, saying how to read the rest.
fn body_start(card: &NotebookCard) -> (String, String) {
    let count = card.body.chars().count();
    if count <= OUTLINE_TEXT {
        return (card.body.clone(), String::new());
    }
    let start: String = card.body.chars().take(OUTLINE_TEXT).collect();
    (
        format!("{start}…"),
        format!(
            "\n…{} more characters; notebook_read with card=\"{}\" for all",
            count - OUTLINE_TEXT,
            card.id
        ),
    )
}

/// One card, as the outline shows it.
pub(super) fn card_outline(card: &NotebookCard) -> String {
    let head = card_heading(card);
    match card.kind.as_str() {
        "text" => {
            let (start, more) = body_start(card);
            let start = if start.is_empty() {
                "(empty)".into()
            } else {
                start
            };
            format!("{head}\n{start}{more}")
        }
        "table" | "checklist" => {
            let shown = &card.rows[..card.rows.len().min(OUTLINE_ROWS)];
            let more = if card.row_count as usize > OUTLINE_ROWS {
                format!(
                    "\n…{} more rows; notebook_read with card=\"{}\" for all",
                    card.row_count as usize - OUTLINE_ROWS,
                    card.id
                )
            } else {
                String::new()
            };
            format!(
                "{head} — {} rows\n{}{more}",
                card.row_count,
                rows_to_csv(card, shown)
            )
        }
        "python" => {
            let (start, more) = body_start(card);
            format!("{head}\n```python\n{start}\n```{more}")
        }
        "chart" => format!("{head} — a chart of table {}", chart_table(card)),
        _ => format!("{head} — {}", file_line(card)),
    }
}

fn chart_table(card: &NotebookCard) -> String {
    let m: Value = serde_json::from_str(&card.meta).unwrap_or(Value::Null);
    m.get("table")
        .and_then(Value::as_str)
        .unwrap_or("(none)")
        .to_string()
}

/// One card in full, given the page of rows read for a table.
pub(super) fn card_full(card: &NotebookCard, rows: &[NotebookRow], offset: i64) -> String {
    let head = card_heading(card);
    match card.kind.as_str() {
        "table" | "checklist" => {
            let end = offset + rows.len() as i64;
            let more = if end < card.row_count {
                format!(
                    "\nRows {}–{end} of {}; next: offset={end}.",
                    offset + 1,
                    card.row_count
                )
            } else {
                format!("\n{} rows.", card.row_count)
            };
            format!("{head}\n{}{more}", rows_to_csv(card, rows))
        }
        "text" => format!(
            "{head}\n{}",
            if card.body.is_empty() {
                "(empty)"
            } else {
                &card.body
            }
        ),
        "python" => {
            let m: Value = serde_json::from_str(&card.meta).unwrap_or(Value::Null);
            let result = match m.get("output") {
                Some(out) if out.is_object() => {
                    let text = match out.get("error").and_then(Value::as_str) {
                        Some(e) => format!("Error: {e}"),
                        None => {
                            let stdout: String = out
                                .get("stdout")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .chars()
                                .take(4000)
                                .collect();
                            if stdout.is_empty() {
                                "(no text output)".into()
                            } else {
                                stdout
                            }
                        }
                    };
                    format!("\nLast output:\n{text}")
                }
                _ => "\nNot run yet.".into(),
            };
            format!("{head}\n```python\n{}\n```{result}", card.body)
        }
        "chart" => format!(
            "{head} — a chart of table {}\n{}",
            chart_table(card),
            card.meta
        ),
        _ => format!("{head} — {}", file_line(card)),
    }
}

// ── What a model writes ──────────────────────────────────────────────────

/// "Price" → its column, by name (any case) or id.
pub(super) fn find_column<'a>(cols: &'a [Column], name: &str) -> Option<&'a Column> {
    let n = name.trim().to_lowercase();
    cols.iter()
        .find(|c| c.name.to_lowercase() == n)
        .or_else(|| cols.iter().find(|c| c.id == n))
}

pub(super) fn unknown_column(name: &str, cols: &[Column]) -> String {
    format!(
        "No column \"{name}\". Columns: {}. Add one with notebook_table_columns.",
        cols.iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

const JSON_HINT: &str =
    "If \";\" is part of a value, pass update as JSON: {\"row_id\": {\"Column\": \"value\"}}.";

/// Could this text be a column name the model meant, rather than part of a value?
fn looks_like_column_name(text: &str) -> bool {
    static NAME: OnceLock<Regex> = OnceLock::new();
    text.chars().count() <= 60 && pattern(&NAME, r"^[\p{L}\p{N} _\-/().#%&]+$").is_match(text)
}

fn set_cell(next: &mut Map<String, Value>, col: &Column, raw: &str) {
    match parse_cell(col, raw) {
        Value::String(s) if s.is_empty() => {
            next.remove(&col.id);
        }
        value => {
            next.insert(col.id.clone(), value);
        }
    }
}

/// `Price=79.99; In stock=yes` into column/value pairs. A `;` starts a new
/// pair only when a column name and `=` follow it, so values may hold `;`
/// and `=` (shell commands, prose).
fn split_assignments<'a>(
    text: &str,
    cols: &'a [Column],
    row_id: &str,
) -> Result<Vec<(&'a Column, String)>, String> {
    let mut pairs: Vec<(&Column, String)> = Vec::new();
    for part in text.split(';') {
        if part.trim().is_empty() {
            continue;
        }
        let eq = part.find('=');
        let name = eq.map_or("", |i| part[..i].trim());
        if let Some(col) = eq.and_then(|_| find_column(cols, name)) {
            pairs.push((col, part[eq.unwrap_or(0) + 1..].to_string()));
            continue;
        }
        let Some(last) = pairs.last_mut() else {
            return Err(match eq {
                None => format!("Row {row_id}: \"{}\" isn't \"Column=value\".", part.trim()),
                Some(_) => unknown_column(name, cols),
            });
        };
        if eq.is_some() && looks_like_column_name(name) {
            return Err(format!(
                "Row {row_id}: \"{name}\" after a \";\" is no column. Columns: {}. {JSON_HINT}",
                cols.iter()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        last.1.push(';');
        last.1.push_str(part);
    }
    Ok(pairs)
}

/// A row id and the cells to set on it.
type RowCells = (String, Map<String, Value>);

/// `{"row_id": {"Column": value}}`, as the model may send `update`.
fn json_updates(value: &Value) -> Result<Option<Vec<RowCells>>, String> {
    let parsed;
    let v = match value {
        Value::String(s) => {
            if !s.trim().starts_with('{') {
                return Ok(None);
            }
            parsed = serde_json::from_str::<Value>(s)
                .map_err(|e| format!("update isn't valid JSON: {e}"))?;
            &parsed
        }
        other => other,
    };
    let Some(rows) = v.as_object() else {
        return Ok(None);
    };
    rows.iter()
        .map(|(id, cells)| match cells.as_object() {
            Some(cells) => Ok((id.trim().to_string(), cells.clone())),
            None => Err(format!(
                "Row {id}: give its cells as {{\"Column\": \"value\"}}."
            )),
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// A line holding several rows, `r1: Name=a; r2: Name=b`, split before each
/// `; row_id:` that names a row of the card. Models join rows with ";" as
/// often as with a newline.
fn rows_on_one_line(line: &str, current: &HashMap<String, Map<String, Value>>) -> Vec<String> {
    static NEXT: OnceLock<Regex> = OnceLock::new();
    let mut parts = Vec::new();
    let mut start = 0;
    for found in pattern(&NEXT, r";\s*([^;:=]+?)\s*:").captures_iter(line) {
        let id = found.get(1).expect("group 1");
        if !current.contains_key(id.as_str()) {
            continue;
        }
        let whole = found.get(0).expect("group 0");
        parts.push(line[start..whole.start()].to_string());
        start = id.start();
    }
    parts.push(line[start..].to_string());
    parts
}

/// `row_id: Price=79.99; In stock=yes` lines (or the same as JSON) into
/// update ops, values parsed by column type and merged into the row's
/// current cells.
pub(super) fn parse_updates(
    update: &Value,
    cols: &[Column],
    current: &mut HashMap<String, Map<String, Value>>,
) -> Result<Vec<RowOp>, String> {
    let mut rows: Vec<(String, Vec<(&Column, String)>)> = Vec::new();
    if let Some(json) = json_updates(update)? {
        for (row_id, cells) in json {
            let mut pairs = Vec::new();
            for (name, v) in &cells {
                let col =
                    find_column(cols, name).ok_or_else(|| unknown_column(name.trim(), cols))?;
                pairs.push((col, raw_cell(Some(v))));
            }
            rows.push((row_id, pairs));
        }
    } else {
        let text = update.as_str().unwrap_or("");
        for line in text.lines().flat_map(|l| rows_on_one_line(l, current)) {
            if line.trim().is_empty() {
                continue;
            }
            let Some(colon) = line.find(':') else {
                return Err(format!(
                    "\"{}\" isn't \"row_id: Column=value\".",
                    line.trim()
                ));
            };
            let row_id = line[..colon].trim().to_string();
            let pairs = split_assignments(&line[colon + 1..], cols, &row_id)?;
            rows.push((row_id, pairs));
        }
    }
    let mut ops = Vec::new();
    for (row_id, pairs) in rows {
        let Some(cells) = current.get(&row_id) else {
            return Err(format!("No row {row_id} in this card."));
        };
        let mut next = cells.clone();
        for (col, raw) in pairs {
            set_cell(&mut next, col, &raw);
        }
        current.insert(row_id.clone(), next.clone());
        ops.push(RowOp::Update {
            row_id,
            cells: Value::Object(next).to_string(),
        });
    }
    Ok(ops)
}
