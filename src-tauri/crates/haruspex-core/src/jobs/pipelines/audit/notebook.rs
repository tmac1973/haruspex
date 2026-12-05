//! An audit run's findings as notebook cards (the window's
//! `notebookCards.ts` and `notebookMerge.ts`): a summary, a table of the
//! verified findings with a Triage column to work through, and a table of
//! the ones that weren't verified. Built from the run's stored result, never
//! by the model.
//!
//! A notebook kept up to date run after run: the summary is rewritten; each
//! finding of this run is matched to its row in the Findings table (same
//! file, a similar title or nearby lines) and the row updated, keeping its
//! Triage and any column the user added; a new finding gets a row; an open
//! finding this run didn't find is marked "Not found". The Not verified
//! table holds only this run's. Cards are found by their kind and title, so a
//! renamed one is left alone and made again.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::db::notebook_rows::RowOp;
use crate::db::notebooks::NotebookCard;
use crate::db::NewCard;
use crate::jobs::notebook_output::NotebookStep;

use super::cluster::{jaccard, normalize_file, parse_line_range, title_tokens};

pub const SUMMARY_TITLE: &str = "Audit summary";
pub const FINDINGS_TITLE: &str = "Findings";
pub const FILTERED_TITLE: &str = "Not verified";

const SEVERITIES: [&str; 4] = ["high", "medium", "low", "trivial"];
/// The Triage column's values. "Not found" is set on an open finding a later
/// run didn't find.
pub const TRIAGE: [&str; 5] = ["Open", "Fixing", "Fixed", "Won't fix", "Not found"];
const TRIAGE_OPEN: &str = "Open";
const TRIAGE_NOT_FOUND: &str = "Not found";
/// Triage values a finding that wasn't found again is marked "Not found" from.
const STILL_OPEN: [&str; 3] = ["Open", "Fixing", ""];
/// Lines a finding may move between runs and still be the same one.
const LINE_DRIFT: u64 = 10;
const TITLE_SIMILARITY: f64 = 0.5;

/// One finding as the run stores it.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub title: String,
    pub location: String,
    pub severity: String,
    pub category: Option<String>,
    pub consensus: i64,
    pub verdict: String,
    pub evidence: Option<String>,
    pub detail: Option<String>,
}

/// What an audit run stores: how many sample runs, and the findings.
pub struct AuditResult {
    pub num_runs: i64,
    pub findings: Vec<Finding>,
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(String::from)
}

/// A stored result, or `None` when it isn't an audit's.
pub fn read_result(value: &Value) -> Option<AuditResult> {
    let num_runs = value.get("numRuns")?.as_f64()? as i64;
    let findings = value
        .get("findings")?
        .as_array()?
        .iter()
        .map(|f| Finding {
            title: text(f, "title").unwrap_or_default(),
            location: text(f, "location").unwrap_or_default(),
            severity: text(f, "severity").unwrap_or_default(),
            category: text(f, "category"),
            consensus: f.get("consensus").and_then(Value::as_f64).unwrap_or(0.0) as i64,
            verdict: text(f, "verdict").unwrap_or_default(),
            evidence: text(f, "evidence"),
            detail: text(f, "detail"),
        })
        .collect();
    Some(AuditResult { num_runs, findings })
}

fn severity_rank(s: &str) -> i64 {
    match s {
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        "trivial" => 0,
        _ => -1,
    }
}

/// The verified findings and the rest, each most severe first.
pub fn split(result: &AuditResult) -> (Vec<Finding>, Vec<Finding>) {
    let order = |a: &Finding, b: &Finding| {
        severity_rank(&b.severity)
            .cmp(&severity_rank(&a.severity))
            .then(b.consensus.cmp(&a.consensus))
            .then(a.location.cmp(&b.location))
    };
    let (mut verified, mut filtered): (Vec<_>, Vec<_>) = result
        .findings
        .iter()
        .cloned()
        .partition(|f| f.verdict == "confirmed");
    verified.sort_by(order);
    filtered.sort_by(order);
    (verified, filtered)
}

