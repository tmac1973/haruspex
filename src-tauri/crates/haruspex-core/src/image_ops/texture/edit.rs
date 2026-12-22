//! Small edits to a recipe: `changes`, each a dotted path and its new value.

use serde::Deserialize;
use serde_json::{Map, Value};

/// Most changes one call may make.
pub const MAX_CHANGES: usize = 20;

/// One edit. `at` is a dotted path from the recipe's root: a number indexes a
/// list and `+` appends to one. `value: null` removes what is there.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    at: String,
    /// Always written, so a forgotten value isn't read as a removal.
    #[serde(deserialize_with = "Value::deserialize")]
    value: Value,
}

/// `recipe` with `changes` made in order. The result is not validated: the
/// caller does that, as for any recipe.
pub fn apply(mut recipe: Value, changes: &Value) -> Result<Value, String> {
    let changes: Vec<Change> = serde_json::from_value(changes.clone())
        .map_err(|e| format!("changes is a list of {{ \"at\", \"value\" }}: {e}"))?;
    if changes.len() > MAX_CHANGES {
        return Err(format!("changes: at most {MAX_CHANGES}."));
    }
    // A bare base has no list to append its first layer to.
    if let Some(root) = recipe.as_object_mut() {
        root.entry("layers")
            .or_insert_with(|| Value::Array(Vec::new()));
    }
    for (i, change) in changes.into_iter().enumerate() {
        apply_one(&mut recipe, &change.at, change.value)
            .map_err(|e| format!("changes[{i}]: {e}"))?;
    }
    Ok(recipe)
}

fn apply_one(recipe: &mut Value, at: &str, value: Value) -> Result<(), String> {
    // A refused recipe names a field `layers[0].color`, so that form works too.
    let dotted = at.replace('[', ".").replace(']', "");
    let keys: Vec<&str> = dotted.split('.').map(str::trim).collect();
    let (last, parents) = keys.split_last().expect("split gives at least one");
    if keys.iter().any(|k| k.is_empty()) {
        return Err(format!(
            "\"{at}\" is not a path: write it like layers.0.colors."
        ));
    }
    let mut here = recipe;
    for (depth, key) in parents.iter().enumerate() {
        let missing = not_there(at, &parents[..depth], here);
        here = match here {
            Value::Object(map) => map.get_mut(*key),
            Value::Array(list) => key.parse::<usize>().ok().and_then(|n| list.get_mut(n)),
            _ => None,
        }
        .ok_or(missing)?;
    }
    let missing = not_there(at, parents, here);
    match here {
        Value::Object(map) => set_key(map, last, value).ok_or(missing),
        Value::Array(list) => set_item(list, last, value).ok_or(missing),
        _ => Err(missing),
    }
}

/// A key that isn't there yet can be set (`relief` on a layer without it):
/// the recipe's own check refuses a name that means nothing.
fn set_key(map: &mut Map<String, Value>, key: &str, value: Value) -> Option<()> {
    if value.is_null() {
        return map.remove(key).map(|_| ());
    }
    map.insert(key.to_string(), value);
    Some(())
}

fn set_item(list: &mut Vec<Value>, key: &str, value: Value) -> Option<()> {
    if key == "+" {
        if value.is_null() {
            return None;
        }
        list.push(value);
        return Some(());
    }
    let n = key.parse::<usize>().ok().filter(|n| *n < list.len())?;
    if value.is_null() {
        list.remove(n);
    } else {
        list[n] = value;
    }
    Some(())
}

/// Why `at` can't be followed past `parents`, with what is there instead.
fn not_there(at: &str, parents: &[&str], here: &Value) -> String {
    let place = match parents {
        [] => "the recipe".to_string(),
        _ => parents.join("."),
    };
    let has = match here {
        Value::Object(map) => {
            let keys: Vec<&str> = map.keys().map(String::as_str).collect();
            format!("has {}", keys.join(", "))
        }
        Value::Array(list) => {
            let items: Vec<String> = list
                .iter()
                .enumerate()
                .map(|(i, v)| match v.get("type").and_then(Value::as_str) {
                    Some(kind) => format!("{i} ({kind})"),
                    None => i.to_string(),
                })
                .collect();
            match items.is_empty() {
                true => "is an empty list; + appends".to_string(),
                false => format!("has {}; + appends", items.join(", ")),
            }
        }
        _ => "is a single value".to_string(),
    };
    format!("there is no \"{at}\": {place} {has}.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn recipe() -> Value {
        json!({
            "base": { "ramp": ["#202020", "#404040"], "cells": 4 },
            "layers": [
                { "type": "stones", "cells": 5, "gap": 1, "colors": ["#777777"], "mortar": "#333333" },
                { "type": "speckle", "color": "#555555", "amount": 0.1 }
            ]
        })
    }

    fn edited(changes: Value) -> Value {
        apply(recipe(), &changes).unwrap()
    }

    fn refused(changes: Value) -> String {
        apply(recipe(), &changes).unwrap_err()
    }

    #[test]
    fn it_replaces_appends_and_removes_in_order() {
        let r = edited(json!([
            { "at": "layers.1.color", "value": "#666666" },
            { "at": "layers[0].colors[0]", "value": "#888888" },
            { "at": "layers.0.relief", "value": 0.5 },
            { "at": "layers.0.colors.+", "value": "#999999" },
            { "at": "base.cells", "value": null }
        ]));
        assert_eq!(r["layers"][1]["color"], "#666666");
        assert_eq!(r["layers"][0]["colors"], json!(["#888888", "#999999"]));
        assert_eq!(r["layers"][0]["relief"], 0.5);
        assert!(r["base"].get("cells").is_none());

        // The second change sees what the first left.
        let r = edited(json!([
            { "at": "layers.0", "value": null },
            { "at": "layers.0.amount", "value": 0.2 }
        ]));
        assert_eq!(r["layers"].as_array().unwrap().len(), 1);
        assert_eq!(r["layers"][0]["amount"], 0.2);
    }

    #[test]
    fn a_bare_base_takes_its_first_layer() {
        let bare = json!({ "base": { "ramp": ["#202020", "#404040"] } });
        let r = apply(
            bare,
            &json!([{ "at": "layers.+", "value": { "type": "grid" } }]),
        )
        .unwrap();
        assert_eq!(r["layers"][0]["type"], "grid");
    }

    #[test]
    fn a_path_that_is_not_there_says_what_is() {
        let e = refused(json!([{ "at": "layers.2.color", "value": "#111111" }]));
        assert!(e.contains("no \"layers.2.color\""), "{e}");
        assert!(e.contains("layers has 0 (stones), 1 (speckle)"), "{e}");
        let e = refused(json!([{ "at": "layer.0.color", "value": "#111111" }]));
        assert!(e.contains("the recipe has base, layers"), "{e}");
        let e = refused(json!([{ "at": "layers.1.relief", "value": null }]));
        assert!(e.contains("layers.1 has"), "{e}");
        let e = refused(json!([{ "at": "base.cells.0", "value": 1 }]));
        assert!(e.contains("base.cells is a single value"), "{e}");
        assert!(refused(json!([{ "at": "", "value": 1 }])).contains("not a path"));
    }

    #[test]
    fn a_change_needs_its_value_and_there_is_a_limit() {
        assert!(refused(json!([{ "at": "base.cells" }])).contains("value"));
        assert!(refused(json!({ "at": "base.cells", "value": 1 })).contains("list"));
        let many = vec![json!({ "at": "base.cells", "value": 5 }); MAX_CHANGES + 1];
        assert!(refused(Value::Array(many)).contains("at most 20"));
    }
}
