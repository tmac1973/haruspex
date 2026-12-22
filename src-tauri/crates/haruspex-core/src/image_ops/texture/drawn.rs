//! What a code-drawn texture's PNG says about itself: the recipe it was drawn
//! from, its size, seed and colours, so `draw_texture` can start from the file.
//!
//! It holds nothing that varies between runs: the same draw gives the same
//! bytes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::image_ops::png::{text_chunk, with_text_chunk};

const KEYWORD: &str = "haruspex-texture";
const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Drawn {
    version: u32,
    /// As it was written, not as it was read: an edit's paths are the
    /// writer's.
    pub recipe: Value,
    pub size: u32,
    /// The texture's own seed, whichever variant the file is.
    pub seed: u32,
    pub variant: u32,
    /// The colours it was snapped to, packed `0xRRGGBBAA`; empty for none.
    #[serde(default)]
    pub palette: Vec<u32>,
}

/// `tiles`, a texture's variants in order, each with its [`Drawn`] in it.
pub fn stamp(
    tiles: Vec<Vec<u8>>,
    recipe: &Value,
    size: u32,
    seed: u32,
    palette: &[u32],
) -> Result<Vec<Vec<u8>>, String> {
    let mut drawn = Drawn {
        version: VERSION,
        recipe: recipe.clone(),
        size,
        seed,
        variant: 0,
        palette: palette.to_vec(),
    };
    let mut out = Vec::with_capacity(tiles.len());
    for (tile, variant) in tiles.into_iter().zip(0..) {
        drawn.variant = variant;
        let text = serde_json::to_string(&drawn).map_err(|e| e.to_string())?;
        out.push(with_text_chunk(tile, KEYWORD, &text)?);
    }
    Ok(out)
}

/// What the PNG says it was drawn from; None when it says nothing, or
/// something this version can't read.
pub fn drawn_of(png: &[u8]) -> Option<Drawn> {
    let drawn: Drawn = serde_json::from_str(&text_chunk(png, KEYWORD)?).ok()?;
    (drawn.version == VERSION).then_some(drawn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_ops::ops::texture_render;
    use crate::image_ops::png::decode_rgba;
    use serde_json::json;

    #[test]
    fn a_stamped_tile_says_what_drew_it_and_keeps_its_pixels() {
        let recipe = json!({ "base": { "ramp": ["#202020", "#808080"] }, "layers": [] });
        let draw = || {
            let r = serde_json::from_value(recipe.clone()).unwrap();
            texture_render(r, 16, 7, 2, vec![]).unwrap()
        };
        let plain = draw();
        assert_eq!(drawn_of(&plain[0]), None);
        assert_eq!(drawn_of(b"not a png"), None);

        let stamped = stamp(draw(), &recipe, 16, 7, &[0x202020ff]).unwrap();
        assert_eq!(
            stamped,
            stamp(draw(), &recipe, 16, 7, &[0x202020ff]).unwrap()
        );
        for (k, (with, without)) in stamped.iter().zip(&plain).enumerate() {
            assert_eq!(
                decode_rgba(with, "test").unwrap(),
                decode_rgba(without, "test").unwrap()
            );
            let drawn = drawn_of(with).unwrap();
            assert_eq!(drawn.recipe, recipe);
            assert_eq!((drawn.size, drawn.seed), (16, 7));
            assert_eq!(drawn.variant, k as u32);
            assert_eq!(drawn.palette, vec![0x202020ff]);
        }
    }
}
