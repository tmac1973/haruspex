//! The Video sequence job's forced tools, and the parsers of their calls.
//! Ports `src/lib/agent/jobs/types/video-sequence/tools.ts`.
//!
//! `submit_sequence_spec`: the spec turn reports the whole spec as one forced
//! call. `submit_clip_check`: the check turn says whether a clip passes. No
//! registry tool backs them: a turn offers one and forces it, and the runner
//! reads the call's arguments. Each schema is the TypeScript's, string for
//! string.

use serde_json::{json, Value};

use super::parse::{parse_sequence_spec, Parsed};
use super::progress::ClipCheck;
use crate::jobs::specs::assets::js_trim;
use crate::tools::ToolDefinition;

pub const SUBMIT_SEQUENCE_SPEC_TOOL: &str = "submit_sequence_spec";
pub const SUBMIT_CLIP_CHECK_TOOL: &str = "submit_clip_check";

/// What the spec tool replies when it runs.
pub const SPEC_RECEIVED: &str = "Spec received.";
/// What the check tool replies when it runs.
pub const CHECK_RECEIVED: &str = "Check received.";
/// The spec tool's label in the run's log (`displayLabel`).
pub const SPEC_LABEL: &str = "Writing the sequence spec";
/// The check tool's label in the run's log.
pub const CHECK_LABEL: &str = "Checking a clip";

/// A submission's arguments as spec JSON, with the runner's version, or
/// `None` when they are not an object (`submitted`).
pub fn submitted(args: &Value) -> Option<Value> {
    let mut o = args.as_object()?.clone();
    o.insert("version".into(), json!(1));
    Some(Value::Object(o))
}

/// The spec from a submission's arguments, with what is wrong with its
/// shape (`specFromSubmission`).
pub fn spec_from_submission(args: &Value) -> Parsed {
    match submitted(args) {
        Some(json) => parse_sequence_spec(&json),
        None => Parsed {
            spec: None,
            problems: vec!["The submission had no spec in it.".to_string()],
        },
    }
}

/// The `fit` property (`FIT`).
fn fit_property() -> Value {
    json!({
        "description": "\"letterbox\" (default), \"fill\", or a crop region {x, y, w, h} as \
            fractions 0–1."
    })
}

/// One section's fields.
fn section_properties() -> Value {
    json!({
        "kind": { "type": "string", "enum": ["generated", "existing", "speaking"] },
        "id": {
            "type": "string",
            "description": "A short lowercase slug, unique: \"snow\", \"forest-2\"."
        },
        "prompt": {
            "type": "string",
            "description": "generated: what happens, the subject and the camera. speaking: the \
                setting and how the person moves."
        },
        "seconds": { "type": "number", "description": "generated: how long it lasts." },
        "start_image": {
            "type": "string",
            "description": "generated: a picture in the episode folder to start from."
        },
        "keyframe_prompt": {
            "type": "string",
            "description": "generated: what the opening still shows, when not the prompt."
        },
        "negative_prompt": { "type": "string" },
        "path": {
            "type": "string",
            "description": "existing: the clip, relative to the episode folder."
        },
        "in_secs": { "type": "number", "description": "existing: where to start in it." },
        "out_secs": { "type": "number", "description": "existing: where to stop." },
        "fit": fit_property(),
        "portrait": {
            "type": "string",
            "description": "speaking: a picture of the person in the episode folder; one is \
                drawn when omitted."
        },
        "portrait_prompt": {
            "type": "string",
            "description": "speaking: who the drawn portrait shows, where and in what light, \
                when not the prompt. The style is not added."
        },
        "lines": {
            "type": "array",
            "description": "speaking: what the person says, in order.",
            "items": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "A short lowercase slug, unique in the spec."
                    },
                    "text": { "type": "string", "description": "The words, written to be heard." },
                    "voice": {
                        "type": "string",
                        "description": "A saved voice; the default when omitted."
                    }
                },
                "required": ["id", "text"]
            }
        },
        "window_join": {
            "type": "string",
            "enum": ["cut", "crossfade"],
            "description": "speaking: between its clips. Default cut."
        }
    })
}

/// The sound's fields.
fn sound_property() -> Value {
    json!({
        "type": "object",
        "properties": {
            "clip_sound": {
                "type": "boolean",
                "description": "Keep the sound the video model makes with each clip."
            },
            "music": {
                "type": "array",
                "description": "Songs, each under a run of sections.",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "A short lowercase slug." },
                        "sections": { "type": "array", "items": { "type": "string" } },
                        "caption": {
                            "type": "string",
                            "description": "What it sounds like: instruments, mood, tempo."
                        }
                    },
                    "required": ["id", "sections", "caption"]
                }
            },
            "narration": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "section": { "type": "string" },
                        "at_secs": { "type": "number", "description": "Seconds into the section." },
                        "text": { "type": "string" },
                        "voice": {
                            "type": "string",
                            "description": "A saved voice; omit for the default."
                        }
                    },
                    "required": ["section", "at_secs", "text"]
                }
            }
        }
    })
}

