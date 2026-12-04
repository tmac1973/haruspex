//! Chart cards: the `chart` argument of `notebook_add_card` and
//! `notebook_edit_card`, turned into the spec the Notebooks tab draws.

use serde_json::{json, Map, Value};

use crate::db::notebooks::NotebookCard;
use crate::db::Database;

/// The `chart` argument's schema.
pub(super) fn chart_arg_schema() -> Value {
    json!({
        "type": "object",
        "description": "kind chart (and edits of a chart card): which table card of this notebook to draw and how.",
        "properties": {
            "table": { "type": "string", "description": "The table card's id or exact title." },
            "type": { "type": "string", "enum": ["bar", "line", "pie", "scatter", "bubble"] },
            "inputs": {
                "type": "object",
                "description": "Input → column name(s): {\"label\": \"Family\", \"values\": \"Species\"} for bar and line, {\"label\": \"Family\", \"value\": \"Species\"} for pie, {\"x\": \"A\", \"y\": \"B\"} for scatter."
            },
            "group": {
                "type": "string",
                "enum": ["sum", "average", "count", "min", "max", "none"],
                "description": "bar, line, pie: group rows by the label column and sum them up this way; none plots each row."
            },
            "dates": { "type": "string", "enum": ["day", "week", "month", "year"] }
        }
    })
}

pub(super) fn build_chart_meta(
    db: &Database,
    notebook_id: &str,
    chart_arg: &Value,
) -> Result<String, String> {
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
