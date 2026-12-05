//! The asset job's own forced tools, and the parsers of their arguments.
//! Ports `src/lib/agent/jobs/types/asset-generation/tools.ts`.
//!
//! A forced tool's schema is the contract between a prompt and a parser,
//! which is easier to keep honest when both live in the same folder. Each
//! schema is the TypeScript's, string for string. No registry tool backs
//! them: a turn offers one as its only tool and forces it (see
//! `deps::ForcedTurn`), and the loop records the call without running
//! anything.
//!
//! Guided planning's `submit_plan_asset_spec` lives in `jobs::specs::assets`,
//! with the structs it fills; it is re-exported here. The job's own spec
//! tool, `submit_asset_spec`, is registered with the coding tools in the
//! window (`src/lib/agent/tools/coding.ts`); here it is only ever forced.

use serde_json::{json, Value};

use crate::tools::ToolDefinition;

pub use crate::jobs::specs::assets::{submit_plan_asset_spec_tool, SUBMIT_PLAN_ASSET_SPEC_TOOL};

pub const SUBMIT_ASSET_SPEC_TOOL: &str = "submit_asset_spec";

/// The spec stage's tool (`SUBMIT_ASSET_SPEC_TOOL` in
/// `src/lib/agent/tools/coding.ts`). Deliberately no `id` and no `out`: the
/// runner assigns both (`derive::derive_spec`), so a model cannot rename a
/// thing halfway down a list, collide two paths, or escape the project.
pub fn submit_asset_spec_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_ASSET_SPEC_TOOL,
        "Report the list of images this project needs, as structured data. Call this \
         exactly once, at the end. Cover everything the project actually needs and \
         nothing it does not.",
        json!({
            "type": "object",
            "properties": {
                "style": {
                    "type": "object",
                    "description": "What every asset has in common. This is what makes the \
                        set cohere.",
                    "properties": {
                        "prompt": {
                            "type": "string",
                            "description": "The look, appended to every asset prompt. ONE SHORT \
                                LINE, at most about 25 words: the image model reads only the \
                                first 77 tokens of a prompt, and a long style pushes the subject \
                                out of that window. Medium, line weight and saturation only. \
                                e.g. \"flat pixel art, limited palette, thick dark outline, no \
                                gradients\". Never a colour scheme (it tints every asset), a \
                                subject, a camera angle or a genre."
                        },
                        "negativePrompt": {
                            "type": "string",
                            "description": "What every asset must avoid, e.g. \"photo, 3d \
                                render, gradient\"."
                        }
                    },
                    "required": ["prompt"]
                },
                "anchorSheet": {
                    "type": "string",
                    "description": "The one sheet name, from the entries, whose subjects \
                        together show the set's look best. It is generated first, for \
                        approval before the rest. Not four characters, not four icons: a spread."
                },
                "entries": {
                    "type": "array",
                    "description": "Every image the project needs.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "title": {
                                "type": "string",
                                "description": "What the thing is, e.g. \"Iron sword\". Two or \
                                    three words."
                            },
                            "kind": {
                                "type": "string",
                                "enum": ["sprite", "texture", "icon"],
                                "description": "sprite: an object or character on a transparent \
                                    background. texture: ground or wall that must tile \
                                    seamlessly. icon: a small UI symbol."
                            },
                            "prompt": {
                                "type": "string",
                                "description": "What to draw, subject only, with its own colours \
                                    — the shared style is added automatically. e.g. \"a straight \
                                    iron longsword, blade upward\". For a texture, the surface \
                                    alone: \"seamless\" or \"tiling\" draws a grid."
                            },
                            "sheet": {
                                "type": "string",
                                "description": "Sprites and icons only. A short group name, e.g. \
                                    \"items\" or \"characters\": entries with the same name are \
                                    drawn together on one sheet, at one scale and from one view. \
                                    Group things that belong side by side; never a coin with a \
                                    building."
                            },
                            "negativePrompt": {
                                "type": "string",
                                "description": "Anything to avoid for this asset in particular. \
                                    Usually omitted."
                            },
                            "notes": {
                                "type": "string",
                                "description": "A note for whoever reads the file. Never affects \
                                    generation."
                            }
                        },
                        "required": ["title", "kind", "prompt"]
                    }
                },
                "transitions": {
                    "type": "array",
                    "description": "Edge tile sets where textures meet: \"top\" for two ground \
                        textures that touch on the map, \"side\" for platform ground against \
                        air. Both name texture entries.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "title": {
                                "type": "string",
                                "description": "A short name, e.g. \"Grass to dirt\"."
                            },
                            "view": { "type": "string", "enum": ["top", "side"] },
                            "a": {
                                "type": "string",
                                "description": "The title of a texture entry: one material, or \
                                    the platform ground."
                            },
                            "b": {
                                "type": "string",
                                "description": "Top only: the title of the other texture entry."
                            },
                            "cap": {
                                "type": "string",
                                "description": "Side only, optional: the title of the texture on \
                                    its upward faces (grass on dirt)."
                            }
                        },
                        "required": ["view", "a"]
                    }
                }
            },
            "required": ["style", "entries"]
        }),
    )
}

