//! A chart card's numbers, as the window reads them for the agent
//! (`chartOutline` in `src/lib/agent/tools/_notebookChart.ts`, over
//! `src/lib/notebooks/charts/{data,dates,summary,problems}.ts`): the table's
//! rows read the way the chart reads them, rows that don't fit skipped and
//! counted, and — when the chart groups — one record per group, summed up.
//!
//! Labels and dates are written as the table shows them. The window uses the
//! browser's locale; this uses US English (`1,234`, `$129.00`,
//! `Mar 5, 2026`), which is what it shows there.

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate};
use serde_json::{Map, Value};

use super::table::{columns_of, write_csv, Column};
use crate::db::notebooks::{NotebookCard, NotebookRow};
use crate::db::Database;

/// The most series a chart draws (`MAX_SERIES`).
const MAX_SERIES: usize = 6;
/// The page size of a table read.
const ROW_PAGE: i64 = 5000;

/// One input of a chart type (`ChartInput`).
struct Input {
    key: &'static str,
    label: &'static str,
    accepts: &'static [&'static str],
    many: bool,
    optional: bool,
    optional_with_count: bool,
    /// `nonnegative` or `positive`, for a value that can't be below it.
    min: Option<&'static str>,
}

const fn input(key: &'static str, label: &'static str, accepts: &'static [&'static str]) -> Input {
    Input {
        key,
        label,
        accepts,
        many: false,
        optional: false,
        optional_with_count: false,
        min: None,
    }
}

const NUMBERS: &[&str] = &["number", "currency"];

/// One chart type: its inputs, and the input it groups by (`ChartTypeDef`).
struct ChartType {
    group_by: Option<&'static str>,
    inputs: Vec<Input>,
}

fn chart_type(id: &str) -> Option<ChartType> {
    let values = Input {
        many: true,
        optional_with_count: true,
        ..input("values", "Values", NUMBERS)
    };
    let x = input("x", "X", &["number", "currency", "date"]);
    let y = input("y", "Y", NUMBERS);
    let colour = Input {
        optional: true,
        ..input("colour", "Colour by", &["text", "status"])
    };
    Some(match id {
        "bar" => ChartType {
            group_by: Some("label"),
            inputs: vec![
                input("label", "Labels", &["text", "status", "date", "checkbox"]),
                values,
            ],
        },
        "line" => ChartType {
            group_by: Some("label"),
            inputs: vec![
                input("label", "Along", &["date", "number", "text", "status"]),
                values,
            ],
        },
        "pie" => ChartType {
            group_by: Some("label"),
            inputs: vec![
                input("label", "Slices", &["text", "status", "date", "checkbox"]),
                Input {
                    optional_with_count: true,
                    min: Some("nonnegative"),
                    ..input("value", "Value", NUMBERS)
                },
            ],
        },
        "scatter" => ChartType {
            group_by: None,
            inputs: vec![x, y, colour],
        },
        "bubble" => ChartType {
            group_by: None,
            inputs: vec![
                x,
                y,
                Input {
                    min: Some("positive"),
                    ..input("size", "Size", NUMBERS)
                },
                colour,
            ],
        },
        _ => return None,
    })
}

/// A chart card's settings (`ChartSpec`), as `parseSpec` reads them.
pub(super) struct Spec {
    pub table: String,
    pub kind: String,
    pub inputs: Vec<(String, Vec<String>, bool)>,
    pub group_on: bool,
    pub summary: String,
    pub dates: String,
    pub names: HashMap<String, String>,
    pub table_title: String,
}

const SUMMARIES: &[&str] = &["sum", "count", "average", "min", "max", "median"];
const DATE_UNITS: &[&str] = &["day", "week", "month", "year"];

