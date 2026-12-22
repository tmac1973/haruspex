//! Whether a tile has a spot that shows in every copy of it.
//!
//! A map lays one tile many times, and an eye finds the place that is lighter
//! or darker than the rest: it comes back every tile, and the map reads as a
//! grid. This measures that place. It is advice: a lone puddle in a tile may
//! be what someone asked for.

use image::RgbaImage;

use super::expr;
use super::noise::blur;
use super::recipe::{Layer, TextureRecipe};
use crate::image_ops::ground::lightness;

/// How far from the tile's mean OKLab lightness a place may be, averaged over
/// a quarter of the tile across, before it can show at all.
const FAINT: f32 = 0.045;

/// And as a share of the tile's fine contrast, which hides a spot. On the tiles
/// kept in `plan/archive/texture-followups/live/`: dirt, turf, grass and pond
/// water whose repeat is plain measure 1.0, soil and sand 0.9; grass whose
/// clumps line up faintly 0.55; cobbles that read as even 0.4. Lightness alone
/// doesn't part the last two (0.037 and 0.038), and a line between them flags
/// one in four of the "cobbles" preset's tiles.
const VISIBLE: f32 = 0.75;

/// Cracks with more of the tile left whole than this are a few loose bits.
const BROKEN_CRACKS: f32 = 0.2;

/// A place in a tile that its copies repeat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    /// How much lighter than the tile's mean it is; negative for darker.
    pub by: f32,
    /// The tile's contrast finer than a spot: the deviation from its blur.
    pub fine: f32,
    /// Its middle, 0 to 1 across and down the tile.
    pub x: f32,
    pub y: f32,
}

impl Spot {
    pub fn shows(&self) -> bool {
        self.by.abs() > FAINT && self.by.abs() > VISIBLE * self.fine
    }
}

/// The place furthest from the tile's mean lightness, however near it is.
pub fn repeat_spot(tile: &RgbaImage) -> Spot {
    let n = tile.width();
    let light: Vec<f32> = tile.pixels().map(|p| lightness(p.0)).collect();
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    let middle = mean(&light);
    let broad = blur(&light, n, n / 8);
    let fine: Vec<f32> = light
        .iter()
        .zip(&broad)
        .map(|(v, b)| (v - b).powi(2))
        .collect();
    let (mut most, mut at) = (0.0f32, 0);
    for (i, v) in (0u32..).zip(broad) {
        if (v - middle).abs() > most.abs() {
            (most, at) = (v - middle, i);
        }
    }
    let part = |p: u32| (p as f32 + 0.5) / n as f32;
    Spot {
        by: most,
        fine: mean(&fine).sqrt(),
        x: part(at % n),
        y: part(at / n),
    }
}

/// Whether a recipe's own pattern is meant to repeat, so a measure of what
/// does would say nothing.
fn patterned(r: &TextureRecipe) -> bool {
    r.wall_face.is_some()
        || r.layers.iter().any(|l| {
            matches!(
                l.layer,
                Layer::Bricks { .. }
                    | Layer::Planks { .. }
                    | Layer::Grid { .. }
                    | Layer::Bevel { .. }
                    | Layer::Hex { .. }
                    | Layer::Herringbone { .. }
                    | Layer::Stripes { .. }
            ) || matches!(&l.layer, Layer::Expr { value, cover, .. }
                if [Some(value), cover.as_ref()].into_iter().flatten()
                    .any(|f| expr::parse(f).is_ok_and(|e| e.regular())))
        })
}