pub const SUBMIT_ASSET_JUDGEMENT_TOOL: &str = "submit_asset_judgement";

/// What the vision judge reports about one generated asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetJudgement {
    pub ok: bool,
    pub reason: String,
}

/// The judge's tool, as the model is offered it.
pub fn submit_asset_judgement_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_ASSET_JUDGEMENT_TOOL,
        "Report whether the generated image is usable. Call this exactly once, at the end, \
         whatever you decide.",
        json!({
            "type": "object",
            "properties": {
                "ok": {
                    "type": "boolean",
                    "description": "True if the image clearly shows the requested subject AND \
                        matches the style of the reference sheet. False otherwise."
                },
                "reason": {
                    "type": "string",
                    "description": "One sentence saying what you saw. Required whether ok is \
                        true or false — a rejection nobody can read is a rejection nobody can \
                        act on."
                }
            },
            "required": ["ok", "reason"]
        }),
    )
}

/// Read one judgement out of a tool call, defensively. `None` without a
/// boolean verdict.
pub fn parse_judgement(args: Option<&Value>) -> Option<AssetJudgement> {
    let args = args?;
    let ok = args.get("ok")?.as_bool()?;
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let reason = match (reason.is_empty(), ok) {
        (false, _) => reason.to_string(),
        (true, true) => "Accepted.".into(),
        (true, false) => "Rejected without a reason.".into(),
    };
    Some(AssetJudgement { ok, reason })
}

pub const SUBMIT_TEXTURE_RECIPES_TOOL: &str = "submit_texture_recipes";

/// The recipe stage's answer: one recipe per texture entry.
///
/// The recipe's shape is Rust's (`image_ops::ops::texture_validate`). The
/// schema only says it is an object, so a malformed one comes back with
/// Rust's words rather than a schema refusal the model cannot act on.
pub fn submit_texture_recipes_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_TEXTURE_RECIPES_TOOL,
        "Submit a recipe for every texture you were given, and an edge for every transition \
         set. Call this exactly once.",
        json!({
            "type": "object",
            "properties": {
                "recipes": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {
                                "type": "string",
                                "description": "The texture id, exactly as given."
                            },
                            "recipe": {
                                "type": "object",
                                "description": "The recipe: { base, layers, wall_face? }."
                            },
                            "drawn": {
                                "type": "string",
                                "description": "One line saying what this recipe actually draws, \
                                    e.g. \"white brick wall with a rusted pipe\" — only what the \
                                    layers can show."
                            }
                        },
                        "required": ["id", "recipe", "drawn"]
                    }
                },
                "edges": {
                    "type": "array",
                    "description": "One per transition set you were given, if any.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {
                                "type": "string",
                                "description": "The set id, exactly as given."
                            },
                            "edge": {
                                "type": "object",
                                "description": "{ wobble?: 0–0.25, rim?: \"#rrggbb\", cap_height?: \
                                    1–8 (side sets only) }."
                            }
                        },
                        "required": ["id", "edge"]
                    }
                }
            },
            "required": ["recipes"]
        }),
    )
}

/// One submitted recipe, unchecked, with the model's line on what it draws.
#[derive(Clone, Debug, PartialEq)]
pub struct SubmittedRecipe {
    /// Always a JSON object.
    pub recipe: Value,
    /// Empty when the model left it out; the judge then falls back to the
    /// prompt.
    pub drawn: String,
}

