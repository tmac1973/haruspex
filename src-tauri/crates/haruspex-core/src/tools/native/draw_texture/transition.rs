//! `draw_texture` with `kind: "transition"`: the 16 edge tiles where two of
//! the project's textures meet (top), or platform ground against air with a
//! cap on its upward faces (side), drawn from the recipes those textures were
//! drawn from.

use serde_json::{json, Value};

use super::io::{named_path, writable, write};
use super::{object, png_data_url, refuse, text, Call};
use crate::image_ops::ops::{
    texture_transition_preview, texture_transition_render, texture_transition_validate,
    texture_validate,
};
use crate::image_ops::texture::seed_of;
use crate::image_ops::texture::transition::{TransitionEdge, TransitionView};
use crate::image_ops::texture::transition_map::{tab_json, transition_files, transition_map};
use crate::image_ops::texture::TextureRecipe;
use crate::tools::delegates::{ToolOutput, IMAGE_ATTACHED_NOTE};
use crate::tools::registry::ToolExecContext;

#[derive(Debug, PartialEq)]
struct Input {
    view: TransitionView,
    /// Material A (top) or the solid (side).
    recipe: Value,
    /// Material B (top) or the cap (side, optional).
    other: Option<Value>,
    edge: Value,
    /// The texture files the recipes were drawn into, to match their seeds.
    seed_from: Option<String>,
    seed_from_b: Option<String>,
}

/// The call's transition arguments, or what is missing from them.
fn parse(args: &Value) -> Result<Input, String> {
    let view = match args.get("view").and_then(Value::as_str) {
        Some("top") => TransitionView::Top,
        Some("side") => TransitionView::Side,
        _ => {
            return Err(
                "A transition needs \"view\": \"top\" for two ground textures, \"side\" for \
                 platforms."
                    .into(),
            )
        }
    };
    let top = view == TransitionView::Top;
    let recipe = object(args, "recipe")
        .ok_or("A transition needs \"recipe\": the first material's, or the solid's.")?;
    let other = object(args, if top { "recipe_b" } else { "cap" });
    if top && other.is_none() {
        return Err("A top transition needs \"recipe_b\": the second material's.".into());
    }
    Ok(Input {
        view,
        recipe,
        other,
        edge: args
            .get("edge")
            .filter(|e| !e.is_null())
            .cloned()
            .unwrap_or_else(|| json!({})),
        seed_from: text(args, "seed_from"),
        seed_from_b: text(args, "seed_from_b").filter(|_| top),
    })
}

/// Refuse a recipe or an edge that can't be drawn, naming the argument.
fn check(t: &Input) -> Result<(), String> {
    texture_validate(t.recipe.clone()).map_err(|e| format!("recipe was refused: {e}"))?;
    if let Some(other) = &t.other {
        let name = match t.view {
            TransitionView::Top => "recipe_b",
            TransitionView::Side => "cap",
        };
        texture_validate(other.clone()).map_err(|e| format!("{name} was refused: {e}"))?;
    }
    texture_transition_validate(t.view, t.edge.clone())
        .map_err(|e| format!("edge was refused: {e}"))
}

fn render(t: &Input, call: &Call, target: &str, ctx: &ToolExecContext) -> Result<Vec<u8>, String> {
    let recipe = |v: Value| serde_json::from_value::<TextureRecipe>(v).map_err(|e| e.to_string());
    // A material's tiles were seeded from the file they went to; the same
    // seed makes the set's plain tiles those tiles exactly.
    let seed = |from: &Option<String>, tag: &str| match from {
        Some(from) => seed_of(&named_path(from, ctx.workdir.as_deref())),
        None => seed_of(&format!("{target}#{tag}")),
    };
    let other_tag = match t.view {
        TransitionView::Top => "b",
        TransitionView::Side => "cap",
    };
    texture_transition_render(
        t.view,
        recipe(t.recipe.clone())?,
        t.other.clone().map(recipe).transpose()?,
        serde_json::from_value::<TransitionEdge>(t.edge.clone()).map_err(|e| e.to_string())?,
        call.size,
        seed(&t.seed_from, "a"),
        seed(&t.seed_from_b, other_tag),
        call.palette.clone(),
    )
}

