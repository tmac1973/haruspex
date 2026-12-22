//! `draw_texture` with `kind: "transition"`: the 16 edge tiles where two of
//! the project's textures meet (top), or platform ground against air with a
//! cap on its upward faces (side), drawn from those textures' files or the
//! recipes they were drawn from.

use serde_json::{json, Value};

use super::io::{named_path, read, writable, write};
use super::material::{first, material, Material};
use super::{png_data_url, refuse, text, Call, FORMAT_HINT};
use crate::image_ops::ops::{
    texture_transition_preview, texture_transition_render, texture_transition_validate,
    texture_validate,
};
use crate::image_ops::texture::drawn::{drawn_of, Style};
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
    a: Material,
    /// Material B (top) or the cap (side, optional).
    other: Option<Material>,
    edge: Value,
    /// The texture files the materials were drawn into, to match their seeds.
    /// A material that is itself a file brings its own.
    seed_from: Option<String>,
    seed_from_b: Option<String>,
}

/// The call's transition arguments, or what is missing from them.
async fn parse(args: &Value, ctx: &ToolExecContext) -> Result<Input, String> {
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
    if args.get("style").and_then(Value::as_str) == Some("smooth") || args.get("maps").is_some() {
        return Err("A transition has no smooth style and no maps: it is for 2D tiles.".into());
    }
    if args
        .get("changes")
        .and_then(Value::as_array)
        .is_some_and(|c| !c.is_empty())
    {
        return Err(
            "A transition takes no \"changes\": change the texture first, then draw the set from \
             its file."
                .into(),
        );
    }
    let a = first(args, ctx).await?;
    let other = material(args, if top { "recipe_b" } else { "cap" }, ctx).await?;
    let smooth = |m: &Material| m.style == Style::Smooth;
    if smooth(&a) || other.as_ref().is_some_and(smooth) {
        return Err("A transition is drawn from pixel textures, not smooth ones.".into());
    }
    if top && other.is_none() {
        return Err("A top transition needs \"recipe_b\": the second material's.".into());
    }
    Ok(Input {
        view,
        a,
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
    texture_validate(t.a.recipe.clone())
        .map_err(|e| format!("recipe was refused: {e} {FORMAT_HINT}"))?;
    if let Some(other) = &t.other {
        let name = match t.view {
            TransitionView::Top => "recipe_b",
            TransitionView::Side => "cap",
        };
        texture_validate(other.recipe.clone())
            .map_err(|e| format!("{name} was refused: {e} {FORMAT_HINT}"))?;
    }
    texture_transition_validate(t.view, t.edge.clone())
        .map_err(|e| format!("edge was refused: {e}"))
}

/// The seed a material's texture was drawn with, so the set's plain tiles are
/// that texture's exactly: what its file says, or for a file from before
/// textures said it, the seed its path gives.
async fn seed(
    from: Option<&str>,
    material: Option<&Material>,
    fallback: String,
    ctx: &ToolExecContext,
) -> u32 {
    let workdir = ctx.workdir.as_deref();
    match from {
        Some(from) => match read(from, workdir).await.ok().and_then(|b| drawn_of(&b)) {
            Some(drawn) => drawn.seed,
            None => seed_of(&named_path(from, workdir)),
        },
        None => material
            .and_then(|m| m.seed)
            .unwrap_or_else(|| seed_of(&fallback)),
    }
}

async fn render(
    t: &Input,
    call: &Call,
    size: u32,
    target: &str,
    ctx: &ToolExecContext,
) -> Result<Vec<u8>, String> {
    let recipe = |m: &Material| {
        serde_json::from_value::<TextureRecipe>(m.recipe.clone()).map_err(|e| e.to_string())
    };
    let other_tag = match t.view {
        TransitionView::Top => "b",
        TransitionView::Side => "cap",
    };
    let other = t.other.as_ref();
    let from = t.seed_from.as_deref();
    let seed_a = seed(from, Some(&t.a), format!("{target}#a"), ctx).await;
    let from_b = t.seed_from_b.as_deref();
    let seed_b = seed(from_b, other, format!("{target}#{other_tag}"), ctx).await;
    // Colours the call asks for are the whole sheet's; otherwise each material
    // keeps those its texture has.
    let own = match call.palette.is_empty() {
        true => [
            t.a.palette.clone(),
            other.map(|o| o.palette.clone()).unwrap_or_default(),
        ],
        false => Default::default(),
    };
    texture_transition_render(
        t.view,
        recipe(&t.a)?,
        other.map(recipe).transpose()?,
        serde_json::from_value::<TransitionEdge>(t.edge.clone()).map_err(|e| e.to_string())?,
        size,
        seed_a,
        seed_b,
        call.palette.clone(),
        own,
    )
}

/// Draw the set, write the sheet and its JSON map, and show the model a map.
pub async fn draw(args: &Value, call: &Call, ctx: &ToolExecContext) -> ToolOutput {
    let parsed = parse(args, ctx).await;
    let t = match parsed.and_then(|t| check(&t).map(|()| t)) {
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
    let size = call.size(&t.a);
    let sheet = match render(&t, call, size, &target, ctx).await {
        Ok(sheet) => sheet,
        Err(e) => return refuse(format!("Could not draw it: {e}")),
    };
    let map = match t.view {
        TransitionView::Top => transition_map(t.view, size, "a", Some("b")),
        TransitionView::Side => {
            let cap = t.other.is_some().then_some("cap");
            transition_map(t.view, size, "solid", cap)
        }
    };
    let shown = match (
        tab_json(&map),
        texture_transition_preview(t.view, sheet.clone(), size),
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
        TransitionView::Top => "In the JSON, \"a\" is the first material and \"b\" is recipe_b.",
        TransitionView::Side => "In the JSON, \"solid\" is the ground and \"air\" is empty.",
    };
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
    use super::super::tests::ctx_for;
    use super::*;

    fn a() -> Value {
        json!({ "kind": "grass" })
    }
    fn b() -> Value {
        json!({ "kind": "sand" })
    }

    async fn parsed(args: Value) -> Result<Input, String> {
        parse(&args, &ctx_for(std::path::Path::new("/nowhere"))).await
    }

    #[tokio::test]
    async fn it_names_what_is_missing() {
        for (args, want) in [
            (json!({ "recipe": a() }), "needs \"view\""),
            (json!({ "view": "front", "recipe": a() }), "needs \"view\""),
            (json!({ "view": "side" }), "Pass \"from\""),
            (json!({ "view": "side", "recipe": [a()] }), "Pass \"from\""),
            (
                json!({ "view": "top", "recipe": a(), "cap": b() }),
                "needs \"recipe_b\"",
            ),
            (
                json!({ "view": "side", "from": "dirt", "changes": [{ "at": "x", "value": 1 }] }),
                "takes no \"changes\"",
            ),
            (
                json!({ "view": "side", "from": "dirt", "cap": "lava" }),
                "no preset \"lava\"",
            ),
        ] {
            let e = parsed(args).await.unwrap_err();
            assert!(e.contains(want), "{want}: {e}");
        }
    }

    #[tokio::test]
    async fn a_top_set_reads_both_seeds_and_a_side_set_only_the_first() {
        let top = parsed(json!({
            "view": "top", "recipe": a(), "recipe_b": b(), "edge": { "wobble": 0.2 },
            "seed_from": "  a.png ", "seed_from_b": "b.png"
        }))
        .await
        .unwrap();
        assert_eq!(top.other.unwrap().recipe, b());
        assert_eq!(top.edge, json!({ "wobble": 0.2 }));
        assert_eq!(top.seed_from.as_deref(), Some("a.png"));
        assert_eq!(top.seed_from_b.as_deref(), Some("b.png"));

        let side = json!({ "view": "side", "recipe": a(), "seed_from_b": "b.png" });
        let side = parsed(side).await.unwrap();
        assert_eq!((side.other, side.seed_from_b), (None, None));
        assert_eq!(side.edge, json!({}));

        let blank = parsed(json!({
            "view": "top", "recipe": a(), "recipe_b": b(), "seed_from": "  ", "seed_from_b": 4
        }))
        .await
        .unwrap();
        assert_eq!((blank.seed_from, blank.seed_from_b), (None, None));
    }
}
