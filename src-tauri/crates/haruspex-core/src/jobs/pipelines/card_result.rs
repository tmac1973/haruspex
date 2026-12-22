//! The structured result of a Home card's job. The model never writes what a
//! card shows: it picks items by id from candidates the pipeline fetched, and
//! adds a short field or two (why an email matters). Everything here holds it
//! to that: the reply is parsed, checked against the type's schema, and any id
//! the model made up is dropped.
//!
//! The Rust side of `src/lib/agent/jobs/cardResult.ts`; keep the two in step.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::agent::parser::strip_think_blocks;
use crate::db::StepStats;
use crate::jobs::pipelines::{
    add_step_stats, step_stats_from_turn, toolless_spec, PipelineContext,
};
use crate::time_util::now_ms;

/// The type of a field the model writes on an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldType {
    String,
    Number,
}

impl FieldType {
    fn matches(self, value: Option<&Value>) -> bool {
        match self {
            FieldType::String => value.is_some_and(Value::is_string),
            FieldType::Number => value.is_some_and(Value::is_number),
        }
    }

    fn name(self) -> &'static str {
        match self {
            FieldType::String => "string",
            FieldType::Number => "number",
        }
    }
}

/// One item of a card result's `{ "items": [...] }`.
pub struct ResultSchema {
    /// The field holding the item's id, checked against the candidates.
    pub id_field: &'static str,
    /// The other fields the model writes, by type.
    pub fields: &'static [(&'static str, FieldType)],
    /// At most this many items are kept.
    pub max: usize,
}

pub type ResultItem = Map<String, Value>;