/// A row's cells with its empty ones left out, as a table card stores them.
fn clean(cells: Map<String, Value>) -> Map<String, Value> {
    cells
        .into_iter()
        .filter(|(_, v)| !v.is_null() && v.as_str() != Some(""))
        .collect()
}

fn object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// The summary card's text; `last_run` adds when the run was, for a notebook
/// kept up to date.
pub fn summary_text(result: &AuditResult, last_run: Option<&str>) -> String {
    let (verified, filtered) = split(result);
    let n = result.num_runs;
    let mut out = String::new();
    if let Some(when) = last_run {
        out.push_str(&format!("Last run {when} · "));
    }
    out.push_str(&format!(
        "{n} sample run{} · **{} verified** of {} distinct · {} not verified",
        if n == 1 { "" } else { "s" },
        verified.len(),
        result.findings.len(),
        filtered.len()
    ));
    if verified.is_empty() {
        out.push_str("\n\nNo findings survived source verification.");
    }
    out
}

fn summary_card(body: String) -> NewCard {
    NewCard {
        kind: "text".into(),
        title: SUMMARY_TITLE.into(),
        body,
        meta: "{}".into(),
        rows: None,
    }
}

fn table(title: &str, columns: Value, rows: Vec<Map<String, Value>>) -> NewCard {
    NewCard {
        kind: "table".into(),
        title: title.into(),
        body: String::new(),
        meta: json!({ "columns": columns }).to_string(),
        rows: Some(
            rows.into_iter()
                .map(|r| Value::Object(clean(r)).to_string())
                .collect(),
        ),
    }
}

pub fn findings_columns() -> Value {
    json!([
        { "id": "finding", "name": "Finding", "type": "text" },
        { "id": "location", "name": "Location", "type": "text" },
        { "id": "severity", "name": "Severity", "type": "status", "options": SEVERITIES },
        { "id": "category", "name": "Category", "type": "text" },
        { "id": "runs", "name": "Runs", "type": "number" },
        { "id": "detail", "name": "Detail", "type": "text" },
        { "id": "verification", "name": "Verification", "type": "text" },
        { "id": "triage", "name": "Triage", "type": "status", "options": TRIAGE }
    ])
}

/// A verified finding's cells, without Triage: that column is the user's.
fn finding_cells(f: &Finding) -> Map<String, Value> {
    object(json!({
        "finding": f.title,
        "location": f.location,
        "severity": f.severity,
        "category": f.category,
        "runs": f.consensus,
        "detail": f.detail,
        "verification": f.evidence,
    }))
}

fn findings_card(verified: &[Finding]) -> NewCard {
    let rows = verified
        .iter()
        .map(|f| {
            let mut cells = finding_cells(f);
            cells.insert("triage".into(), json!(TRIAGE_OPEN));
            cells
        })
        .collect();
    table(FINDINGS_TITLE, findings_columns(), rows)
}

fn filtered_cells(f: &Finding) -> Map<String, Value> {
    object(json!({
        "finding": f.title,
        "location": f.location,
        "verdict": f.verdict,
        "why": f.evidence,
    }))
}

fn filtered_card(filtered: &[Finding]) -> NewCard {
    table(
        FILTERED_TITLE,
        json!([
            { "id": "finding", "name": "Finding", "type": "text" },
            { "id": "location", "name": "Location", "type": "text" },
            { "id": "verdict", "name": "Verdict", "type": "status", "options": ["refuted", "uncertain"] },
            { "id": "why", "name": "Why", "type": "text" }
        ]),
        filtered.iter().map(filtered_cells).collect(),
    )
}

/// The cards for an audit run's result; none when it has no result.
pub fn cards(value: &Value) -> Vec<NewCard> {
    let Some(result) = read_result(value) else {
        return Vec::new();
    };
    let (verified, filtered) = split(&result);
    let mut out = vec![summary_card(summary_text(&result, None))];
    if !verified.is_empty() {
        out.push(findings_card(&verified));
    }
    if !filtered.is_empty() {
        out.push(filtered_card(&filtered));
    }
    out
}

// ── A notebook kept up to date ──────────────────────────────────────────

