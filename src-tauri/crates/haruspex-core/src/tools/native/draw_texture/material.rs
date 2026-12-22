//! What a call draws from: a recipe it writes out, a preset it names, or a
//! texture this tool drew, whose PNG holds its recipe, size, seed and colours.

use serde_json::Value;

use super::io::read;
use super::{is_transition, text};
use crate::image_ops::texture::drawn::{drawn_of, Style};
use crate::image_ops::texture::edit::apply;
use crate::image_ops::texture::maps::Map;
use crate::image_ops::texture::presets::{preset, preset_names};
use crate::tools::registry::ToolExecContext;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Material {
    pub recipe: Value,
    /// A drawn texture's own; None for a recipe or a preset.
    pub size: Option<u32>,
    pub seed: Option<u32>,
    pub palette: Vec<u32>,
    pub style: Style,
    /// The maps drawn beside it.
    pub maps: Vec<Map>,
    /// Whether the call didn't write the recipe out, so the model hasn't
    /// seen it.
    pub unseen: bool,
}

/// The preset or drawn texture called `name`.
async fn named(name: &str, ctx: &ToolExecContext) -> Result<Material, String> {
    if let Some(recipe) = preset(name) {
        return Ok(Material {
            recipe,
            unseen: true,
            ..Material::default()
        });
    }
    if !name.to_lowercase().ends_with(".png") {
        return Err(format!(
            "There is no preset \"{name}\". The presets are {}. Or give the path of a PNG this \
             tool drew.",
            preset_names().join(", ")
        ));
    }
    let bytes = read(name, ctx.workdir.as_deref())
        .await
        .map_err(|e| format!("Could not read {name}: {e}"))?;
    let drawn = drawn_of(&bytes).ok_or_else(|| {
        format!("{name} has no recipe in it: only a texture this tool drew does. Pass a recipe.")
    })?;
    Ok(Material {
        recipe: drawn.recipe,
        size: Some(drawn.size),
        seed: Some(drawn.seed),
        palette: drawn.palette,
        style: drawn.style,
        maps: drawn.maps,
        unseen: true,
    })
}

/// The material argument `key` gives: a recipe, or a name in its place. None
/// when it gives neither.
pub async fn material(
    args: &Value,
    key: &str,
    ctx: &ToolExecContext,
) -> Result<Option<Material>, String> {
    if let Some(recipe) = args.get(key).filter(|v| v.is_object()) {
        return Ok(Some(Material {
            recipe: recipe.clone(),
            ..Material::default()
        }));
    }
    match text(args, key) {
        Some(name) => named(&name, ctx).await.map(Some),
        None => Ok(None),
    }
}

/// The preset a new texture's file is named after ("textures/rusty_metal.png").
/// None when the call may mean the file that is there already.
fn path_preset(args: &Value) -> Option<String> {
    let changed = args.get("changes").is_some_and(|v| !v.is_null());
    let over = args.get("overwrite").and_then(Value::as_bool) == Some(true);
    if is_transition(args) || changed || over {
        return None;
    }
    let path = text(args, "path")?;
    let stem = path.rsplit(['/', '\\']).next()?.rsplit_once('.')?.0;
    preset(stem).map(|_| stem.to_string())
}

/// The call's first material: `recipe` or `from`, one of them. With neither,
/// the preset the file is named after.
pub async fn first(args: &Value, ctx: &ToolExecContext) -> Result<Material, String> {
    let recipe = material(args, "recipe", ctx).await?;
    let from = text(args, "from");
    let from = match recipe {
        None => from.or_else(|| path_preset(args)),
        Some(_) => from,
    };
    match (recipe, from) {
        (Some(_), Some(_)) => Err("Pass \"recipe\" or \"from\", not both.".into()),
        (Some(recipe), None) => Ok(recipe),
        (None, Some(name)) => named(&name, ctx).await,
        (None, None) => Err(format!(
            "Pass \"from\" (a preset, or a PNG this tool drew) or \"recipe\". The presets are {}. \
             Call with guide: true for a recipe's format.",
            preset_names().join(", ")
        )),
    }
}

/// `material` with the call's `changes` made to its recipe.
pub fn changed(mut material: Material, args: &Value) -> Result<Material, String> {
    if let Some(changes) = args.get("changes").filter(|c| !c.is_null()) {
        material.recipe = apply(material.recipe, changes)?;
        material.unseen = true;
    }
    Ok(material)
}