/// The first JSON object in a model's reply, with code fences, thinking
/// blocks and prose around it allowed.
pub fn parse_model_json(text: &str) -> Result<Value, String> {
    static FENCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)```(?:json)?").expect("a valid pattern"));
    let thought_free = strip_think_blocks(text);
    let unfenced = FENCE.replace_all(&thought_free, "");
    let start = unfenced.find('{').ok_or("The reply has no JSON object.")?;
    // Find the object's closing brace, skipping braces inside strings.
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, c) in unfenced[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let end = start + offset + c.len_utf8();
                    return serde_json::from_str(&unfenced[start..end])
                        .map_err(|e| format!("The JSON doesn't parse: {e}"));
                }
            }
            _ => {}
        }
    }
    Err("The JSON object is not closed.".into())
}

/// Check `value` against `schema`. Every item needs a string id and each
/// listed field with the right type; anything else on an item is removed, and
/// items past `max` are cut. The error is one the model can act on.
pub fn validate(value: &Value, schema: &ResultSchema) -> Result<Vec<ResultItem>, String> {
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or("The reply must be an object with an \"items\" array.")?;
    let mut out = Vec::with_capacity(items.len().min(schema.max));
    for (i, raw) in items.iter().enumerate() {
        let n = i + 1;
        let item = raw
            .as_object()
            .ok_or_else(|| format!("Item {n} is not an object."))?;
        let id = item
            .get(schema.id_field)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("Item {n} has no \"{}\".", schema.id_field))?;
        let mut kept = ResultItem::new();
        kept.insert(schema.id_field.to_string(), Value::String(id.to_string()));
        for (field, ty) in schema.fields {
            let v = item.get(*field);
            if !ty.matches(v) {
                return Err(format!("Item {n}'s \"{field}\" must be a {}.", ty.name()));
            }
            kept.insert((*field).to_string(), v.cloned().unwrap_or(Value::Null));
        }
        out.push(kept);
    }
    out.truncate(schema.max);
    Ok(out)
}

/// Drop items whose id is not one of the candidates; say how many went.
pub fn keep_known_ids(
    items: Vec<ResultItem>,
    id_field: &str,
    known: &HashSet<String>,
) -> (Vec<ResultItem>, usize) {
    let before = items.len();
    let kept: Vec<ResultItem> = items
        .into_iter()
        .filter(|item| {
            item.get(id_field)
                .and_then(Value::as_str)
                .is_some_and(|id| known.contains(id))
        })
        .collect();
    let dropped = before - kept.len();
    (kept, dropped)
}

/// What a pick turn chose.
pub struct Picked {
    pub items: Vec<ResultItem>,
    /// Ids the model made up, already removed from `items`.
    pub dropped: usize,
    /// What the turn spent, the retry included.
    pub stats: StepStats,
}

/// One tool-less model turn that picks items: parsed, checked, and limited to
/// known ids. A reply that can't be used gets one more turn, told what was
/// wrong; when that fails too, its error is this step's.
pub async fn pick_with_retry(
    ctx: &PipelineContext,
    step_tag: &str,
    system_prompt: &str,
    user_prompt: &str,
    schema: &ResultSchema,
    known: &HashSet<String>,
) -> Result<Picked, String> {
    let mut message = user_prompt.to_string();
    let mut spent: Option<StepStats> = None;
    loop {
        let started = now_ms();
        let turn = ctx
            .run(toolless_spec(step_tag, system_prompt, message))
            .await?;
        let stats = step_stats_from_turn(&turn, now_ms() - started);
        let total = match &spent {
            Some(prev) => add_step_stats(prev, &stats),
            None => stats,
        };
        let parsed =
            parse_model_json(&turn.final_answer).and_then(|value| validate(&value, schema));
        match parsed {
            Ok(items) => {
                let (items, dropped) = keep_known_ids(items, schema.id_field, known);
                return Ok(Picked {
                    items,
                    dropped,
                    stats: total,
                });
            }
            // The second reply failed too.
            Err(e) if spent.is_some() => return Err(e),
            Err(e) => {
                spent = Some(total);
                message = format!(
                    "{user_prompt}\n\nYour last reply could not be used: {e} Reply again with only the JSON object."
                );
            }
        }
    }
}

/// A digest job's `type_config`: a list of strings, a free-text rule, a
/// lookback window in hours, and a maximum item count. Anything missing or
/// malformed takes its default, as `_digestConfig.ts` does.
pub struct DigestConfig {
    pub list: Vec<String>,
    pub text: String,
    pub hours: u32,
    pub max: usize,
}

pub fn parse_digest_config(
    config: &Value,
    default_hours: u32,
    default_max: usize,
    list_key: &str,
    text_key: &str,
) -> DigestConfig {
    let positive = |key: &str| config.get(key).and_then(Value::as_f64).filter(|n| *n > 0.0);
    DigestConfig {
        list: config
            .get(list_key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        text: config
            .get(text_key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        hours: positive("hours")
            .map(|n| n.ceil().min(f64::from(u32::MAX)) as u32)
            .unwrap_or(default_hours),
        max: positive("max")
            .map(|n| (n.floor() as usize).max(1))
            .unwrap_or(default_max),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SCHEMA: ResultSchema = ResultSchema {
        id_field: "id",
        fields: &[("why", FieldType::String)],
        max: 2,
    };

    #[test]
    fn reads_the_object_out_of_fences_prose_and_thinking() {
        let reply = "<think>hmm {not this}</think>Here you go:\n```json\n{\"items\":[{\"id\":\"a\",\"why\":\"has a } brace\"}]}\n```\nDone.";
        let value = parse_model_json(reply).unwrap();
        assert_eq!(value["items"][0]["why"], "has a } brace");
    }

    #[test]
    fn says_what_is_wrong_with_a_reply_it_cannot_read() {
        assert_eq!(
            parse_model_json("no json here").unwrap_err(),
            "The reply has no JSON object."
        );
        assert_eq!(
            parse_model_json("{\"items\": [").unwrap_err(),
            "The JSON object is not closed."
        );
        assert!(parse_model_json("{items: 1}")
            .unwrap_err()
            .starts_with("The JSON doesn't parse"));
    }

    #[test]
    fn keeps_the_schema_fields_and_cuts_at_max() {
        let value = json!({ "items": [
            { "id": "a", "why": "one", "extra": true },
            { "id": "b", "why": "two" },
            { "id": "c", "why": "three" }
        ]});
        let items = validate(&value, &SCHEMA).unwrap();
        assert_eq!(items.len(), 2);
        assert!(items[0].get("extra").is_none());
        assert_eq!(items[1]["id"], "b");
    }

    #[test]
    fn refuses_an_item_without_an_id_or_with_a_wrong_field() {
        assert_eq!(
            validate(&json!({ "items": [{ "why": "x" }] }), &SCHEMA).unwrap_err(),
            "Item 1 has no \"id\"."
        );
        assert_eq!(
            validate(&json!({ "items": [{ "id": "a", "why": 3 }] }), &SCHEMA).unwrap_err(),
            "Item 1's \"why\" must be a string."
        );
        assert_eq!(
            validate(&json!([]), &SCHEMA).unwrap_err(),
            "The reply must be an object with an \"items\" array."
        );
    }

    #[test]
    fn drops_ids_the_model_made_up() {
        let items = validate(
            &json!({ "items": [{ "id": "a", "why": "x" }, { "id": "zz", "why": "y" }] }),
            &SCHEMA,
        )
        .unwrap();
        let known: HashSet<String> = ["a".to_string()].into();
        let (kept, dropped) = keep_known_ids(items, "id", &known);
        assert_eq!(kept.len(), 1);
        assert_eq!(dropped, 1);
    }

    #[test]
    fn a_digest_config_takes_defaults_for_what_is_missing_or_wrong() {
        let cfg = parse_digest_config(
            &json!({ "feeds": ["a", 3, "b"], "interests": "rust", "hours": 0, "max": "9" }),
            24,
            6,
            "feeds",
            "interests",
        );
        assert_eq!(cfg.list, vec!["a", "b"]);
        assert_eq!(cfg.text, "rust");
        assert_eq!(cfg.hours, 24);
        assert_eq!(cfg.max, 6);
        let cfg = parse_digest_config(&Value::Null, 24, 6, "feeds", "interests");
        assert!(cfg.list.is_empty());
        assert_eq!(cfg.text, "");
    }
}