/// What one recipe turn submitted: recipes by texture id, edges by set id.
///
/// Each list keeps the order the model wrote, one item per id: a repeated id
/// replaces the earlier value in place, as a JavaScript `Map` does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Submitted {
    pub recipes: Vec<(String, SubmittedRecipe)>,
    /// Unchecked; Rust checks each before it is used.
    pub edges: Vec<(String, Value)>,
}

impl Submitted {
    /// The recipe submitted for texture `id`.
    pub fn recipe(&self, id: &str) -> Option<&SubmittedRecipe> {
        self.recipes.iter().find(|(k, _)| k == id).map(|(_, r)| r)
    }

    /// The edge submitted for set `id`.
    pub fn edge(&self, id: &str) -> Option<&Value> {
        self.edges.iter().find(|(k, _)| k == id).map(|(_, e)| e)
    }
}

/// Set `key` in an ordered list, keeping its first position.
pub(crate) fn upsert<T>(list: &mut Vec<(String, T)>, key: String, value: T) {
    match list.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = value,
        None => list.push((key, value)),
    }
}

/// The items of `field` in `args`, or none when it is not an array.
fn items<'a>(args: Option<&'a Value>, field: &str) -> &'a [Value] {
    args.and_then(|a| a.get(field))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Read the recipes and edges out of a tool call, by trimmed id. Malformed
/// ones are dropped.
pub fn parse_submitted(args: Option<&Value>) -> Submitted {
    let mut edges = Vec::new();
    for e in items(args, "edges") {
        let id = e.get("id").and_then(Value::as_str);
        // An array passes, as `typeof [] === 'object'` does in the
        // TypeScript; Rust's check refuses it with a reason.
        let edge = e.get("edge").filter(|v| v.is_object() || v.is_array());
        if let (Some(id), Some(edge)) = (id, edge) {
            upsert(&mut edges, id.trim().to_string(), edge.clone());
        }
    }
    Submitted {
        recipes: parse_recipes(args),
        edges,
    }
}