/// Draw the set, write the sheet and its JSON map, and show the model a map.
pub async fn draw(args: &Value, call: &Call, ctx: &ToolExecContext) -> ToolOutput {
    let t = match parse(args).and_then(|t| check(&t).map(|()| t)) {
        Ok(t) => t,
        Err(e) => return refuse(e),
    };
    let workdir = ctx.workdir.as_deref();
    let (sheet_path, json_path) = transition_files(&call.path);
    let files = writable(&sheet_path, workdir, call.overwrite)
        .and_then(|sheet| Ok((sheet, writable(&json_path, workdir, call.overwrite)?)));
    let (sheet_file, json_file) = match files {
        Ok(files) => files,
        Err(e) => return refuse(e),
    };

    let target = named_path(&sheet_path, workdir);
    let sheet = match render(&t, call, &target, ctx) {
        Ok(sheet) => sheet,
        Err(e) => return refuse(format!("Could not draw it: {e}")),
    };
    let map = match t.view {
        TransitionView::Top => transition_map(t.view, call.size, "a", Some("b")),
        TransitionView::Side => {
            let cap = t.other.is_some().then_some("cap");
            transition_map(t.view, call.size, "solid", cap)
        }
    };
    let shown = match (
        tab_json(&map),
        texture_transition_preview(t.view, sheet.clone(), call.size),
    ) {
        (Ok(json), Ok(preview)) => (format!("{json}\n"), preview),
        (Err(e), _) | (_, Err(e)) => return refuse(format!("Could not draw it: {e}")),
    };
    let (json, preview) = shown;
    for (file, bytes) in [(&sheet_file, &sheet[..]), (&json_file, json.as_bytes())] {
        if let Err(e) = write(ctx, file, bytes).await {
            return refuse(e);
        }
    }

    let which = match t.view {
        TransitionView::Top => "In the JSON, \"a\" is recipe and \"b\" is recipe_b.",
        TransitionView::Side => "In the JSON, \"solid\" is recipe and \"air\" is empty.",
    };
    let size = call.size;
    let note = format!(
        "Wrote {target} and {} (16 tiles, {size}×{size} each, in a 4×4 sheet; the JSON names \
         each tile's corners). {which} {IMAGE_ATTACHED_NOTE} The image shows the set laid out as \
         a small map. If a border looks like a straight seam or the rim is too loud, change edge \
         and draw again with overwrite: true.",
        named_path(&json_path, workdir)
    );
    ToolOutput::with_picture(note, target, png_data_url(&preview))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a() -> Value {
        json!({ "kind": "grass" })
    }
    fn b() -> Value {
        json!({ "kind": "sand" })
    }

    #[test]
    fn it_names_what_is_missing() {
        let says = |args: Value, want: &str| {
            let e = parse(&args).unwrap_err();
            assert!(e.contains(want), "{want}: {e}");
        };
        says(json!({ "recipe": a() }), "needs \"view\"");
        says(json!({ "view": "front", "recipe": a() }), "needs \"view\"");
        says(json!({ "view": "side" }), "needs \"recipe\"");
        says(
            json!({ "view": "side", "recipe": [a()] }),
            "needs \"recipe\"",
        );
        says(
            json!({ "view": "top", "recipe": a(), "cap": b() }),
            "needs \"recipe_b\"",
        );
    }

    #[test]
    fn a_top_set_reads_both_seeds_and_a_side_set_only_the_first() {
        let top = parse(&json!({
            "view": "top", "recipe": a(), "recipe_b": b(), "edge": { "wobble": 0.2 },
            "seed_from": "  a.png ", "seed_from_b": "b.png"
        }))
        .unwrap();
        assert_eq!(top.other, Some(b()));
        assert_eq!(top.edge, json!({ "wobble": 0.2 }));
        assert_eq!(top.seed_from.as_deref(), Some("a.png"));
        assert_eq!(top.seed_from_b.as_deref(), Some("b.png"));

        let side = parse(&json!({ "view": "side", "recipe": a(), "seed_from_b": "b.png" }));
        let side = side.unwrap();
        assert_eq!((side.other, side.seed_from_b), (None, None));
        assert_eq!(side.edge, json!({}));

        let blank = parse(&json!({
            "view": "top", "recipe": a(), "recipe_b": b(), "seed_from": "  ", "seed_from_b": 4
        }))
        .unwrap();
        assert_eq!((blank.seed_from, blank.seed_from_b), (None, None));
    }
}