pub(super) fn parse_spec(meta: &str) -> Spec {
    let m: Map<String, Value> = serde_json::from_str(meta).unwrap_or_default();
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or("").to_string();
    let mut inputs = Vec::new();
    if let Some(given) = m.get("inputs").and_then(Value::as_object) {
        for (k, v) in given {
            match v {
                Value::String(s) => inputs.push((k.clone(), vec![s.clone()], false)),
                Value::Array(list) => inputs.push((
                    k.clone(),
                    list.iter()
                        .filter_map(Value::as_str)
                        .take(MAX_SERIES)
                        .map(String::from)
                        .collect(),
                    true,
                )),
                _ => {}
            }
        }
    }
    let group = m.get("group").and_then(Value::as_object);
    let pick = |key: &str, allowed: &[&str], default: &str| {
        group
            .and_then(|g| g.get(key))
            .and_then(Value::as_str)
            .filter(|v| allowed.contains(v))
            .unwrap_or(default)
            .to_string()
    };
    let kind = text(m.get("type"));
    Spec {
        table: text(m.get("table")),
        kind: if kind.is_empty() { "bar".into() } else { kind },
        inputs,
        group_on: group.and_then(|g| g.get("on")) == Some(&Value::Bool(true)),
        summary: pick("summary", SUMMARIES, "sum"),
        dates: pick("dates", DATE_UNITS, "month"),
        names: m
            .get("names")
            .and_then(Value::as_object)
            .map(|n| {
                n.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default(),
        table_title: text(m.get("tableTitle")),
    }
}

/// A cell as a chart reads it.
#[derive(Clone, Debug, PartialEq)]
enum Val {
    Num(f64),
    Text(String),
}

/// One input's value in a record: one value, or one per series.
#[derive(Clone, Debug, PartialEq)]
enum RecordValue {
    One(Val),
    Many(Vec<Option<f64>>),
}

struct Record {
    label: String,
    values: HashMap<&'static str, RecordValue>,
}

/// The column(s) an input draws from.
enum Cols {
    One(Column),
    Many(Vec<Column>),
}

/// Why a chart can't be drawn (`problemText`).
fn problem_text(problem: &str, name: Option<&str>) -> String {
    match problem {
        "no-table" => "Add a table card first.".into(),
        "table-deleted" => match name.filter(|n| !n.is_empty()) {
            Some(n) => format!("Its table “{n}” was deleted."),
            None => "Its table was deleted.".into(),
        },
        "missing-column" => format!("Column “{}” was deleted.", name.unwrap_or("?")),
        "needs-input" => format!("Pick a column for {}.", name.unwrap_or("the chart")),
        "no-rows" => "No rows to chart yet.".into(),
        _ => "This chart type needs a newer Haruspex.".into(),
    }
}

fn grouping(def: &ChartType, spec: &Spec) -> bool {
    def.group_by.is_some() && spec.group_on
}

/// An input whose value is summed up per group: numeric and not the label.
fn summarised(def: &ChartType, input: &Input) -> bool {
    Some(input.key) != def.group_by && input.accepts.iter().any(|t| NUMBERS.contains(t))
}

fn required(def: &ChartType, spec: &Spec, input: &Input) -> bool {
    if input.optional {
        return false;
    }
    !(grouping(def, spec) && input.optional_with_count && spec.summary == "count")
}

fn days_of(date: NaiveDate) -> f64 {
    f64::from(date.num_days_from_ce())
}

fn date_of(days: f64) -> Option<NaiveDate> {
    NaiveDate::from_num_days_from_ce_opt(days as i32)
}

/// One cell as a chart value; `None` when it doesn't fit. A date is its day.
fn read_cell(column: &Column, value: Option<&Value>, input: &Input) -> Option<Val> {
    let blank = matches!(value, None | Some(Value::Null))
        || value.and_then(Value::as_str).is_some_and(str::is_empty);
    match column.kind.as_str() {
        "number" | "currency" => {
            let n = value.and_then(Value::as_f64).filter(|n| n.is_finite())?;
            match input.min {
                Some("nonnegative") if n < 0.0 => None,
                Some("positive") if n <= 0.0 => None,
                _ => Some(Val::Num(n)),
            }
        }
        "date" => {
            let s = value.and_then(Value::as_str)?;
            let date = NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
            (s.len() == 10).then(|| Val::Num(days_of(date)))
        }
        "checkbox" => {
            if blank {
                return Some(Val::Text("No".into()));
            }
            value
                .and_then(Value::as_bool)
                .map(|b| Val::Text(if b { "Yes" } else { "No" }.into()))
        }
        _ => {
            if blank {
                return None;
            }
            let text = match value? {
                Value::String(s) => s.trim().to_string(),
                other => other.to_string(),
            };
            (!text.is_empty()).then_some(Val::Text(text))
        }
    }
}

/// `n` with thousands separators and at most `places` decimals.
fn grouped_number(n: f64, places: usize, fixed: bool) -> String {
    let neg = n < 0.0;
    let text = format!("{:.*}", places, n.abs());
    let (whole, frac) = text.split_once('.').unwrap_or((&text, ""));
    let frac = if fixed {
        frac.to_string()
    } else {
        frac.trim_end_matches('0').to_string()
    };
    let digits: Vec<char> = whole.chars().collect();
    let mut out = String::new();
    for (i, c) in digits.iter().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*c);
    }
    let sign = if neg && (whole != "0" || !frac.is_empty()) {
        "-"
    } else {
        ""
    };
    if frac.is_empty() {
        format!("{sign}{out}")
    } else {
        format!("{sign}{out}.{frac}")
    }
}

