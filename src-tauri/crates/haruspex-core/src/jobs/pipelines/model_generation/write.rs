//! Writing a models spec back to disk. Ports
//! `src/lib/models3d/spec/write.ts`.
//!
//! Keys in a fixed order with two-space indentation, like the asset spec, so
//! a job that rewrites the file makes a minimal diff. The text must match the
//! window's byte for byte, so it is written by hand: keys in the TS order and
//! numbers as `JSON.stringify` writes them.

use serde_json::Value;

use crate::jobs::specs::assets::js_number_string;

use super::spec::{MadeFrom, ModelClip, ModelEntry, ModelSpec};

/// A number as `JSON.stringify` writes it: as `String(n)` does, but `null`
/// for NaN and the infinities.
pub fn json_number(x: f64) -> String {
    if x.is_finite() {
        js_number_string(x)
    } else {
        "null".to_string()
    }
}

/// A string as JSON text. `JSON.stringify` and serde_json escape the same
/// characters, in the same lowercase `\u00xx` form.
pub fn json_string(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

/// A list as `JSON.stringify(_, null, 2)` writes it at `indent`: `[]` when
/// empty, else one item a line.
fn json_array(items: Vec<String>, indent: &str) -> String {
    if items.is_empty() {
        return "[]".to_string();
    }
    let inner = format!("{indent}  ");
    let body: Vec<String> = items.iter().map(|i| format!("{inner}{i}")).collect();
    format!("[\n{}\n{indent}]", body.join(",\n"))
}

/// An object as `JSON.stringify(_, null, 2)` writes it at `indent`, keys in
/// the order given. The values are JSON text already.
fn json_object(fields: Vec<(&str, String)>, indent: &str) -> String {
    let inner = format!("{indent}  ");
    let body: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{inner}{}: {v}", json_string(k)))
        .collect();
    format!("{{\n{}\n{indent}}}", body.join(",\n"))
}

fn render_clip(c: &ModelClip, indent: &str) -> String {
    let mut fields = vec![
        ("name", json_string(&c.name)),
        ("seconds", json_number(c.seconds)),
        ("loop", c.looping.to_string()),
    ];
    if let Some(airborne) = c.airborne {
        fields.push(("airborne", airborne.to_string()));
    }
    fields.push(("action", json_string(&c.action)));
    json_object(fields, indent)
}

fn render_entry(e: &ModelEntry, indent: &str) -> String {
    let inner = format!("{indent}  ");
    let clip_indent = format!("{inner}  ");
    let mut fields = vec![
        ("id", json_string(&e.id)),
        ("title", json_string(&e.title)),
        ("description", json_string(&e.description)),
    ];
    // Left out when they say nothing, so a spec of code-made models reads as
    // it did before there was a choice.
    if e.made_from != MadeFrom::Code {
        fields.push(("made_from", json_string(e.made_from.name())));
    }
    if e.humanoid {
        fields.push(("body", json_string("humanoid")));
    }
    fields.push(("height_m", json_number(e.height_m)));
    if let Some(h) = &e.held_by {
        let held = vec![("id", json_string(&h.id)), ("hand", json_string(&h.hand))];
        fields.push(("held_by", json_object(held, &inner)));
    }
    fields.extend([
        (
            "parts",
            json_array(e.parts.iter().map(|p| json_string(p)).collect(), &inner),
        ),
        (
            "clips",
            json_array(
                e.clips
                    .iter()
                    .map(|c| render_clip(c, &clip_indent))
                    .collect(),
                &inner,
            ),
        ),
        ("dir", json_string(&e.dir)),
    ]);
    json_object(fields, indent)
}

/// The file text (`renderModelSpec`): `JSON.stringify(spec, null, 2)` in a
/// fixed key order, and a newline.
pub fn render_model_spec(spec: &ModelSpec) -> String {
    let entries = spec
        .entries
        .iter()
        .map(|e| render_entry(e, "    "))
        .collect();
    let text = json_object(
        vec![
            ("version", "1".to_string()),
            ("style", json_string(&spec.style)),
            ("entries", json_array(entries, "  ")),
        ],
        "",
    );
    format!("{text}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::spec::fixtures::{entry, spec_of};

    #[test]
    fn writes_numbers_as_json_stringify_does() {
        assert_eq!(json_number(2.0), "2");
        assert_eq!(json_number(1.8), "1.8");
        assert_eq!(json_number(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(json_number(-0.0), "0");
        assert_eq!(json_number(f64::NAN), "null");
        assert_eq!(json_number(f64::INFINITY), "null");
        assert_eq!(json_number(0.000001), "0.000001");
        assert_eq!(json_number(1.5e-7), "1.5e-7");
        assert_eq!(json_number(1e21), "1e+21");
        assert_eq!(
            json_number(123456789012345680000.0),
            "123456789012345680000"
        );
    }

    #[test]
    fn renders_no_entries_as_an_empty_list() {
        let s = ModelSpec {
            style: "s".into(),
            entries: Vec::new(),
        };
        assert_eq!(
            render_model_spec(&s),
            "{\n  \"version\": 1,\n  \"style\": \"s\",\n  \"entries\": []\n}\n"
        );
    }

    /// The text `JSON.stringify` wrote for this spec (checked with node).
    #[test]
    fn renders_a_spec_exactly_as_the_window_does() {
        let mut fox = entry("fox");
        fox.description = "a \"quick\" fox\nwith a tab\t and é".into();
        fox.clips[0].airborne = Some(false);
        fox.height_m = f64::NAN;
        let text = render_model_spec(&spec_of(vec![fox]));
        let expected = "{\n  \"version\": 1,\n  \"style\": \"low-poly, flat colours, warm \
            palette\",\n  \"entries\": [\n    {\n      \"id\": \"fox\",\n      \"title\": \
            \"Fox\",\n      \"description\": \"a \\\"quick\\\" fox\\nwith a tab\\t and é\",\n      \
            \"height_m\": null,\n      \"parts\": [\n        \"head\",\n        \"tail\"\n      \
            ],\n      \"clips\": [\n        {\n          \"name\": \"walk\",\n          \
            \"seconds\": 1,\n          \"loop\": true,\n          \"airborne\": false,\n          \
            \"action\": \"trots forward\"\n        }\n      ],\n      \"dir\": \
            \"assets/generated/model/fox/\"\n    }\n  ]\n}\n";
        assert_eq!(text, expected);
    }
}