/// What to say of a tile with a spot that shows; None when it has none.
pub fn repeat_note(r: &TextureRecipe, tile: &RgbaImage) -> Option<String> {
    if patterned(r) {
        return None;
    }
    let spot = repeat_spot(tile);
    if !spot.shows() {
        return None;
    }
    let shade = if spot.by > 0.0 { "lighter" } else { "darker" };
    let third = |v: f32, names: [&'static str; 3]| names[((v * 3.0) as usize).min(2)];
    let place = match (
        third(spot.y, ["top", "", "bottom"]),
        third(spot.x, ["left", "", "right"]),
    ) {
        ("", "") => "the middle".to_string(),
        (a, b) => format!("the {}", format!("{a} {b}").trim()),
    };
    // Cracks kept to a few places are their own spot, and evening the base
    // wouldn't move them.
    let broken = r.layers.iter().position(
        |l| matches!(l.layer, Layer::Cracks { coverage, .. } if coverage > BROKEN_CRACKS),
    );
    let cure = match broken {
        Some(i) => format!("Set layers.{i}.coverage to 0, so its cracks run all over"),
        None => "Raise base.even, or give the layer that makes it more cells, or a smaller share \
                 of the tile"
            .to_string(),
    };
    Some(format!(
        "A {shade} spot near {place} repeats in every copy. {cure}."
    ))
}

#[cfg(test)]
mod tests {
    use super::super::{presets, render};
    use super::*;
    use image::Rgba;
    use serde_json::json;

    fn grey(n: u32, v: impl Fn(u32, u32) -> u8) -> RgbaImage {
        RgbaImage::from_fn(n, n, |x, y| {
            let v = v(x, y);
            Rgba([v, v, v, 255])
        })
    }

    fn recipe(layers: serde_json::Value) -> TextureRecipe {
        serde_json::from_value(json!({
            "base": { "ramp": ["#808080", "#808080"] }, "layers": layers
        }))
        .unwrap()
    }

    #[test]
    fn an_even_tile_has_no_spot_and_a_blob_is_found_where_it_is() {
        let plain = recipe(json!([]));
        assert_eq!(repeat_note(&plain, &grey(32, |_, _| 128)), None);
        let checks = grey(32, |x, y| if (x + y) % 2 == 0 { 90 } else { 160 });
        assert_eq!(repeat_note(&plain, &checks), None);
        for n in [16, 32, 64] {
            let blob = grey(n, |x, y| {
                let near = |a: u32, at: u32| a.abs_diff(at * n / 32) <= n / 8;
                if near(x, 27) && near(y, 5) {
                    60
                } else {
                    128
                }
            });
            let note = repeat_note(&plain, &blob).unwrap();
            assert!(
                note.starts_with("A darker spot near the top right"),
                "{note}"
            );
        }
        // Across the seam it is still one spot.
        let split = grey(32, |x, y| {
            if !(4..28).contains(&x) && y < 8 {
                230
            } else {
                128
            }
        });
        assert!(repeat_note(&plain, &split).unwrap().contains("lighter"));
    }

    #[test]
    fn loose_bits_of_crack_are_told_how_to_join_up() {
        let blob = grey(32, |x, y| if x < 12 && y < 12 { 40 } else { 160 });
        let cured = |coverage: f32| {
            let layer = json!([{ "type": "cracks", "color": "#ff4400", "cells": 4,
                "coverage": coverage }]);
            repeat_note(&recipe(layer), &blob).unwrap()
        };
        assert!(cured(0.5).contains("layers.0.coverage to 0"));
        assert!(cured(0.0).contains("base.even"));
    }

    #[test]
    fn a_pattern_that_is_meant_to_repeat_is_left_alone() {
        let blob = grey(32, |x, y| if x < 12 && y < 12 { 40 } else { 160 });
        let grid = json!([{ "type": "grid", "step": 16, "color": "#000000" }]);
        assert_eq!(repeat_note(&recipe(grid), &blob), None);
    }

    /// A model's dirt path: one wave across is one dark patch in every copy.
    #[test]
    fn a_formula_with_one_spot_to_a_tile_is_no_pattern() {
        let r = |cover: &str| -> TextureRecipe {
            serde_json::from_value(json!({
                "base": { "cells": 8, "even": 0.8, "ramp": ["#8a7452", "#97815d", "#a48e68"] },
                "layers": [{ "type": "expr", "value": "noise(6)", "cover": cover,
                    "ramp": ["#7a6547", "#84704f"], "blend": "multiply", "opacity": 0.4 }]
            }))
            .unwrap()
        };
        let note = |r: &TextureRecipe| repeat_note(r, &render(r, 64, 7, 1, &[]).unwrap()[0]);
        let one = r("step(0.45, tri_x(1)*tri_y(1) + 0.4*noise(8) - 0.2)");
        assert!(note(&one).unwrap().contains("darker"));
        let many = r("step(0.45, tri_x(4)*tri_y(4) + 0.4*noise(8) - 0.2)");
        assert_eq!(note(&many), None);
    }

    /// Tiles a model drew, kept as they were judged by eye.
    #[test]
    fn finds_the_repeat_in_tiles_a_person_saw_it_in() {
        let shows = |png: &[u8]| {
            let tile = image::load_from_memory(png).unwrap().to_rgba8();
            repeat_spot(&tile).shows()
        };
        assert!(shows(include_bytes!("fixtures/repeat-dirt.png")));
        assert!(shows(include_bytes!("fixtures/repeat-turf.png")));
        assert!(!shows(include_bytes!("fixtures/repeat-cobbles.png")));
    }

    /// A rare seed puts the light stones together, so one tile in twenty may.
    #[test]
    fn a_preset_seldom_has_a_spot() {
        for name in presets::preset_names() {
            let r: TextureRecipe = serde_json::from_value(presets::preset(name).unwrap()).unwrap();
            let show = (1..=20)
                .filter(|seed| {
                    let tile = &render(&r, 32, *seed, 1, &[]).unwrap()[0];
                    repeat_note(&r, tile).is_some()
                })
                .count();
            assert!(show <= 1, "{name}: {show} of 20");
        }
    }

    /// Not a check: prints the measure of each preset, and of the tiles named
    /// in `REPEAT_TILES`, for setting [`VISIBLE`].
    #[test]
    #[ignore = "prints numbers for a person"]
    fn print_measures() {
        for name in presets::preset_names() {
            let r: TextureRecipe = serde_json::from_value(presets::preset(name).unwrap()).unwrap();
            let tiles: Vec<RgbaImage> = (1..=20)
                .map(|seed| render(&r, 32, seed, 1, &[]).unwrap().remove(0))
                .collect();
            let spots: Vec<Spot> = tiles.iter().map(repeat_spot).collect();
            let mut by: Vec<f32> = spots.iter().map(|s| s.by.abs() / s.fine).collect();
            by.sort_by(f32::total_cmp);
            let show = tiles.iter().filter(|t| repeat_note(&r, t).is_some());
            println!(
                "{name}: median {:.2}, most {:.2}, {} of 20 show",
                by[10],
                by[19],
                show.count()
            );
        }
        for path in std::env::var("REPEAT_TILES")
            .unwrap_or_default()
            .split_whitespace()
        {
            println!(
                "{path}: {:?}",
                repeat_spot(&image::open(path).unwrap().to_rgba8())
            );
        }
    }
}