/// A cell the way the table shows it (`formatCell`), in US English.
fn format_value(column: &Column, value: &Val) -> String {
    match (column.kind.as_str(), value) {
        ("number", Val::Num(n)) => grouped_number(*n, 6, false),
        ("currency", Val::Num(n)) => {
            let code = column
                .rest
                .get("currency")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
                .unwrap_or("USD");
            let amount = grouped_number(*n, 2, true);
            let (sign, amount) = match amount.strip_prefix('-') {
                Some(rest) => ("-", rest.to_string()),
                None => ("", amount),
            };
            match code {
                "USD" => format!("{sign}${amount}"),
                "EUR" => format!("{sign}€{amount}"),
                "GBP" => format!("{sign}£{amount}"),
                "JPY" => format!("{sign}¥{}", grouped_number(n.abs(), 0, true)),
                other => format!("{sign}{other} {amount}"),
            }
        }
        ("date", Val::Num(days)) => date_of(*days)
            .map(|d| d.format("%b %-d, %Y").to_string())
            .unwrap_or_default(),
        (_, Val::Num(n)) => plain(*n),
        (_, Val::Text(t)) => t.clone(),
    }
}

/// A number as JavaScript's `String` writes it.
fn plain(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// A date's bucket (`dateBucket`): its key, label and start. Weeks start on Monday.
fn date_bucket(days: f64, unit: &str) -> Option<(String, String, f64)> {
    let d = date_of(days)?;
    let iso = |d: NaiveDate| d.format("%Y-%m-%d").to_string();
    Some(match unit {
        "day" => (iso(d), iso(d), days_of(d)),
        "week" => {
            let at = d - chrono::Duration::days(i64::from(d.weekday().num_days_from_monday()));
            (
                format!("w{}", iso(at)),
                format!("Week of {}", iso(at)),
                days_of(at),
            )
        }
        "year" => {
            let at = NaiveDate::from_ymd_opt(d.year(), 1, 1)?;
            (d.year().to_string(), d.year().to_string(), days_of(at))
        }
        _ => {
            let at = NaiveDate::from_ymd_opt(d.year(), d.month(), 1)?;
            (
                format!("{}-{:02}", d.year(), d.month()),
                at.format("%b %Y").to_string(),
                days_of(at),
            )
        }
    })
}

/// `values` summed up (`summarise`); `rows` is what `count` gives.
fn summarise(kind: &str, values: &[f64], rows: usize) -> Option<f64> {
    if kind == "count" {
        return Some(rows as f64);
    }
    if kind == "sum" {
        return Some(values.iter().sum());
    }
    if values.is_empty() {
        return None;
    }
    Some(match kind {
        "average" => values.iter().sum::<f64>() / values.len() as f64,
        "min" => values.iter().copied().fold(f64::INFINITY, f64::min),
        "max" => values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        _ => {
            let mut sorted = values.to_vec();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let mid = sorted.len() / 2;
            if sorted.len().is_multiple_of(2) {
                (sorted[mid - 1] + sorted[mid]) / 2.0
            } else {
                sorted[mid]
            }
        }
    })
}

/// The column a count fills in for a value input.
fn count_column() -> Column {
    Column::new("__count", "Count", "number")
}

/// What a chart draws: its inputs' columns and records, and the rows left out.
struct ChartData {
    inputs: Vec<(&'static str, Cols)>,
    records: Vec<Record>,
    skipped: usize,
}

impl ChartData {
    fn cols(&self, key: &str) -> Option<&Cols> {
        self.inputs.iter().find(|(k, _)| *k == key).map(|(_, c)| c)
    }
}

/// The records a chart of `columns` and `rows` draws (`chartRecords`), or the
/// sentence that says why it can't.
fn chart_records(
    columns: &[Column],
    rows: &[NotebookRow],
    spec: &Spec,
    def: &ChartType,
) -> Result<ChartData, String> {
    let counting = grouping(def, spec) && spec.summary == "count";
    let mut inputs: Vec<(&'static str, Cols)> = Vec::new();
    for input in &def.inputs {
        if counting && summarised(def, input) {
            continue;
        }
        let ids: Vec<String> = spec
            .inputs
            .iter()
            .find(|(k, _, _)| k == input.key)
            .map(|(_, ids, _)| ids.clone())
            .unwrap_or_default();
        let found: Vec<Option<&Column>> = ids
            .iter()
            .map(|id| columns.iter().find(|c| &c.id == id))
            .collect();
        let usable: Vec<Column> = found
            .iter()
            .flatten()
            .filter(|c| input.accepts.contains(&c.kind.as_str()))
            .map(|c| (*c).clone())
            .collect();
        if !usable.is_empty() {
            let cols = if input.many {
                Cols::Many(usable)
            } else {
                Cols::One(usable.into_iter().next().expect("not empty"))
            };
            inputs.push((input.key, cols));
            continue;
        }
        if !required(def, spec, input) {
            continue;
        }
        if let Some(gone) = ids.iter().zip(&found).find(|(_, f)| f.is_none()) {
            let name = spec.names.get(gone.0).map(String::as_str);
            return Err(problem_text("missing-column", name));
        }
        return Err(problem_text("needs-input", Some(input.label)));
    }

    let mut records = Vec::new();
    let mut skipped = 0;
    'rows: for row in rows {
        let cells: Map<String, Value> = serde_json::from_str(&row.cells).unwrap_or_default();
        let mut values = HashMap::new();
        for input in &def.inputs {
            let Some((_, cols)) = inputs.iter().find(|(k, _)| *k == input.key) else {
                continue;
            };
            match cols {
                Cols::Many(cols) => {
                    let vals: Vec<Option<f64>> = cols
                        .iter()
                        .map(|c| match read_cell(c, cells.get(&c.id), input) {
                            Some(Val::Num(n)) => Some(n),
                            _ => None,
                        })
                        .collect();
                    if vals.iter().all(Option::is_none) {
                        skipped += 1;
                        continue 'rows;
                    }
                    values.insert(input.key, RecordValue::Many(vals));
                }
                Cols::One(c) => match read_cell(c, cells.get(&c.id), input) {
                    Some(v) => {
                        values.insert(input.key, RecordValue::One(v));
                    }
                    None => {
                        skipped += 1;
                        continue 'rows;
                    }
                },
            }
        }
        let label = def
            .group_by
            .and_then(|by| {
                let col = inputs.iter().find(|(k, _)| *k == by)?;
                match (&col.1, values.get(by)) {
                    (Cols::One(c), Some(RecordValue::One(v))) => Some(format_value(c, v)),
                    _ => None,
                }
            })
            .unwrap_or_default();
        records.push(Record { label, values });
    }
    if records.is_empty() {
        return Err(problem_text("no-rows", None));
    }
    let data = ChartData {
        inputs,
        records,
        skipped,
    };
    Ok(group_records(data, def, spec))
}

/// One record per group of the label input, each value summed up
/// (`groupRecords`).
fn group_records(data: ChartData, def: &ChartType, spec: &Spec) -> ChartData {
    let Some(by) = def.group_by.filter(|_| grouping(def, spec)) else {
        return data;
    };
    let Some(Cols::One(label_col)) = data.cols(by) else {
        return data;
    };
    let label_col = label_col.clone();

    // Rows split by the label's value (dates by bucket), as first seen.
    struct Group {
        key: String,
        label: String,
        value: Val,
        records: Vec<usize>,
    }
    let mut groups: Vec<Group> = Vec::new();
    for (i, r) in data.records.iter().enumerate() {
        let Some(RecordValue::One(v)) = r.values.get(by) else {
            continue;
        };
        let bucket = match (label_col.kind.as_str(), v) {
            ("date", Val::Num(days)) => date_bucket(*days, &spec.dates),
            _ => None,
        };
        let (key, label, value) = match bucket {
            Some((key, label, at)) => (key, label, Val::Num(at)),
            None => (
                match v {
                    Val::Num(n) => plain(*n),
                    Val::Text(t) => t.clone(),
                },
                r.label.clone(),
                v.clone(),
            ),
        };
        match groups.iter_mut().find(|g| g.key == key) {
            Some(g) => g.records.push(i),
            None => groups.push(Group {
                key,
                label,
                value,
                records: vec![i],
            }),
        }
    }

    // Dates and numbers ascending, statuses in option order, the rest as first seen.
    if matches!(label_col.kind.as_str(), "date" | "number" | "currency") {
        let num = |v: &Val| match v {
            Val::Num(n) => *n,
            Val::Text(_) => f64::NAN,
        };
        groups.sort_by(|a, b| num(&a.value).total_cmp(&num(&b.value)));
    } else if label_col.kind == "status" {
        if let Some(options) = label_col.rest.get("options").and_then(Value::as_array) {
            let order: Vec<&str> = options.iter().filter_map(Value::as_str).collect();
            let rank = |g: &Group| match &g.value {
                Val::Text(t) => order.iter().position(|o| o == t).unwrap_or(order.len()),
                Val::Num(_) => order.len(),
            };
            groups.sort_by_key(rank);
        }
    }

    let sums: Vec<&Input> = def.inputs.iter().filter(|i| summarised(def, i)).collect();
    let mut inputs = data.inputs;
    if spec.summary == "count" {
        for input in &sums {
            let cols = if input.many {
                Cols::Many(vec![count_column()])
            } else {
                Cols::One(count_column())
            };
            inputs.retain(|(k, _)| k != &input.key);
            inputs.push((input.key, cols));
        }
    }
    let records = groups
        .into_iter()
        .map(|g| {
            let mut values = HashMap::new();
            values.insert(by, RecordValue::One(g.value.clone()));
            let n = g.records.len();
            for input in &sums {
                let Some((_, cols)) = inputs.iter().find(|(k, _)| k == &input.key) else {
                    continue;
                };
                let value = if spec.summary == "count" {
                    if input.many {
                        RecordValue::Many(vec![Some(n as f64)])
                    } else {
                        RecordValue::One(Val::Num(n as f64))
                    }
                } else {
                    match cols {
                        Cols::Many(cols) => RecordValue::Many(
                            (0..cols.len())
                                .map(|i| {
                                    let xs: Vec<f64> = g
                                        .records
                                        .iter()
                                        .filter_map(|r| {
                                            match data.records[*r].values.get(input.key) {
                                                Some(RecordValue::Many(v)) => {
                                                    v.get(i).copied().flatten()
                                                }
                                                _ => None,
                                            }
                                        })
                                        .collect();
                                    if xs.is_empty() {
                                        None
                                    } else {
                                        summarise(&spec.summary, &xs, n)
                                    }
                                })
                                .collect(),
                        ),
                        Cols::One(_) => {
                            let xs: Vec<f64> = g
                                .records
                                .iter()
                                .filter_map(|r| match data.records[*r].values.get(input.key) {
                                    Some(RecordValue::One(Val::Num(n))) => Some(*n),
                                    _ => None,
                                })
                                .collect();
                            RecordValue::One(Val::Num(
                                summarise(&spec.summary, &xs, n).unwrap_or(0.0),
                            ))
                        }
                    }
                };
                values.insert(input.key, value);
            }
            Record {
                label: g.label,
                values,
            }
        })
        .collect();
    ChartData {
        inputs,
        records,
        skipped: data.skipped,
    }
}

/// Every row of a table card.
fn all_rows(db: &Database, card_id: &str) -> Result<Vec<NotebookRow>, String> {
    let mut rows = Vec::new();
    let mut offset = 0;
    loop {
        let page = db.notebook_rows_get(card_id, offset, ROW_PAGE)?;
        let got = page.len() as i64;
        rows.extend(page);
        if got < ROW_PAGE {
            return Ok(rows);
        }
        offset += got;
    }
}

/// The numbers `card` (a chart card) draws, as CSV, at most `limit` records,
/// or the sentence that says why it can't draw (`chartOutline`'s body).
pub(super) fn chart_numbers(
    db: &Database,
    card: &NotebookCard,
    cards: &[NotebookCard],
    limit: usize,
) -> Result<String, String> {
    let spec = parse_spec(&card.meta);
    if spec.table.is_empty() {
        return Ok(problem_text("no-table", None));
    }
    let Some(table) = cards
        .iter()
        .find(|c| c.id == spec.table && c.kind == "table" && c.deleted_at.is_none())
    else {
        return Ok(problem_text("table-deleted", Some(&spec.table_title)));
    };
    let Some(def) = chart_type(&spec.kind) else {
        return Ok(problem_text("unknown-type", None));
    };
    let rows = all_rows(db, &table.id)?;
    let data = match chart_records(&columns_of(&table.meta), &rows, &spec, &def) {
        Ok(data) => data,
        Err(problem) => return Ok(problem),
    };
    let used: Vec<(&Input, &Cols)> = def
        .inputs
        .iter()
        .filter_map(|i| Some((i, data.cols(i.key)?)))
        .collect();
    let header: Vec<String> = used
        .iter()
        .flat_map(|(_, cols)| match cols {
            Cols::One(c) => vec![c.name.clone()],
            Cols::Many(cs) => cs.iter().map(|c| c.name.clone()).collect(),
        })
        .collect();
    let mut table_rows = vec![header];
    for r in data.records.iter().take(limit) {
        let mut line = Vec::new();
        for (input, cols) in &used {
            let v = r.values.get(input.key);
            match cols {
                Cols::Many(cs) => {
                    let vals = match v {
                        Some(RecordValue::Many(vals)) => vals.clone(),
                        _ => Vec::new(),
                    };
                    for i in 0..cs.len() {
                        line.push(
                            vals.get(i)
                                .copied()
                                .flatten()
                                .map(plain)
                                .unwrap_or_default(),
                        );
                    }
                }
                Cols::One(c) => {
                    let is_label = Some(input.key) == def.group_by;
                    line.push(match v {
                        Some(RecordValue::One(val)) if is_label => {
                            if r.label.is_empty() {
                                format_value(c, val)
                            } else {
                                r.label.clone()
                            }
                        }
                        Some(RecordValue::One(val)) if c.kind == "date" => format_value(c, val),
                        Some(RecordValue::One(Val::Num(n))) => plain(*n),
                        Some(RecordValue::One(Val::Text(t))) => t.clone(),
                        _ => String::new(),
                    });
                }
            }
        }
        table_rows.push(line);
    }
    let mut out = write_csv(&table_rows).trim_end_matches('\n').to_string();
    if data.records.len() > limit {
        out.push_str(&format!("\n…{} more", data.records.len() - limit));
    }
    if data.skipped > 0 {
        out.push_str(&format!(
            "\n{} rows skipped (values that don't fit).",
            data.skipped
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_dates_read_as_the_table_shows_them() {
        assert_eq!(grouped_number(1234567.5, 6, false), "1,234,567.5");
        assert_eq!(grouped_number(129.0, 6, false), "129");
        assert_eq!(grouped_number(-0.25, 6, false), "-0.25");
        let usd = Column::new("p", "Price", "currency");
        assert_eq!(format_value(&usd, &Val::Num(1299.5)), "$1,299.50");
        let date = Column::new("d", "Day", "date");
        let mar5 = days_of(NaiveDate::from_ymd_opt(2026, 3, 5).unwrap());
        assert_eq!(format_value(&date, &Val::Num(mar5)), "Mar 5, 2026");
        assert_eq!(plain(129.0), "129");
        assert_eq!(plain(164.5), "164.5");
    }

    #[test]
    fn dates_fall_into_monday_weeks_months_and_years() {
        // Thursday 5 March 2026.
        let d = days_of(NaiveDate::from_ymd_opt(2026, 3, 5).unwrap());
        assert_eq!(date_bucket(d, "day").unwrap().1, "2026-03-05");
        assert_eq!(date_bucket(d, "week").unwrap().1, "Week of 2026-03-02");
        assert_eq!(date_bucket(d, "month").unwrap().0, "2026-03");
        assert_eq!(date_bucket(d, "month").unwrap().1, "Mar 2026");
        assert_eq!(date_bucket(d, "year").unwrap().1, "2026");
    }

    #[test]
    fn summaries_as_the_window_sums_up() {
        let xs = [3.0, 1.0, 2.0, 10.0];
        assert_eq!(summarise("sum", &xs, 4), Some(16.0));
        assert_eq!(summarise("count", &xs, 5), Some(5.0));
        assert_eq!(summarise("average", &xs, 4), Some(4.0));
        assert_eq!(summarise("min", &xs, 4), Some(1.0));
        assert_eq!(summarise("max", &xs, 4), Some(10.0));
        assert_eq!(summarise("median", &xs, 4), Some(2.5));
        assert_eq!(summarise("average", &[], 2), None);
        assert_eq!(summarise("sum", &[], 2), Some(0.0));
    }
}