struct Place {
    file: String,
    range: Option<(u64, u64)>,
}

/// `src/a.ts:12-40` → its file and lines. The verifier often writes more
/// after the place (`stats.js:3-9 (loop at line 5); index.js:3-8`): the first
/// file and its lines are the place, and the rest is left out.
fn place_of(location: &str) -> Place {
    static WITH_LINES: OnceLock<Regex> = OnceLock::new();
    static CUT: OnceLock<Regex> = OnceLock::new();
    let with_lines =
        WITH_LINES.get_or_init(|| Regex::new(r"^(.*?):(\d+(?:\s*[-–]\s*\d+)?)").expect("place"));
    let text = location.trim();
    if let Some(m) = with_lines.captures(text) {
        return Place {
            file: normalize_file(&m[1]),
            range: parse_line_range(Some(&m[2])),
        };
    }
    let cut = CUT.get_or_init(|| Regex::new(r"\s*[;(]|\s+-\s").expect("cut"));
    let first = cut.split(text).next().unwrap_or("");
    Place {
        file: normalize_file(first),
        range: None,
    }
}

fn near(a: Option<(u64, u64)>, b: Option<(u64, u64)>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            a.0.saturating_sub(LINE_DRIFT) <= b.1 && b.0.saturating_sub(LINE_DRIFT) <= a.1
        }
        _ => false,
    }
}

fn cell_text(cells: &Map<String, Value>, key: &str) -> String {
    match cells.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// How alike a finding and a row are; 0 when they can't be the same finding.
pub fn match_score(f: &Finding, cells: &Map<String, Value>) -> f64 {
    let a = place_of(&f.location);
    let b = place_of(&cell_text(cells, "location"));
    if a.file.is_empty() || a.file != b.file {
        return 0.0;
    }
    let sim = jaccard(
        &title_tokens(&f.title),
        &title_tokens(&cell_text(cells, "finding")),
    );
    let lines = near(a.range, b.range);
    if sim < TITLE_SIMILARITY && !lines {
        return 0.0;
    }
    sim + if lines { 0.5 } else { 0.0 }
}

struct Row {
    id: String,
    cells: Map<String, Value>,
}

fn rows_of(card: &NotebookCard) -> Vec<Row> {
    card.rows
        .iter()
        .map(|r| Row {
            id: r.id.clone(),
            cells: object(serde_json::from_str(&r.cells).unwrap_or(Value::Null)),
        })
        .collect()
}

/// The Triage column given every value this merge may set, when it lacks one.
fn triage_columns(card: &NotebookCard) -> Option<Value> {
    let meta: Value = serde_json::from_str(&card.meta).unwrap_or(Value::Null);
    let mut columns = meta.get("columns")?.as_array()?.clone();
    let triage = columns
        .iter_mut()
        .find(|c| c.get("id").and_then(Value::as_str) == Some("triage"))?;
    if triage.get("type").and_then(Value::as_str) != Some("status") {
        return None;
    }
    let mut options: Vec<Value> = triage
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let missing: Vec<&str> = TRIAGE
        .iter()
        .copied()
        .filter(|o| !options.iter().any(|x| x.as_str() == Some(o)))
        .collect();
    if missing.is_empty() {
        return None;
    }
    options.extend(missing.into_iter().map(Value::from));
    triage["options"] = Value::Array(options);
    Some(Value::Array(columns))
}

fn merge_findings(card: &NotebookCard, verified: &[Finding]) -> Option<NotebookStep> {
    let rows = rows_of(card);
    let mut unmatched: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
    let mut ops = Vec::new();
    for f in verified {
        let mut best: Option<&Row> = None;
        let mut best_score = 0.0;
        for r in &rows {
            if !unmatched.contains(&r.id) {
                continue;
            }
            let score = match_score(f, &r.cells);
            if score > best_score {
                best = Some(r);
                best_score = score;
            }
        }
        let Some(best) = best else {
            let mut cells = finding_cells(f);
            cells.insert("triage".into(), json!(TRIAGE_OPEN));
            ops.push(RowOp::Add {
                after: None,
                cells: Value::Object(clean(cells)).to_string(),
            });
            continue;
        };
        unmatched.remove(&best.id);
        let triage = best.cells.get("triage").cloned();
        let mut next = best.cells.clone();
        next.extend(finding_cells(f));
        // Found again: a row marked gone is open again; any other Triage is the user's.
        let triage = match triage {
            None => json!(TRIAGE_OPEN),
            Some(t) if t.as_str() == Some(TRIAGE_NOT_FOUND) => json!(TRIAGE_OPEN),
            Some(t) => t,
        };
        next.insert("triage".into(), triage);
        let next = clean(next);
        if next != best.cells {
            ops.push(RowOp::Update {
                row_id: best.id.clone(),
                cells: Value::Object(next).to_string(),
            });
        }
    }
    for r in &rows {
        let triage = cell_text(&r.cells, "triage");
        if !unmatched.contains(&r.id) || !STILL_OPEN.contains(&triage.as_str()) {
            continue;
        }
        let mut cells = r.cells.clone();
        cells.insert("triage".into(), json!(TRIAGE_NOT_FOUND));
        ops.push(RowOp::Update {
            row_id: r.id.clone(),
            cells: Value::Object(cells).to_string(),
        });
    }
    let columns = if ops.is_empty() {
        None
    } else {
        triage_columns(card)
    };
    if ops.is_empty() && columns.is_none() {
        return None;
    }
    Some(NotebookStep::Rows {
        card_id: card.id.clone(),
        version: card.version,
        columns,
        rows: ops,
    })
}

fn replace_filtered(card: &NotebookCard, filtered: &[Finding]) -> Option<NotebookStep> {
    let now: Vec<Map<String, Value>> = filtered.iter().map(|f| clean(filtered_cells(f))).collect();
    let before: Vec<Map<String, Value>> = rows_of(card).into_iter().map(|r| r.cells).collect();
    if now == before {
        return None;
    }
    let mut ops: Vec<RowOp> = card
        .rows
        .iter()
        .map(|r| RowOp::Delete {
            row_id: r.id.clone(),
        })
        .collect();
    ops.extend(now.into_iter().map(|cells| RowOp::Add {
        after: None,
        cells: Value::Object(cells).to_string(),
    }));
    Some(NotebookStep::Rows {
        card_id: card.id.clone(),
        version: card.version,
        columns: None,
        rows: ops,
    })
}

fn find<'a>(cards: &'a [NotebookCard], kind: &str, title: &str) -> Option<&'a NotebookCard> {
    cards.iter().find(|c| c.kind == kind && c.title == title)
}

