//! How the run draws, shows and revises a code-drawn texture: the real
//! [`CodeTextureDraw`], and the tiled preview.
//!
//! Every tile in a run is drawn at one size, in the recipe's own colours: the
//! palette comes from a sheet of sprites and can lack water blue or grass
//! green. When the anchor had sprites to cut (`ground::ground_of`), each tile
//! is measured against them and shown with three of them stood on it;
//! otherwise it is shown laid 3×3 alone. The image work runs off the async
//! threads.

use async_trait::async_trait;
use serde_json::Value;

use crate::image_ops::ops::{
    image_contact_sheet, texture_ground_preview, texture_render, texture_repeat_note,
};
use crate::image_ops::texture::drawn::{stamp, Drawn};
use crate::image_ops::texture::TextureRecipe;
use crate::rpc_args::blocking;

use super::code_texture::CodeTextureDraw;
use super::config::DEFAULT_TARGET_SIZE;
use super::deps::TurnError;
use super::ground::{check_ground, Ground};
use super::recipes::{revise_recipe, DrawnRecipe, RecipeDeps};
use super::spec::{AssetEntry, AssetSpec};

/// How wide a tiled preview aims to be, in pixels.
pub const PREVIEW_EDGE: u32 = 480;

/// The largest tile the renderer draws.
const MAX_TILE: u32 = 256;

/// The edge every code-drawn tile and transition set in a run is drawn at:
/// the spec's target size, at most 256 px.
pub fn tile_size(spec: &AssetSpec) -> u32 {
    let target = match spec.normalize.target_size {
        0 => DEFAULT_TARGET_SIZE,
        n => n,
    };
    target.min(MAX_TILE)
}

/// The whole-number scale that brings three tiles near `PREVIEW_EDGE`.
pub fn preview_scale(size: u32) -> u32 {
    (PREVIEW_EDGE / 3 / size.max(1)).max(1)
}

/// One tile laid 3×3, the way a map lays it, scaled up by a whole number so
/// the pixels stay sharp (`tiledPreview`). One tile alone cannot show what
/// repeats: a lane line in every copy, or a stain at the same spot in each.
pub fn tiled_preview(tile: &[u8], size: u32) -> Result<Vec<u8>, String> {
    image_contact_sheet(vec![tile.to_vec(); 9], size * preview_scale(size))
}

/// [`CodeTextureDraw`] on `image_ops` and the recipe turn.
pub struct OpsCodeTextureDraw<'a> {
    /// The spec as the recipe stage left it; a revision reads the set's
    /// other textures from it.
    spec: &'a AssetSpec,
    tile_size: u32,
    /// The anchor's sprites, when it had any to cut.
    ground: Option<&'a Ground>,
    /// The revision turn. Its `tone` should be the ground's, as the recipe
    /// stage's was.
    recipes: &'a RecipeDeps<'a>,
}

impl<'a> OpsCodeTextureDraw<'a> {
    pub fn new(
        spec: &'a AssetSpec,
        tile_size: u32,
        ground: Option<&'a Ground>,
        recipes: &'a RecipeDeps<'a>,
    ) -> Self {
        Self {
            spec,
            tile_size,
            ground,
            recipes,
        }
    }

    /// Whether `preview` stands sprites on the tile
    /// (`CodeTextureDeps::with_sprites`).
    pub fn with_sprites(&self) -> bool {
        self.ground.is_some()
    }
}

