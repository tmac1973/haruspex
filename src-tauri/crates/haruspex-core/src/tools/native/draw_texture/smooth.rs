//! `draw_texture` in the smooth style: a texture up to 1024 px for a 3D
//! material, with the maps that go beside its colour.

use serde_json::Value;

use super::io::{named_path, write};
use super::material::Material;
use super::{png_data_url, refuse, Call};
use crate::image_ops::png::encode_rgb;
use crate::image_ops::texture::drawn::{stamp, Drawn};
use crate::image_ops::texture::lit_preview::{lit_preview, tiled_preview};
use crate::image_ops::texture::maps::{
    glows, map_path, render_smooth, Map, MAX_MAP_VARIANTS, SMOOTH_SIZES,
};
use crate::image_ops::texture::{seed_of, variant_paths, TextureRecipe};
use crate::tools::delegates::{ToolOutput, IMAGE_ATTACHED_NOTE};
use crate::tools::registry::ToolExecContext;

/// A smooth texture's edge when none is asked for.
const SIZE: u32 = 512;

/// More files than this in a set, and `check_3d`'s limit of 16 is near.
const MANY_FILES: usize = 5;

/// The `maps` argument: the maps it names, in the order the files are written.
pub fn maps_arg(value: Option<&Value>) -> Result<Vec<Map>, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let known = || Map::ALL.map(Map::name).join(", ");
    let named = value
        .as_array()
        .ok_or_else(|| format!("maps is a list, of {}.", known()))?;
    let mut asked = Vec::with_capacity(named.len());
    for name in named {
        let map = name.as_str().and_then(Map::named);
        asked.push(map.ok_or_else(|| format!("There is no map {name}. They are {}.", known()))?);
    }
    Ok(Map::ALL.into_iter().filter(|m| asked.contains(m)).collect())
}

/// Every file of a texture with `maps`: each variant's colour, then its maps.
pub fn files(path: &str, variants: u32, maps: &[Map]) -> Vec<String> {
    variant_paths(path, variants)
        .into_iter()
        .flat_map(|colour| {
            let maps: Vec<String> = maps.iter().map(|m| map_path(&colour, *m)).collect();
            std::iter::once(colour).chain(maps)
        })
        .collect()
}