/// The changes that bring an audit job's notebook up to date with a run
/// that finished at `when`.
pub fn update(cards: &[NotebookCard], value: &Value, when: &str) -> Vec<NotebookStep> {
    let Some(result) = read_result(value) else {
        return Vec::new();
    };
    let (verified, filtered) = split(&result);
    let mut steps = Vec::new();

    let body = summary_text(&result, Some(when));
    match find(cards, "text", SUMMARY_TITLE) {
        None => steps.push(NotebookStep::Add(summary_card(body))),
        Some(s) if s.body != body => steps.push(NotebookStep::Body {
            card_id: s.id.clone(),
            version: s.version,
            body,
        }),
        Some(_) => {}
    }

    match find(cards, "table", FINDINGS_TITLE) {
        Some(card) => steps.extend(merge_findings(card, &verified)),
        None if !verified.is_empty() => steps.push(NotebookStep::Add(findings_card(&verified))),
        None => {}
    }

    match find(cards, "table", FILTERED_TITLE) {
        Some(card) => steps.extend(replace_filtered(card, &filtered)),
        None if !filtered.is_empty() => steps.push(NotebookStep::Add(filtered_card(&filtered))),
        None => {}
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::notebooks::NotebookRow;

    fn finding(title: &str, location: &str, verdict: &str, severity: &str) -> Value {
        json!({
            "title": title, "location": location, "severity": severity,
            "category": null, "consensus": 2, "verdict": verdict,
            "evidence": "seen", "detail": null
        })
    }

    fn result(findings: Vec<Value>) -> Value {
        json!({ "numRuns": 3, "findings": findings })
    }

    fn card(id: &str, kind: &str, title: &str, rows: Vec<Value>) -> NotebookCard {
        NotebookCard {
            id: id.into(),
            notebook_id: "nb".into(),
            position: 0.0,
            kind: kind.into(),
            title: title.into(),
            body: String::new(),
            meta: json!({ "columns": findings_columns() }).to_string(),
            version: 4,
            source: "{}".into(),
            created_at: 0,
            updated_at: 0,
            deleted_at: None,
            row_count: rows.len() as i64,
            rows: rows
                .into_iter()
                .enumerate()
                .map(|(i, cells)| NotebookRow {
                    id: format!("r{i}"),
                    position: i as f64,
                    cells: cells.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_runs_cards_are_a_summary_and_its_two_tables() {
        let r = result(vec![
            finding("Leak", "src/a.ts:3", "confirmed", "low"),
            finding("Crash", "src/b.ts:9", "confirmed", "high"),
            finding("Maybe", "src/c.ts:1", "uncertain", "medium"),
        ]);
        let c = cards(&r);
        assert_eq!(c.len(), 3);
        assert_eq!(
            c[0].body,
            "3 sample runs · **2 verified** of 3 distinct · 1 not verified"
        );
        let rows = c[1].rows.as_ref().unwrap();
        // Most severe first, Triage open, empty cells left out.
        let first: Value = serde_json::from_str(&rows[0]).unwrap();
        assert_eq!(first["finding"], "Crash");
        assert_eq!(first["triage"], "Open");
        assert!(first.get("category").is_none());
        assert_eq!(c[2].title, FILTERED_TITLE);
        assert!(cards(&json!({ "nope": 1 })).is_empty());
    }

    #[test]
    fn a_kept_notebook_keeps_triage_marks_the_missing_and_adds_the_new() {
        let table = card(
            "f",
            "table",
            FINDINGS_TITLE,
            vec![
                json!({ "finding": "Crash on start", "location": "src/b.ts:10", "triage": "Fixing", "owner": "me" }),
                json!({ "finding": "Old leak", "location": "src/z.ts:1", "triage": "Open" }),
                json!({ "finding": "Done thing", "location": "src/y.ts:1", "triage": "Fixed" }),
            ],
        );
        let r = result(vec![
            finding("Crash on start", "src/b.ts:12", "confirmed", "high"),
            finding("Brand new", "src/n.ts:5", "confirmed", "low"),
        ]);
        let steps = update(&[table], &r, "4 Dec 2026, 18:42");
        let Some(NotebookStep::Rows { rows, version, .. }) = steps
            .iter()
            .find(|s| matches!(s, NotebookStep::Rows { card_id, .. } if card_id == "f"))
        else {
            panic!("no findings step: {steps:?}");
        };
        assert_eq!(*version, 4);
        let text = format!("{rows:?}");
        // The match keeps the user's Triage and column, and takes the new place.
        assert!(
            text.contains("src/b.ts:12") && text.contains("Fixing") && text.contains("owner"),
            "{text}"
        );
        // The open one not found again is marked; the fixed one is left.
        assert!(text.contains("r1") && text.contains("Not found"), "{text}");
        assert!(!text.contains("r2"), "{text}");
        assert!(text.contains("Brand new"), "{text}");
        // The summary is added with when the run was.
        assert!(steps.iter().any(|s| matches!(s, NotebookStep::Add(c) if c.title == SUMMARY_TITLE && c.body.starts_with("Last run 4 Dec 2026, 18:42 · "))));
    }

    #[test]
    fn a_place_is_the_first_file_and_its_lines() {
        let p = place_of("stats.js:3-9 (loop at line 5); index.js:3-8");
        assert_eq!((p.file.as_str(), p.range), ("stats.js", Some((3, 9))));
        let p = place_of("src/a.ts (the parser); more");
        assert_eq!((p.file.as_str(), p.range), ("src/a.ts", None));
    }
}