#[async_trait]
impl CodeTextureDraw for OpsCodeTextureDraw<'_> {
    async fn render(
        &self,
        recipe: &Value,
        seed: u32,
        variants: u32,
    ) -> Result<Vec<Vec<u8>>, String> {
        let written = recipe.clone();
        let recipe: TextureRecipe = serde_json::from_value(recipe.clone())
            .map_err(|e| format!("Not a texture recipe: {e}"))?;
        let size = self.tile_size;
        blocking(move || {
            let tiles = texture_render(recipe, size, seed, variants, Vec::new())?;
            stamp(tiles, Drawn::pixel(written, size, seed, Vec::new()))
        })
        .await
    }

    async fn preview(&self, tile: &[u8]) -> Result<Vec<u8>, String> {
        let tile = tile.to_vec();
        let size = self.tile_size;
        match self.ground {
            Some(ground) => {
                let sprites = ground.sprites.clone();
                blocking(move || texture_ground_preview(tile, preview_scale(size), sprites)).await
            }
            None => blocking(move || tiled_preview(&tile, size)).await,
        }
    }

    async fn contrast(&self, tile: &[u8]) -> Result<Option<String>, String> {
        let Some(ground) = self.ground else {
            return Ok(None);
        };
        let tile = tile.to_vec();
        let ground = ground.clone();
        blocking(move || check_ground(&tile, &ground)).await
    }

    async fn repeats(&self, recipe: &Value, tile: &[u8]) -> Result<Option<String>, String> {
        let (recipe, tile) = (recipe.clone(), tile.to_vec());
        blocking(move || texture_repeat_note(recipe, &tile)).await
    }

    async fn revise(
        &self,
        entry: &AssetEntry,
        reason: &str,
        preview: &[u8],
    ) -> Result<Option<DrawnRecipe>, TurnError> {
        revise_recipe(self.spec, entry, reason, self.recipes, Some(preview)).await
    }
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};
    use serde_json::json;

    use super::super::deps::fake::FakeTurns;
    use super::super::spec::fixtures::{entry, spec};
    use super::*;
    use crate::image_ops::ground::SpriteTone;
    use crate::image_ops::png::{decode_rgba, encode_rgba};
    use crate::image_ops::profile::AssetKind;

    fn recipe() -> Value {
        json!({ "base": { "ramp": ["#203020", "#40a040"] }, "layers": [] })
    }

    fn png(img: &RgbaImage) -> Vec<u8> {
        encode_rgba(img, "test").unwrap()
    }

    fn tile(edge: u32, px: [u8; 4]) -> Vec<u8> {
        png(&RgbaImage::from_pixel(edge, edge, Rgba(px)))
    }

    /// A dark square sprite on a clear 12 px canvas.
    fn sprite() -> Vec<u8> {
        let mut img = RgbaImage::new(12, 12);
        for y in 2..10 {
            for x in 2..10 {
                img.put_pixel(x, y, Rgba([20, 20, 20, 255]));
            }
        }
        png(&img)
    }

    fn ground() -> Ground {
        Ground {
            sprites: vec![sprite()],
            tone: SpriteTone {
                lightness: 0.2,
                target: 0.6,
                target_grey: 0x8a8a8aff,
            },
        }
    }

    fn recipes(turns: &FakeTurns) -> RecipeDeps<'_> {
        RecipeDeps { turns, tone: None }
    }

    #[test]
    fn tiles_are_drawn_at_the_target_size_up_to_256() {
        let mut s = spec();
        s.normalize.target_size = 32;
        assert_eq!(tile_size(&s), 32);
        s.normalize.target_size = 512;
        assert_eq!(tile_size(&s), 256);
        s.normalize.target_size = 0;
        assert_eq!(tile_size(&s), DEFAULT_TARGET_SIZE);
    }

    #[test]
    fn a_tiled_preview_is_nine_tiles_scaled_to_about_480() {
        assert_eq!(preview_scale(32), 5);
        assert_eq!(preview_scale(256), 1);
        let preview = tiled_preview(&tile(32, [10, 200, 30, 255]), 32).unwrap();
        let img = decode_rgba(&preview, "test").unwrap();
        assert_eq!((img.width(), img.height()), (480, 480));
        assert_eq!(img.get_pixel(479, 479).0, [10, 200, 30, 255]);
    }

    #[tokio::test]
    async fn draws_each_variant_at_the_tile_size() {
        let turns = FakeTurns::new(false);
        let rd = recipes(&turns);
        let s = spec();
        let draw = OpsCodeTextureDraw::new(&s, 16, None, &rd);
        assert!(!draw.with_sprites());
        let tiles = draw.render(&recipe(), 7, 3).await.unwrap();
        assert_eq!(tiles.len(), 3);
        let img = decode_rgba(&tiles[0], "test").unwrap();
        assert_eq!((img.width(), img.height()), (16, 16));
        let drawn = crate::image_ops::texture::drawn::drawn_of(&tiles[2]).unwrap();
        assert_eq!((drawn.recipe, drawn.seed, drawn.variant), (recipe(), 7, 2));
        let err = draw.render(&json!({ "nope": 1 }), 7, 1).await.unwrap_err();
        assert!(err.starts_with("Not a texture recipe"), "{err}");
    }

    #[tokio::test]
    async fn without_sprites_it_shows_the_tile_alone_and_measures_nothing() {
        let turns = FakeTurns::new(false);
        let rd = recipes(&turns);
        let s = spec();
        let draw = OpsCodeTextureDraw::new(&s, 32, None, &rd);
        let t = tile(32, [10, 10, 10, 255]);
        assert_eq!(draw.contrast(&t).await.unwrap(), None);
        assert_eq!(
            draw.preview(&t).await.unwrap(),
            tiled_preview(&t, 32).unwrap()
        );
    }

    #[tokio::test]
    async fn with_sprites_it_stands_them_on_the_tile_and_measures_them() {
        let turns = FakeTurns::new(false);
        let rd = recipes(&turns);
        let s = spec();
        let g = ground();
        let draw = OpsCodeTextureDraw::new(&s, 32, Some(&g), &rd);
        assert!(draw.with_sprites());
        let dark = tile(32, [22, 22, 22, 255]);
        let light = tile(32, [230, 230, 230, 255]);
        let blends = draw.contrast(&dark).await.unwrap();
        assert!(blends.is_some_and(|r| r.contains("lighter")));
        assert_eq!(draw.contrast(&light).await.unwrap(), None);
        let shown = draw.preview(&light).await.unwrap();
        assert_ne!(shown, tiled_preview(&light, 32).unwrap());
        assert_eq!(
            shown,
            texture_ground_preview(light.clone(), preview_scale(32), g.sprites.clone()).unwrap()
        );
    }

    #[tokio::test]
    async fn a_revision_asks_the_recipe_turn_with_what_the_judge_saw() {
        let turns = FakeTurns::new(true).call(json!({
            "recipes": [{ "id": "grass", "drawn": "short grass", "recipe": recipe() }]
        }));
        let rd = recipes(&turns);
        let mut s = spec();
        let mut grass = entry("grass");
        grass.kind = AssetKind::Texture;
        grass.recipe = Some(recipe());
        s.entries = vec![grass.clone()];
        let draw = OpsCodeTextureDraw::new(&s, 32, None, &rd);
        let got = draw.revise(&grass, "too dark", &[1, 2, 3]).await.unwrap();
        assert_eq!(got.map(|r| r.drawn), Some("short grass".to_string()));
        let seen = &turns.seen()[0];
        assert_eq!(seen.images, vec![vec![1, 2, 3]]);
        assert!(seen.prompt.contains("too dark"));
    }
}