/// The spec tool as the model sees it (`SUBMIT_SEQUENCE_SPEC_SCHEMA`).
pub fn submit_sequence_spec_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_SEQUENCE_SPEC_TOOL,
        "Report the video as a sequence spec. Call this exactly once, at the end, with every \
         section in order, one join between each two sections, and the sound.",
        json!({
            "type": "object",
            "properties": {
                "title": { "type": "string", "description": "A short title for the video." },
                "style": {
                    "type": "string",
                    "description": "One line every clip and keyframe shares: the subject, the \
                        look and the light."
                },
                "sections": {
                    "type": "array",
                    "description": "The video in order: generated stretches, existing clips, \
                        and speaking sections (a person in a portrait saying lines, when there \
                        is a speaking model).",
                    "items": {
                        "type": "object",
                        "properties": section_properties(),
                        "required": ["kind", "id"]
                    }
                },
                "joins": {
                    "type": "array",
                    "description": "One between each two sections, in order.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": { "type": "string", "enum": ["cut", "crossfade", "transition"] },
                            "secs": { "type": "number", "description": "crossfade: up to 3 s." },
                            "prompt": {
                                "type": "string",
                                "description": "transition: what happens as one section turns \
                                    into the next."
                            }
                        },
                        "required": ["kind"]
                    }
                },
                "sound": sound_property(),
                "reanchor_every": {
                    "type": "integer",
                    "description": "Re-anchor every this many clips of a section; 0 for never."
                }
            },
            "required": ["title", "style", "sections", "joins", "sound"]
        }),
    )
}

/// The check tool as the model sees it.
pub fn submit_clip_check_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_CLIP_CHECK_TOOL,
        "Report whether the clip passes. Call this exactly once.",
        json!({
            "type": "object",
            "properties": {
                "ok": { "type": "boolean", "description": "true when both answers are yes." },
                "problem": {
                    "type": "string",
                    "description": "When ok is false: what is wrong, in one sentence."
                }
            },
            "required": ["ok"]
        }),
    )
}

/// A check's verdict from its arguments, or `None` when there is none
/// (`parseClipCheck`). A failed check with no problem says it does not
/// match.
pub fn parse_clip_check(args: &Value) -> Option<ClipCheck> {
    let ok = args.get("ok")?.as_bool()?;
    if ok {
        return Some(ClipCheck {
            ok: true,
            problem: None,
        });
    }
    let problem = args
        .get("problem")
        .and_then(Value::as_str)
        .map(js_trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("It does not match.");
    Some(ClipCheck {
        ok: false,
        problem: Some(problem.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_specs::fox_spec;
    use super::*;

    #[test]
    fn takes_a_whole_spec_whatever_version_the_model_put_on_it() {
        let mut args = serde_json::to_value(fox_spec()).unwrap();
        args["version"] = json!(7);
        let parsed = spec_from_submission(&args);
        assert_eq!(parsed.problems, Vec::<String>::new());
        assert_eq!(parsed.spec, Some(fox_spec()));
    }

    #[test]
    fn names_what_is_wrong_with_a_bad_one() {
        assert_eq!(
            spec_from_submission(&Value::Null).problems,
            ["The submission had no spec in it."]
        );
        let problems =
            spec_from_submission(&json!({ "title": "x", "sections": [{ "kind": "generated" }] }))
                .problems;
        for p in [
            "sections[0].id: missing",
            "sections[0].prompt: missing",
            "sections[0].seconds: missing",
        ] {
            assert!(problems.iter().any(|q| q == p), "{p} not in {problems:?}");
        }
    }

    #[test]
    fn reads_a_check_and_names_a_failed_one() {
        assert_eq!(
            parse_clip_check(&json!({ "ok": true, "problem": "x" })),
            Some(ClipCheck {
                ok: true,
                problem: None
            })
        );
        assert_eq!(
            parse_clip_check(&json!({ "ok": false, "problem": " the fox melted " })),
            Some(ClipCheck {
                ok: false,
                problem: Some("the fox melted".into())
            })
        );
        assert_eq!(
            parse_clip_check(&json!({ "ok": false }))
                .unwrap()
                .problem
                .as_deref(),
            Some("It does not match.")
        );
        assert_eq!(parse_clip_check(&json!({ "ok": "yes" })), None);
        assert_eq!(parse_clip_check(&Value::Null), None);
    }

    #[test]
    fn the_schemas_name_their_tools_and_what_they_need() {
        let spec = submit_sequence_spec_tool();
        assert_eq!(spec.function.name, SUBMIT_SEQUENCE_SPEC_TOOL);
        assert_eq!(
            spec.function.parameters["required"],
            json!(["title", "style", "sections", "joins", "sound"])
        );
        assert_eq!(
            spec.function.parameters["properties"]["sections"]["items"]["properties"]["fit"]
                ["description"],
            "\"letterbox\" (default), \"fill\", or a crop region {x, y, w, h} as fractions 0–1."
        );
        let check = submit_clip_check_tool();
        assert_eq!(check.function.name, SUBMIT_CLIP_CHECK_TOOL);
        assert_eq!(check.function.parameters["required"], json!(["ok"]));
    }
}