/// Read the recipes out of a tool call, by trimmed id. Malformed ones are
/// dropped.
pub fn parse_recipes(args: Option<&Value>) -> Vec<(String, SubmittedRecipe)> {
    let mut out = Vec::new();
    for r in items(args, "recipes") {
        let Some(obj) = r.as_object() else { continue };
        let id = obj.get("id").and_then(Value::as_str);
        let recipe = obj.get("recipe").filter(|v| v.is_object());
        if let (Some(id), Some(recipe)) = (id, recipe) {
            let drawn = obj
                .get("drawn")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            upsert(
                &mut out,
                id.trim().to_string(),
                SubmittedRecipe {
                    recipe: recipe.clone(),
                    drawn,
                },
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spec_tool_asks_for_titles_not_ids_or_paths() {
        let v = serde_json::to_value(submit_asset_spec_tool()).unwrap();
        assert_eq!(v["function"]["name"], "submit_asset_spec");
        let params = &v["function"]["parameters"];
        assert_eq!(params["required"], json!(["style", "entries"]));
        let item = &params["properties"]["entries"]["items"];
        assert_eq!(item["required"], json!(["title", "kind", "prompt"]));
        assert!(item["properties"].get("id").is_none());
        assert!(item["properties"].get("out").is_none());
    }

    fn judgement(ok: bool, reason: &str) -> Option<AssetJudgement> {
        Some(AssetJudgement {
            ok,
            reason: reason.into(),
        })
    }

    #[test]
    fn a_judgement_reads_a_verdict_and_its_reason() {
        let args = json!({ "ok": false, "reason": "  Wrong colour.  " });
        assert_eq!(
            parse_judgement(Some(&args)),
            judgement(false, "Wrong colour.")
        );
    }

    #[test]
    fn a_judgement_fills_in_a_missing_or_blank_reason() {
        assert_eq!(
            parse_judgement(Some(&json!({ "ok": true }))),
            judgement(true, "Accepted.")
        );
        assert_eq!(
            parse_judgement(Some(&json!({ "ok": false, "reason": "   " }))),
            judgement(false, "Rejected without a reason.")
        );
        assert_eq!(
            parse_judgement(Some(&json!({ "ok": true, "reason": 42 }))),
            judgement(true, "Accepted.")
        );
    }

    #[test]
    fn a_judgement_is_none_without_a_boolean_verdict() {
        assert_eq!(parse_judgement(None), None);
        assert_eq!(parse_judgement(Some(&json!({}))), None);
        assert_eq!(
            parse_judgement(Some(&json!({ "ok": "true", "reason": "fine" }))),
            None
        );
    }

    #[test]
    fn submitted_reads_recipes_and_edges_by_trimmed_id() {
        let got = parse_submitted(Some(&json!({
            "recipes": [
                { "id": " grass ", "recipe": { "base": "noise" }, "drawn": " Green tufts. " }
            ],
            "edges": [{ "id": " grass-dirt ", "edge": { "kind": "blend" } }]
        })));
        assert_eq!(
            got.recipes,
            vec![(
                "grass".to_string(),
                SubmittedRecipe {
                    recipe: json!({ "base": "noise" }),
                    drawn: "Green tufts.".into()
                }
            )]
        );
        assert_eq!(
            got.edges,
            vec![("grass-dirt".to_string(), json!({ "kind": "blend" }))]
        );
    }

    #[test]
    fn submitted_drops_malformed_entries_and_keeps_the_rest() {
        let got = parse_submitted(Some(&json!({
            "recipes": [
                null,
                "grass",
                { "id": 3, "recipe": {} },
                { "id": "list", "recipe": [] },
                { "id": "none" },
                { "id": "stone", "recipe": { "base": "cells" } }
            ],
            "edges": [
                null,
                { "id": "a" },
                { "id": "b", "edge": "blend" },
                { "edge": {} },
                { "id": "c", "edge": {} }
            ]
        })));
        let ids: Vec<&str> = got.recipes.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(ids, ["stone"]);
        assert_eq!(got.recipe("stone").unwrap().drawn, "");
        let edges: Vec<&str> = got.edges.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(edges, ["c"]);
    }

    #[test]
    fn submitted_is_empty_for_missing_or_non_array_fields() {
        for args in [
            None,
            Some(json!({})),
            Some(json!({ "recipes": "x", "edges": { "id": "a" } })),
        ] {
            let got = parse_submitted(args.as_ref());
            assert!(got.recipes.is_empty());
            assert!(got.edges.is_empty());
        }
    }

    #[test]
    fn recipes_read_each_with_its_drawn_line_and_drop_malformed_ones() {
        let r = json!({ "base": { "ramp": ["#000000", "#ffffff"] }, "layers": [] });
        let got = parse_recipes(Some(&json!({
            "recipes": [
                { "id": " street ", "recipe": r, "drawn": " cracked asphalt " },
                { "id": "grass", "recipe": r },
                { "id": "bad", "recipe": "not an object" },
                { "recipe": r }
            ]
        })));
        let ids: Vec<&str> = got.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(ids, ["street", "grass"]);
        assert_eq!(got[0].1.drawn, "cracked asphalt");
        assert_eq!(got[1].1.drawn, "");
    }

    #[test]
    fn a_repeated_id_replaces_the_earlier_one_in_place() {
        let got = parse_recipes(Some(&json!({
            "recipes": [
                { "id": "a", "recipe": { "n": 1 } },
                { "id": "b", "recipe": {} },
                { "id": "a", "recipe": { "n": 2 } }
            ]
        })));
        let ids: Vec<&str> = got.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(got[0].1.recipe, json!({ "n": 2 }));
    }

    #[test]
    fn the_tools_are_named_and_require_what_the_parsers_read() {
        let j = serde_json::to_value(submit_asset_judgement_tool()).unwrap();
        assert_eq!(j["function"]["name"], SUBMIT_ASSET_JUDGEMENT_TOOL);
        assert_eq!(
            j["function"]["parameters"]["required"],
            json!(["ok", "reason"])
        );
        let r = serde_json::to_value(submit_texture_recipes_tool()).unwrap();
        assert_eq!(r["function"]["name"], SUBMIT_TEXTURE_RECIPES_TOOL);
        assert_eq!(r["function"]["parameters"]["required"], json!(["recipes"]));
    }
}