/// What in the call the smooth style can't do.
pub fn check(call: &Call, args: &Value, material: &Material, variants: u32) -> Result<(), String> {
    if args.get("sprites").is_some_and(|s| !s.is_null()) {
        return Err("sprites are for the pixel style: leave them out.".into());
    }
    if !call.palette.is_empty() {
        return Err(
            "palette_from is for the pixel style. Set the colours in the recipe, or with changes."
                .into(),
        );
    }
    if !call.maps.is_empty() && variants > MAX_MAP_VARIANTS {
        return Err(format!(
            "A texture with maps has at most {MAX_MAP_VARIANTS} variants."
        ));
    }
    // Drawn over without them, its old maps would no longer fit its colour.
    if call.overwrite && call.maps.is_empty() && !material.maps.is_empty() {
        let maps = material.maps.iter().map(|m| format!("\"{}\"", m.name()));
        return Err(format!(
            "It was drawn with maps, which have to change with it: pass maps: [{}] too.",
            maps.collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(())
}

fn size(call: &Call, material: &Material) -> u32 {
    // A pixel texture's own size is far too small for this style.
    let own = material.size.filter(|s| SMOOTH_SIZES.contains(s));
    call.size.or(own).unwrap_or(SIZE)
}

struct Set {
    files: Vec<Vec<u8>>,
    shown: Vec<u8>,
}

fn render(recipe: &Value, drawn: Drawn, variants: u32) -> Result<Set, String> {
    let r: TextureRecipe = serde_json::from_value(recipe.clone()).map_err(|e| e.to_string())?;
    let maps = drawn.maps.clone();
    if maps.contains(&Map::Emissive) && !glows(&r) {
        return Err(
            "an emissive map needs light in the recipe. Set glow, 0 to 1, on the layer that shines \
             (or in its gap_material), or leave the map out."
                .into(),
        );
    }
    let lit = !maps.contains(&Map::Normal);
    let tiles = render_smooth(&r, drawn.size, drawn.seed.into(), variants, lit)?;
    let colours = tiles.iter().map(|t| t.colour_png());
    let colours = stamp(colours.collect::<Result<_, _>>()?, drawn)?;
    let mut files = Vec::with_capacity(tiles.len() * (maps.len() + 1));
    for (tile, colour) in tiles.iter().zip(colours) {
        files.push(colour);
        for map in &maps {
            files.push(tile.map_png(*map)?);
        }
    }
    let shown = match maps.is_empty() {
        true => tiled_preview(&tiles[0]),
        false => lit_preview(&tiles[0], &maps),
    };
    Ok(Set {
        files,
        shown: encode_rgb(&shown, "preview")?,
    })
}

/// How a build module puts the set on a material. Each path is written out:
/// the kit finds them by reading the module.
fn loading(path: &str, maps: &[Map]) -> String {
    let name = |path: &str| path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
    let mut lines = vec![format!(
        "const map = kit.texture('textures/{}');",
        name(path)
    )];
    let mut keys = vec!["map".to_string()];
    let mut set = vec![];
    for map in maps {
        let key = match map {
            Map::Normal => "normalMap",
            Map::Roughness => "roughnessMap",
            Map::Metalness => "metalnessMap",
            Map::Ao => "aoMap",
            Map::Emissive => "emissiveMap",
            // A `.glb` has no place for one.
            Map::Height => continue,
        };
        let data = match map {
            Map::Emissive => String::new(),
            _ => format!(" {key}.colorSpace = THREE.NoColorSpace;"),
        };
        lines.push(format!(
            "const {key} = kit.texture('textures/{}');{data}",
            name(&map_path(path, *map))
        ));
        keys.push(key.into());
        // The maps multiply these, and two of them start at 0.
        match map {
            Map::Roughness => set.push("roughness: 1"),
            Map::Metalness => set.push("metalness: 1"),
            Map::Emissive => set.push("emissive: 0xffffff"),
            _ => {}
        }
    }
    let list = keys.join(", ");
    lines.push(format!(
        "for (const t of [{list}]) {{ t.wrapS = t.wrapT = THREE.RepeatWrapping; t.repeat.set(2, 2); }}"
    ));
    keys.extend(set.into_iter().map(String::from));
    lines.push(format!(
        "new THREE.MeshStandardMaterial({{ {} }})",
        keys.join(", ")
    ));
    let height = match maps.contains(&Map::Height) {
        true => " The height map is for a game engine: a .glb can't hold it.",
        false => "",
    };
    format!(
        " In a 3D build module, with each path written out as the module sees it: {}{height}",
        lines.join(" ")
    )
}

pub async fn draw(
    call: &Call,
    material: &Material,
    variants: u32,
    files: &[std::path::PathBuf],
    paths: &[String],
    ctx: &ToolExecContext,
) -> ToolOutput {
    let workdir = ctx.workdir.as_deref();
    let target = named_path(&call.path, workdir);
    let size = size(call, material);
    let seed = material.seed.unwrap_or_else(|| seed_of(&target));
    let drawn = Drawn::smooth(material.recipe.clone(), size, seed, call.maps.clone());
    let recipe = material.recipe.clone();
    let set = tokio::task::spawn_blocking(move || render(&recipe, drawn, variants)).await;
    let set = match set.map_err(|e| e.to_string()).and_then(|set| set) {
        Ok(set) => set,
        Err(e) => return refuse(format!("Could not draw it: {e}")),
    };
    for (file, bytes) in files.iter().zip(&set.files) {
        if let Err(e) = write(ctx, file, bytes).await {
            return refuse(e);
        }
    }
    let wrote: Vec<String> = paths.iter().map(|p| named_path(p, workdir)).collect();
    let shows = match call.maps.is_empty() {
        true => "The image shows it laid 3×3, with the light drawn into it.".to_string(),
        false => {
            let names: Vec<&str> = call.maps.iter().map(|m| m.name()).collect();
            format!(
                "The image shows the material laid 3×3 under a lamp at the top left, and below it \
                 its colour, {}.",
                names.join(", ")
            )
        }
    };
    let keep = match call.maps.is_empty() {
        true => "",
        false => ", the same maps",
    };
    let mut note = format!(
        "Wrote {} ({size}×{size}, smooth). {IMAGE_ATTACHED_NOTE} {shows} It is done once it reads \
         as the material. To change part of it, pass from: \"{}\", changes{keep} and overwrite: \
         true.",
        wrote.join(", "),
        call.path
    );
    if !call.maps.is_empty() {
        note.push_str(&loading(&call.path, &call.maps));
    }
    if paths.len() > MANY_FILES {
        note.push_str(&format!(
            " check_3d takes at most 16 textures of 4 MB in one model, and this set is {}: load \
             only those the model needs.",
            paths.len()
        ));
    }
    if material.unseen {
        note.push_str(&format!(" Its recipe: {}", material.recipe));
    }
    ToolOutput::with_picture(note, target, png_data_url(&set.shown))
}

#[cfg(test)]
mod tests {
    use super::super::tests::ctx_for;
    use super::super::{files_of, DrawTextureTool};
    use super::*;
    use crate::image_ops::png::decode;
    use crate::image_ops::texture::drawn::{drawn_of, Style};
    use crate::tools::registry::NativeTool;
    use serde_json::json;
    use std::path::Path;

    async fn call(args: Value, dir: &Path) -> ToolOutput {
        DrawTextureTool.execute(args, &ctx_for(dir)).await
    }

    async fn refused(args: Value, dir: &Path) -> String {
        let out = call(args, dir).await;
        assert!(out.content.starts_with("Error: "), "{}", out.content);
        out.content
    }

    #[tokio::test]
    async fn a_set_is_every_file_it_says_and_they_are_the_size_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let args = json!({
            "path": "t/rust.png", "from": "rusty metal", "size": 128, "variants": 2,
            "maps": ["metalness", "normal", "roughness", "ao", "height"]
        });
        let files = files_of(&args);
        assert_eq!(files.len(), 12);
        assert_eq!(
            files[..3],
            ["t/rust.png", "t/rust_normal.png", "t/rust_roughness.png"]
        );
        assert!(files.contains(&"t/rust_1_normal.png".to_string()));
        let out = call(args, dir.path()).await;
        assert!(!out.content.starts_with("Error"), "{}", out.content);
        for file in &files {
            let bytes = std::fs::read(dir.path().join(file)).expect(file);
            assert_eq!(decode(&bytes, "file").unwrap().width(), 128, "{file}");
        }
        assert_eq!(
            std::fs::read_dir(dir.path().join("t")).unwrap().count(),
            files.len()
        );
        for says in [
            "const normalMap = kit.texture('textures/rust_normal.png'); \
             normalMap.colorSpace = THREE.NoColorSpace;",
            "metalness: 1",
            "RepeatWrapping",
            "a .glb can't hold it",
            "at most 16 textures",
        ] {
            assert!(out.content.contains(says), "{says}: {}", out.content);
        }
        assert!(!out.content.contains("heightMap"), "{}", out.content);
    }

    #[tokio::test]
    async fn from_a_smooth_file_keeps_its_style_and_size_and_wants_its_maps_again() {
        let dir = tempfile::tempdir().unwrap();
        let first = json!({ "path": "a.png", "from": "sand", "size": 128, "maps": ["normal"] });
        call(first, dir.path()).await;
        let drawn = |name: &str| drawn_of(&std::fs::read(dir.path().join(name)).unwrap()).unwrap();
        let a = drawn("a.png");
        assert_eq!((a.style, a.size), (Style::Smooth, 128));
        assert_eq!(a.maps, vec![Map::Normal]);

        let again = json!({ "path": "a.png", "from": "a.png", "overwrite": true });
        let e = refused(again, dir.path()).await;
        assert!(e.contains("pass maps: [\"normal\"] too"), "{e}");
        // Elsewhere, nothing would be left behind.
        call(json!({ "path": "b.png", "from": "a.png" }), dir.path()).await;
        let b = drawn("b.png");
        assert_eq!((b.style, b.size, b.seed), (Style::Smooth, 128, a.seed));
        // Back to pixels, at a size of theirs.
        let pixel = json!({ "path": "c.png", "from": "a.png", "style": "pixel" });
        call(pixel, dir.path()).await;
        let c = drawn("c.png");
        assert_eq!((c.style, c.size, c.seed), (Style::Pixel, 32, a.seed));
    }

    #[tokio::test]
    async fn the_colour_is_the_same_whichever_maps_go_with_its_normal() {
        let dir = tempfile::tempdir().unwrap();
        let colour = |name: &'static str, maps: Value| {
            let dir = dir.path().to_path_buf();
            async move {
                let args = json!({ "path": name, "from": "cobbles", "size": 128, "maps": maps });
                // The same seed, though the path isn't.
                let args = match name {
                    "a.png" => args,
                    _ => json!({ "path": name, "from": "a.png", "maps": args["maps"] }),
                };
                call(args, &dir).await;
                let bytes = std::fs::read(dir.join(name)).unwrap();
                decode(&bytes, "colour").unwrap().into_rgb8()
            }
        };
        let a = colour("a.png", json!(["normal"])).await;
        let b = colour("b.png", json!(["normal", "roughness", "ao", "height"])).await;
        assert_eq!(a, b);
        // With no normal map the light has to be in the colour.
        assert_ne!(a, colour("c.png", json!(["roughness"])).await);
    }

    #[tokio::test]
    async fn what_it_cannot_draw_it_says_before_it_writes_anything() {
        let dir = tempfile::tempdir().unwrap();
        let with = |extra: Value| {
            let mut args = json!({ "path": "a.png", "from": "sand", "size": 128 });
            let args_map = args.as_object_mut().unwrap();
            args_map.extend(extra.as_object().unwrap().clone());
            args
        };
        for (extra, says) in [
            (json!({ "style": "soft" }), "pixel or smooth"),
            (
                json!({ "style": "pixel", "maps": ["normal"] }),
                "style: \"smooth\"",
            ),
            (json!({ "maps": ["bump"] }), "no map \"bump\""),
            (json!({ "maps": "normal" }), "maps is a list"),
            (json!({ "maps": ["normal"], "variants": 3 }), "at most 2"),
            (json!({ "maps": ["emissive"] }), "Set glow"),
            (
                json!({ "style": "smooth", "size": 100 }),
                "128, 256, 512 or 1024",
            ),
            (
                json!({ "style": "smooth", "sprites": ["b.png"] }),
                "pixel style",
            ),
        ] {
            let e = refused(with(extra), dir.path()).await;
            assert!(e.contains(says), "{says}: {e}");
        }
        // One map in the way stops the whole set.
        std::fs::write(dir.path().join("a_normal.png"), "mine").unwrap();
        let e = refused(with(json!({ "maps": ["normal"] })), dir.path()).await;
        assert!(e.contains("a_normal.png already exists"), "{e}");
        assert!(!dir.path().join("a.png").exists());

        let set = json!({ "path": "e.png", "kind": "transition", "view": "top", "from": "sand",
            "recipe_b": "grass", "style": "smooth" });
        assert!(refused(set, dir.path()).await.contains("no smooth style"));
    }
}
