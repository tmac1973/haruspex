//! The ground measured against the sprites that stand on it. Ports
//! `src/lib/agent/jobs/types/asset-generation/ground.ts`.
//!
//! The anchor's colours are the sprites'. Ground drawn in them is ground the
//! sprites vanish into: a dungeon run of near-black monsters got near-black
//! floors, at a lightness gap of 0.03. So the anchor's sprites are cut out once
//! and every code-drawn tile is measured against them (`image_ops::ground`),
//! then shown to the judge with three of them stood on it.

use crate::image_ops::ground::{GroundContrast, SpriteTone};
use crate::image_ops::ops::{image_split_sheet, texture_ground_contrast, texture_sprite_tone};
use crate::image_ops::profile::NormalizeProfile;

use super::prompts::hex_of;

/// Most sprites measured against each tile; the largest are kept.
const MEASURED: usize = 8;

/// A piece smaller than this share of the largest is a speck, not a sprite.
const SPECK: f64 = 0.05;

#[derive(Clone, Debug, PartialEq)]
pub struct Ground {
    /// The anchor's sprites as PNG bytes, largest first.
    pub sprites: Vec<Vec<u8>>,
    pub tone: SpriteTone,
}

/// The anchor's sprites and their tone. `None` when it has none to cut, such
/// as a set of textures alone, or when the cut fails. Without them the run
/// draws textures as before, unmeasured.
pub fn ground_of(anchor: &[u8], profile: &NormalizeProfile) -> Option<Ground> {
    match cut(anchor, profile) {
        Ok(ground) => ground,
        Err(e) => {
            log::warn!("Could not cut the anchor into sprites to measure the ground by: {e}");
            None
        }
    }
}

fn cut(anchor: &[u8], profile: &NormalizeProfile) -> Result<Option<Ground>, String> {
    let split = image_split_sheet(
        anchor.to_vec(),
        profile.alpha_threshold,
        Some(profile.background.clone()),
        None,
    )?;
    let largest = split.pieces.iter().map(|p| p.area).max().unwrap_or(0) as f64;
    let mut pieces: Vec<_> = split
        .pieces
        .into_iter()
        .filter(|p| p.area as f64 >= largest * SPECK)
        .collect();
    // Stable, as `Array.prototype.sort` is: equal areas keep reading order.
    pieces.sort_by_key(|p| std::cmp::Reverse(p.area));
    let sprites: Vec<Vec<u8>> = pieces.into_iter().take(MEASURED).map(|p| p.bytes).collect();
    if sprites.is_empty() {
        return Ok(None);
    }
    let tone = texture_sprite_tone(sprites.clone())?;
    Ok(tone.map(|tone| Ground { sprites, tone }))
}

/// JavaScript's `toFixed(2)`, as `prompts.rs` writes the lightness.
fn fixed_2(n: f32) -> String {
    format!("{:.2}", n as f64)
}

/// Why the sprites would be hard to see on a tile, for the recipe writer.
/// `None` when they show up.
pub fn blend_reason(c: &GroundContrast) -> Option<String> {
    if c.ok {
        return None;
    }
    let way = if c.tone.target > c.ground {
        "lighter"
    } else {
        "darker"
    };
    let theirs: Vec<String> = c.sprites.iter().map(|&l| fixed_2(l)).collect();
    Some(format!(
        "The set's sprites would be hard to see on this tile: its lightness is \
         {} (0 black, 1 white), and {} of {} \
         sprites are about as light (theirs: {}). \
         Make the base ramp clearly {way}, around {} in value, \
         keeping the material's own hue.",
        fixed_2(c.ground),
        c.blending,
        c.sprites.len(),
        theirs.join(", "),
        hex_of(c.tone.target_grey),
    ))
}

/// The measured check for one tile: `None` when the sprites show up on it.
pub fn check_ground(tile: &[u8], ground: &Ground) -> Result<Option<String>, String> {
    let c = texture_ground_contrast(tile.to_vec(), ground.sprites.clone())?;
    Ok(c.as_ref().and_then(blend_reason))
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::image_ops::png::{decode_rgba, encode_rgba};
    use crate::jobs::pipelines::asset_generation::spec::fixtures::profile;

    const TONE: SpriteTone = SpriteTone {
        lightness: 0.22,
        target: 0.47,
        target_grey: 0x5c5c5cff,
    };

    fn contrast(ground: f32, sprites: Vec<f32>, blends: Vec<bool>, ok: bool) -> GroundContrast {
        GroundContrast {
            ground,
            blending: blends.iter().filter(|b| **b).count() as u32,
            sprites,
            blends,
            ok,
            tone: TONE,
        }
    }

    #[test]
    fn blend_reason_is_none_when_the_sprites_show_up() {
        assert_eq!(
            blend_reason(&contrast(0.5, vec![0.2], vec![false], true)),
            None
        );
    }

    #[test]
    fn blend_reason_gives_the_recipe_writer_the_numbers_and_the_way_to_go() {
        let why = blend_reason(&contrast(
            0.19,
            vec![0.22, 0.25, 0.6],
            vec![true, true, false],
            false,
        ))
        .unwrap();
        assert_eq!(
            why,
            "The set's sprites would be hard to see on this tile: its lightness is 0.19 \
             (0 black, 1 white), and 2 of 3 sprites are about as light (theirs: 0.22, 0.25, \
             0.60). Make the base ramp clearly lighter, around #5c5c5c in value, keeping the \
             material's own hue."
        );
    }

    /// A transparent sheet with an opaque square of each edge, far apart.
    fn sheet(edges: &[u32]) -> Vec<u8> {
        let mut img = RgbaImage::from_pixel(256, 256, Rgba([0, 0, 0, 0]));
        let mut x0 = 4;
        for (i, &edge) in edges.iter().enumerate() {
            let shade = 40 + 40 * i as u8;
            for y in 4..4 + edge {
                for x in x0..x0 + edge {
                    img.put_pixel(x, y, Rgba([shade, shade, shade, 255]));
                }
            }
            x0 += edge + 20;
        }
        encode_rgba(&img, "sheet").unwrap()
    }

    #[test]
    fn ground_of_keeps_the_largest_sprites_and_drops_specks() {
        // 7² and 6² are pieces, not specks to the cutter, but under 5% of 32².
        let g = ground_of(&sheet(&[7, 32, 6, 16]), &profile()).unwrap();
        let edges: Vec<u32> = g
            .sprites
            .iter()
            .map(|s| decode_rgba(s, "sprite").unwrap().width())
            .collect();
        assert_eq!(edges, vec![32, 16]);
        assert_eq!(
            Some(g.tone),
            texture_sprite_tone(g.sprites.clone()).unwrap()
        );
    }

    #[test]
    fn ground_of_is_none_when_there_is_nothing_to_cut() {
        assert_eq!(ground_of(&sheet(&[]), &profile()), None);
        // Not an image: the cut fails, and the run goes on unmeasured.
        assert_eq!(ground_of(&[1, 2, 3], &profile()), None);
    }

    #[test]
    fn check_ground_measures_a_tile_against_the_sprites() {
        let g = ground_of(&sheet(&[32, 16]), &profile()).unwrap();
        // Ground the sprites' own grey: they blend in.
        let lightness = |shade: u8| {
            let tile = RgbaImage::from_pixel(8, 8, Rgba([shade, shade, shade, 255]));
            check_ground(&encode_rgba(&tile, "tile").unwrap(), &g).unwrap()
        };
        assert!(lightness(60).unwrap().contains("hard to see"));
        assert_eq!(lightness(255), None);
    }
}
