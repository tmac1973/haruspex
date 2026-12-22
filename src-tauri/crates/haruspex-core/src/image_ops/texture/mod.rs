//! Textures drawn by code from a recipe, instead of by the image model.
//!
//! The image model draws pictures — a road scene, tents round a fire — where a
//! tilemap needs a surface, and its viewpoint drifts. A recipe is a base
//! material and layers from a fixed set (`recipe.rs`), each periodic over the
//! tile (`noise.rs`, `layers.rs`), so the result is flat, top-down, and tiles
//! by construction. Variants are the same recipe at other seeds: the details
//! move and the material does not. What crosses an edge is the same in all of
//! them (`join.rs`), so any two can sit side by side.
//!
//! Prototyped in `plan/misc_futures/phase-17-prototype/`.

mod cells;
pub mod drawn;
pub mod edit;
pub mod expr;
pub mod guide;
pub mod join;
pub mod layers;
pub mod lit_preview;
pub mod maps;
pub mod mix;
pub mod natural;
pub mod noise;
pub mod presets;
pub mod recipe;
pub mod repeat;
pub mod shade;
mod smooth;
pub mod transition;
pub mod transition_map;

use image::RgbaImage;

use super::palette::quantize_to;
pub use recipe::{validate, TextureRecipe};

/// Most variants one call may ask for.
pub const MAX_VARIANTS: u32 = 8;

/// A 32-bit seed from text (FNV-1a over UTF-16 code units, as `seedOf`
/// reads them), so the same name draws the same tiles.
pub fn seed_of(text: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for ch in text.chars() {
        // `charCodeAt(0)` of each code point: the high surrogate for one
        // outside the Basic Multilingual Plane.
        let mut buf = [0u16; 2];
        h ^= ch.encode_utf16(&mut buf)[0] as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Every tile file of a texture with `n` variants: `out` first, then
/// `<stem>_k`.
pub fn variant_paths(out: &str, n: u32) -> Vec<String> {
    let slash = out.rfind('/');
    let dot = out.rfind('.');
    let (stem, ext) = match dot {
        Some(d) if slash.is_none_or(|s| d > s) => (&out[..d], &out[d..]),
        _ => (out, ""),
    };
    std::iter::once(out.to_string())
        .chain((1..n).map(|k| format!("{stem}_{k}{ext}")))
        .collect()
}

/// Draw `variants` tiles of `size` pixels from one recipe. Variant 0 is the
/// base; each is snapped to `palette` (packed `0xRRGGBBAA`) when one is given,
/// so the textures share the sprites' colours.
pub fn render(
    r: &TextureRecipe,
    size: u32,
    seed: u64,
    variants: u32,
    palette: &[u32],
) -> Result<Vec<RgbaImage>, String> {
    validate(r)?;
    // The dither matrix is 4 pixels: a size it does not divide would not tile.
    if !(8..=256).contains(&size) || !size.is_multiple_of(4) {
        return Err(format!(
            "A {size}-pixel tile cannot be drawn: use a multiple of 4 from 8 to 256."
        ));
    }
    if !(1..=MAX_VARIANTS).contains(&variants) {
        return Err(format!(
            "Variants must be 1 to {MAX_VARIANTS}, not {variants}."
        ));
    }
    let seeds = (0..variants).map(|k| noise::variant_seed(seed, k));
    let mut tiles = layers::draw_variants(r, size, seeds);
    if !palette.is_empty() {
        tiles
            .iter_mut()
            .for_each(|img| _ = quantize_to(img, palette));
    }
    Ok(tiles)
}

#[cfg(test)]
mod tests {
    use super::recipe::{Axis, BaseLayer, Layer, WallFace};
    use super::*;
    use std::collections::HashMap;

    fn base() -> BaseLayer {
        BaseLayer {
            ramp: vec!["#2a2a2d".into(), "#34343a".into(), "#3e3e44".into()],
            cells: Some(4),
            octaves: Some(3),
            dither: Some(true),
            noise: None,
            stretch: None,
            even: None,
            relief: None,
            roughness: None,
            metalness: None,
        }
    }

    fn with(layers: Vec<Layer>) -> TextureRecipe {
        TextureRecipe {
            base: base(),
            layers: layers.into_iter().map(Into::into).collect(),
            wall_face: None,
            depth: None,
        }
    }

    fn every_layer() -> Vec<(&'static str, Layer)> {
        let c = || "#b89a2e".to_string();
        vec![
            (
                "speckle",
                Layer::Speckle {
                    color: c(),
                    amount: 0.05,
                },
            ),
            (
                "cracks",
                Layer::Cracks {
                    color: c(),
                    cells: 3,
                    coverage: 0.4,
                    width: None,
                    relief: None,
                },
            ),
            (
                "blotches",
                Layer::Blotches {
                    color: c(),
                    cells: 4,
                    threshold: 0.7,
                    relief: None,
                },
            ),
            (
                "bricks",
                Layer::Bricks {
                    w: 8.0,
                    h: 4.0,
                    gap: 1.0,
                    offset: true,
                    colors: vec!["#c2bcaa".into(), "#b8b2a0".into()],
                    mortar: "#6e6a60".into(),
                    relief: None,
                    jitter: None,
                },
            ),
            (
                "stripes",
                Layer::Stripes {
                    axis: Axis::X,
                    pos: 15.0,
                    width: 2.0,
                    dash: Some([8.0, 8.0]),
                    color: c(),
                    wear: Some(0.2),
                },
            ),
            (
                "waves",
                Layer::Waves {
                    color: c(),
                    freq: 5,
                    threshold: 0.9,
                },
            ),
            (
                "grid",
                Layer::Grid {
                    step: 8.0,
                    width: None,
                    color: c(),
                },
            ),
            (
                "bevel",
                Layer::Bevel {
                    step: 8.0,
                    light: "#77746b".into(),
                    dark: "#4a4843".into(),
                },
            ),
            (
                "bricks with relief and jitter",
                Layer::Bricks {
                    w: 8.0,
                    h: 4.0,
                    gap: 1.0,
                    offset: true,
                    colors: vec!["#c2bcaa".into(), "#b8b2a0".into()],
                    mortar: "#6e6a60".into(),
                    relief: Some(1.0),
                    jitter: Some(1.0),
                },
            ),
            (
                "cracks with relief",
                Layer::Cracks {
                    color: c(),
                    cells: 3,
                    coverage: 0.4,
                    width: None,
                    relief: Some(1.0),
                },
            ),
            (
                "planks",
                Layer::Planks {
                    axis: Axis::X,
                    w: 6.0,
                    len: 24.0,
                    gap: 1.0,
                    colors: vec!["#8a5a34".into(), "#7c5030".into()],
                    seam: "#3a2414".into(),
                    grain: Some(0.6),
                    relief: Some(0.4),
                    jitter: Some(0.5),
                },
            ),
            (
                "stones",
                Layer::Stones {
                    cells: 4,
                    gap: 1.0,
                    colors: vec!["#7a746c".into(), "#6c665f".into()],
                    mortar: "#3a3632".into(),
                    relief: Some(0.6),
                    jitter: Some(0.5),
                },
            ),
            (
                "hex",
                Layer::Hex {
                    size: 8.0,
                    gap: 1.0,
                    colors: vec!["#8f8a80".into(), "#9b968b".into()],
                    mortar: "#4a4640".into(),
                    relief: Some(0.5),
                    jitter: Some(0.5),
                },
            ),
            (
                "herringbone",
                Layer::Herringbone {
                    w: 4.0,
                    gap: 1.0,
                    colors: vec!["#9a4a36".into(), "#8c4231".into()],
                    mortar: "#4a4038".into(),
                    relief: Some(0.5),
                    jitter: Some(0.5),
                },
            ),
            (
                "tufts",
                Layer::Tufts {
                    color: "#4f7a32".into(),
                    light: Some("#8ab05a".into()),
                    density: 0.15,
                    height: 3.0,
                },
            ),
            (
                "blotches with relief",
                Layer::Blotches {
                    color: c(),
                    cells: 4,
                    threshold: 0.7,
                    relief: Some(1.0),
                },
            ),
        ]
    }

    fn diff(a: [u8; 4], b: [u8; 4]) -> f64 {
        (0..3).map(|i| (a[i] as f64 - b[i] as f64).abs()).sum()
    }

    /// Mean colour step across the wrap seam, the mean across interior
    /// neighbours, and the sharpest interior step, for columns (`vertical`
    /// false) or rows.
    fn seam_and_interior(img: &RgbaImage, vertical: bool) -> (f64, f64, f64) {
        let n = img.width();
        let px = |a: u32, b: u32| {
            if vertical {
                img.get_pixel(b, a).0
            } else {
                img.get_pixel(a, b).0
            }
        };
        let seam: f64 = (0..n).map(|b| diff(px(n - 1, b), px(0, b))).sum::<f64>() / n as f64;
        let (mut inner, mut worst) = (0.0, 0.0f64);
        for a in 0..n - 1 {
            let step = (0..n).map(|b| diff(px(a, b), px(a + 1, b))).sum::<f64>() / n as f64;
            inner += step;
            worst = worst.max(step);
        }
        (seam, inner / (n - 1) as f64, worst)
    }

    #[test]
    fn every_layer_tiles_at_every_size() {
        // The measure from comfyui/templates/README.md: an image tiles when
        // its wrap seam is no more discontinuous than its own interior.
        // Averaged over 20 seeds, because a single seam of 32 pixels is noisy.
        //
        // Stones are irregular cells, like cracks: their mortar falls
        // anywhere, so they take the averaged bar below.
        //
        // A patterned layer is held to a different bar. Bricks, grids and
        // bevels put a line on one side of the seam by design, so the seam is
        // as sharp as the edge between any two cells — sharper than the average step,
        // which is mostly brick face. For those, the seam must be no sharper
        // than the sharpest step inside the tile.
        for (name, l) in every_layer() {
            let patterned = matches!(
                l,
                Layer::Bricks { .. }
                    | Layer::Grid { .. }
                    | Layer::Bevel { .. }
                    | Layer::Planks { .. }
                    | Layer::Hex { .. }
                    | Layer::Herringbone { .. }
            );
            for n in [16, 32, 64] {
                let (mut seams, mut inners, mut worst) = (0.0, 0.0, 0.0f64);
                for seed in 1..=20 {
                    let img = &render(&with(vec![l.clone()]), n, seed, 1, &[]).unwrap()[0];
                    for vertical in [false, true] {
                        let (s, i, m) = seam_and_interior(img, vertical);
                        seams += s;
                        inners += i;
                        worst = worst.max(m);
                        if patterned {
                            // 15% over: the seam is one more brick edge, and its
                            // shades are as random as any other edge's.
                            assert!(
                                s <= m * 1.15 + 1.0,
                                "{name} at {n}px: seam {s:.0} over the sharpest step {m:.0}"
                            );
                        }
                    }
                }
                if !patterned {
                    assert!(
                        seams <= inners * 1.25 + 1.0,
                        "{name} at {n}px: seam {seams:.0} against interior {inners:.0}"
                    );
                }
            }
        }
    }

    /// Parsed from JSON, as a model writes them.
    fn read_layers(layers: serde_json::Value) -> TextureRecipe {
        serde_json::from_value(serde_json::json!({
            "base": { "ramp": ["#2a2a2d", "#34343a", "#3e3e44"] }, "layers": layers
        }))
        .unwrap()
    }

    /// The seam against the interior, over 20 seeds. `patterned` as in
    /// [`every_layer_tiles_at_every_size`].
    fn assert_tiles(name: &str, r: &TextureRecipe, n: u32, patterned: bool) {
        let (mut seams, mut inners) = (0.0, 0.0);
        for seed in 1..=20 {
            let img = &render(r, n, seed, 1, &[]).unwrap()[0];
            for vertical in [false, true] {
                let (s, i, worst) = seam_and_interior(img, vertical);
                seams += s;
                inners += if patterned { worst } else { i };
            }
        }
        assert!(
            seams <= inners * 1.25 + 1.0,
            "{name} at {n}px: seam {seams:.0} against {inners:.0}"
        );
    }

    #[test]
    fn natural_ground_tiles_at_every_size() {
        use serde_json::json;
        let mut cases = vec![
            (
                "pebbles",
                read_layers(json!([{ "type": "pebbles", "cells": 6, "size": 4,
                "amount": 0.8, "colors": ["#b89a2e", "#8f7a2a"], "relief": 0.5, "jitter": 1 }])),
            ),
            (
                "blades",
                read_layers(json!([{ "type": "blades", "density": 0.5, "height": 6,
                "colors": ["#103010", "#206020", "#40a040"], "lean": 0.5 }])),
            ),
        ];
        for shape in ["leaf", "petal", "twig", "chip"] {
            cases.push((
                shape,
                read_layers(json!([{ "type": "scatter", "shape": shape,
                "colors": ["#b89a2e", "#8f7a2a"], "amount": 0.6, "size": 5 }])),
            ));
        }
        for noise in ["soft", "ridged", "billow", "cellular"] {
            for axis in ["x", "y"] {
                let mut r = read_layers(json!([]));
                r.base = serde_json::from_value(json!({
                    "ramp": ["#202020", "#808080", "#e0e0e0"], "noise": noise,
                    "stretch": { "axis": axis, "by": 3 }, "even": 0.7
                }))
                .unwrap();
                cases.push((noise, r));
            }
        }
        for (name, r) in &cases {
            for n in [16, 32, 64] {
                assert_tiles(name, r, n, false);
            }
        }
    }

    #[test]
    fn every_layer_still_tiles_when_mixed() {
        use serde_json::json;
        let stones = json!({ "type": "stones", "cells": 4, "gap": 1, "colors": ["#7a746c"],
            "mortar": "#3a3632" });
        let mixes = [
            json!({ "opacity": 0.5 }),
            json!({ "blend": "overlay" }),
            json!({ "warp": 0.7 }),
            json!({ "mask": { "in": "gaps", "of": 0 } }),
            json!({ "mask": { "in": "cells", "of": 0, "share": 0.5 } }),
            json!({ "mask": { "in": "edges", "of": 0, "width": 2 } }),
            json!({ "mask": { "in": "noise", "cells": 4, "above": 0.5, "soft": 0.2 } }),
        ];
        std::thread::scope(|scope| {
            for (name, layer) in every_layer() {
                let (stones, mixes) = (&stones, &mixes);
                scope.spawn(move || {
                    for mix in mixes {
                        let mut mixed = serde_json::to_value(&layer).unwrap();
                        let more = mix.as_object().unwrap().clone();
                        mixed.as_object_mut().unwrap().extend(more);
                        let r = read_layers(json!([stones, mixed]));
                        for n in [16, 32, 64] {
                            assert_tiles(&format!("{name} with {mix}"), &r, n, true);
                        }
                    }
                });
            }
        });
    }

    #[test]
    fn a_wall_face_still_tiles_across() {
        // A wall with a front face repeats along a wall, not up it.
        let mut r = with(vec![]);
        r.wall_face = Some(WallFace {
            height: 6.0,
            shade: 0.6,
        });
        let (mut seam, mut inner) = (0.0, 0.0);
        for seed in 1..=20 {
            let img = &render(&r, 32, seed, 1, &[]).unwrap()[0];
            let (s, i, _) = seam_and_interior(img, false);
            seam += s;
            inner += i;
            // And the face is there: the bottom row is darker than the top.
            let lum = |y: u32| {
                (0..32)
                    .map(|x| img.get_pixel(x, y).0[1] as u32)
                    .sum::<u32>()
            };
            assert!(lum(31) < lum(0));
        }
        assert!(seam <= inner * 1.25 + 1.0);
    }

    #[test]
    fn a_recipe_and_seed_always_give_the_same_pixels() {
        let r = with(every_layer().into_iter().take(8).map(|(_, l)| l).collect());
        let a = render(&r, 32, 9, 2, &[]).unwrap();
        let b = render(&r, 32, 9, 2, &[]).unwrap();
        assert_eq!(a[0].as_raw(), b[0].as_raw());
        assert_eq!(a[1].as_raw(), b[1].as_raw());
    }

    fn histogram(img: &RgbaImage) -> HashMap<[u8; 4], f64> {
        let mut h = HashMap::new();
        let total = (img.width() * img.height()) as f64;
        for p in img.pixels() {
            *h.entry(p.0).or_insert(0.0) += 1.0 / total;
        }
        h
    }

    #[test]
    fn variants_differ_in_detail_but_not_in_material() {
        let r = with(vec![
            Layer::Speckle {
                color: "#4c4c52".into(),
                amount: 0.05,
            },
            Layer::Cracks {
                color: "#1d1d20".into(),
                cells: 3,
                coverage: 0.55,
                width: None,
                relief: None,
            },
        ]);
        let v = render(&r, 32, 1, 4, &[]).unwrap();
        for i in 0..4 {
            for j in i + 1..4 {
                assert_ne!(v[i].as_raw(), v[j].as_raw(), "variants {i} and {j} match");
            }
        }
        // The same colours in about the same amounts. L1 distance between
        // colour histograms: 0 is identical, 2 shares no colour at all. The
        // noise is re-normalized per variant, so the split between shades
        // moves: measured up to 0.30 on this asphalt over seeds 1–4, about
        // 15% of pixels changing shade. The material is the same; the plan's
        // "within 5%" was a guess.
        let h0 = histogram(&v[0]);
        for img in &v[1..] {
            let h = histogram(img);
            let keys: std::collections::HashSet<_> = h0.keys().chain(h.keys()).collect();
            let l1: f64 = keys
                .iter()
                .map(|k| (h0.get(*k).unwrap_or(&0.0) - h.get(*k).unwrap_or(&0.0)).abs())
                .sum();
            assert!(l1 < 0.4, "histogram distance {l1:.2}");
        }
    }

    #[test]
    fn snaps_to_the_palette_given() {
        let palette = [0x101010ff, 0x808080ff, 0xf0f0f0ff];
        let r = with(every_layer().into_iter().take(8).map(|(_, l)| l).collect());
        let img = &render(&r, 32, 3, 1, &palette).unwrap()[0];
        let allowed: Vec<[u8; 4]> = palette
            .iter()
            .map(|p| super::super::profile::rgba(*p))
            .collect();
        assert!(img.pixels().all(|p| allowed.contains(&p.0)));
    }

    #[test]
    fn refuses_a_bad_recipe_naming_the_field() {
        let mut r = with(vec![Layer::Speckle {
            color: "orange".into(),
            amount: 0.1,
        }]);
        let e = render(&r, 32, 1, 1, &[]).unwrap_err();
        assert!(e.contains("layers[0].color"), "{e}");

        r.layers = vec![Layer::Grid {
            step: 99.0,
            width: None,
            color: "#000000".into(),
        }
        .into()];
        assert!(render(&r, 32, 1, 1, &[])
            .unwrap_err()
            .contains("layers[0].step"));

        r.layers.clear();
        r.base.ramp = vec!["#000000".into()];
        assert!(render(&r, 32, 1, 1, &[]).unwrap_err().contains("base.ramp"));

        let unknown = r##"{"base":{"ramp":["#000000","#ffffff"]},"layers":[{"type":"lava","color":"#ff0000"}]}"##;
        assert!(serde_json::from_str::<TextureRecipe>(unknown).is_err());
        let extra = r##"{"base":{"ramp":["#000000","#ffffff"],"sparkle":true}}"##;
        assert!(serde_json::from_str::<TextureRecipe>(extra).is_err());
    }

    #[test]
    fn refuses_sizes_and_counts_it_cannot_draw() {
        let r = with(vec![]);
        assert!(render(&r, 30, 1, 1, &[]).is_err());
        assert!(render(&r, 4, 1, 1, &[]).is_err());
        assert!(render(&r, 32, 1, 0, &[]).is_err());
        assert!(render(&r, 32, 1, MAX_VARIANTS + 1, &[]).is_err());
    }

    fn prototype_recipes() -> Vec<(String, TextureRecipe)> {
        fixture_recipes(include_str!("fixtures/prototype-recipes.json"))
    }

    /// Named recipes from a fixture file, in file order.
    fn fixture_recipes(text: &str) -> Vec<(String, TextureRecipe)> {
        let map: serde_json::Map<String, serde_json::Value> = serde_json::from_str(text).unwrap();
        map.into_iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    serde_json::from_value(v).unwrap_or_else(|e| panic!("{k}: {e}")),
                )
            })
            .collect()
    }

    fn expr_recipes() -> Vec<(String, TextureRecipe)> {
        fixture_recipes(include_str!("fixtures/expr-recipes.json"))
    }

    /// The guide's two formulas are the first two of the fixture, so what a
    /// model copies is what is tested here.
    #[test]
    fn the_guides_formulas_are_the_ones_tested() {
        let guide = guide::recipe_guide().join(" ");
        let guide = guide.split_whitespace().collect::<String>();
        for name in ["woven wicker", "dragon scales"] {
            let (_, r) = expr_recipes().into_iter().find(|(n, _)| n == name).unwrap();
            let Layer::Expr { value, .. } = &r.layers[0].layer else {
                panic!("{name} is not a formula");
            };
            let value = value.split_whitespace().collect::<String>();
            assert!(guide.contains(&value), "{name}");
        }
    }

    #[test]
    fn a_formula_tiles_at_every_size() {
        use serde_json::json;
        let expr = |value: &str| {
            read_layers(json!([{ "type": "expr", "value": value,
                "ramp": ["#202020", "#505050", "#808080", "#b0b0b0", "#e0e0e0"] }]))
        };
        for smooth in [
            "noise(4)",
            "noise(1)",
            "ridged(4)",
            "cell_edge(4)",
            "under()",
        ] {
            for n in [16, 32, 64] {
                assert_tiles(smooth, &expr(smooth), n, false);
            }
        }
        // A saw or a cell steps from one shade to another inside the tile as at
        // its edge, and a sine is at its steepest there.
        let mut stepped: Vec<_> = [
            "saw_x(2)",
            "saw_y(3)",
            "cell(4)",
            "floor(3 * saw_x(4)) / 3",
            "wave_x(3)",
            "wave_y(2)",
            "wave(2, -3)",
            "tri_x(2)",
            "tri_y(3)",
            "sin(6 * noise(3)) + tri_x(2) / 2",
        ]
        .map(|f| (f.to_string(), expr(f)))
        .into();
        stepped.extend(expr_recipes());
        for (name, r) in &stepped {
            for n in [16, 32, 64] {
                assert_tiles(name, r, n, true);
            }
        }
    }

    #[test]
    fn cover_shows_as_much_of_a_formula_as_it_says() {
        use serde_json::json;
        let grey = |layer: serde_json::Value| {
            let mut r = read_layers(json!([layer]));
            r.base.ramp = vec!["#000000".into(), "#000000".into()];
            render(&r, 32, 1, 1, &[]).unwrap()[0].get_pixel(3, 3).0[0]
        };
        let white = json!({ "type": "expr", "value": "1", "ramp": ["#000000", "#ffffff"] });
        let with = |key: &str, value: serde_json::Value| {
            let mut l = white.clone();
            l[key] = value;
            l
        };
        assert_eq!(grey(white.clone()), 255);
        assert_eq!(grey(with("cover", json!("0"))), 0);
        assert_eq!(grey(with("cover", json!("0.5"))), 128);
        let mut both = with("cover", json!("0.5"));
        both["opacity"] = json!(0.5);
        assert_eq!(grey(both), 64);
        let mask = |invert: bool| json!({ "in": "expr", "value": "0.25", "invert": invert });
        assert_eq!(grey(with("mask", mask(false))), 64);
        assert_eq!(grey(with("mask", mask(true))), 191);
    }

    #[test]
    fn the_example_recipes_parse_and_render() {
        let shaded = fixture_recipes(include_str!("fixtures/shaded-recipes.json"));
        let new = fixture_recipes(include_str!("fixtures/new-layer-recipes.json"));
        let mixed = fixture_recipes(include_str!("fixtures/mixed-recipes.json"));
        let exprs = expr_recipes();
        for (name, r) in shaded.into_iter().chain(new).chain(mixed).chain(exprs) {
            render(&r, 32, 1, 4, &[]).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn the_prototype_recipes_parse_and_render() {
        let recipes = prototype_recipes();
        assert_eq!(recipes.len(), 12);
        for (name, r) in &recipes {
            render(r, 32, 1, 4, &[]).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    /// FNV-1a over an image's raw bytes, for the pixel record below.
    fn pixel_hash(img: &RgbaImage) -> u64 {
        img.as_raw().iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// Each prototype recipe's four variants at 32 px, seed 1, hashed.
    fn prototype_hashes() -> std::collections::BTreeMap<String, Vec<String>> {
        prototype_recipes()
            .into_iter()
            .map(|(name, r)| {
                let hashes = render(&r, 32, 1, 4, &[])
                    .unwrap()
                    .iter()
                    .map(|img| format!("{:016x}", pixel_hash(img)))
                    .collect();
                (name, hashes)
            })
            .collect()
    }

    #[test]
    fn the_prototype_recipes_draw_the_pixels_they_always_have() {
        // A recipe saved in someone's spec must keep drawing the same tiles
        // when the renderer learns new things. Rewrite the record only on
        // purpose: `cargo test --lib record_prototype_pixels -- --ignored`.
        let want: std::collections::BTreeMap<String, Vec<String>> =
            serde_json::from_str(include_str!("fixtures/prototype-pixels.json")).unwrap();
        assert_eq!(prototype_hashes(), want);
    }

    /// Not a check: rewrites `fixtures/prototype-pixels.json`.
    #[test]
    #[ignore]
    fn record_prototype_pixels() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/image_ops/texture/fixtures/prototype-pixels.json"
        );
        let text = serde_json::to_string_pretty(&prototype_hashes()).unwrap();
        std::fs::write(path, text + "\n").unwrap();
    }

    /// Not a check: writes each prototype recipe tiled 2×2, with its four
    /// variants, for a person to look at.
    /// `TEXTURE_PREVIEW_DIR=/tmp/t cargo test --lib texture -- --ignored`
    #[test]
    #[ignore]
    fn write_previews() {
        let Ok(dir) = std::env::var("TEXTURE_PREVIEW_DIR") else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let mut recipes = prototype_recipes();
        recipes.extend(fixture_recipes(include_str!(
            "fixtures/shaded-recipes.json"
        )));
        recipes.extend(fixture_recipes(include_str!(
            "fixtures/new-layer-recipes.json"
        )));
        recipes.extend(fixture_recipes(include_str!("fixtures/mixed-recipes.json")));
        recipes.extend(expr_recipes());
        let (n, scale) = (32u32, 6u32);
        let t = n * scale;
        let cols = 4u32;
        let rows = recipes.len() as u32;
        // Per recipe: the base tiled 2×2, then variants 1–3 each tiled 2×2.
        let mut sheet = RgbaImage::from_pixel(
            cols * (2 * t + 12),
            rows * (2 * t + 12),
            image::Rgba([40, 40, 40, 255]),
        );
        for (row, (_, r)) in recipes.iter().enumerate() {
            let v = render(r, n, 1, 4, &[]).unwrap();
            for (col, img) in v.iter().enumerate() {
                let big = image::imageops::resize(img, t, t, image::imageops::FilterType::Nearest);
                for (dx, dy) in [(0, 0), (t, 0), (0, t), (t, t)] {
                    image::imageops::overlay(
                        &mut sheet,
                        &big,
                        (col as u32 * (2 * t + 12) + dx) as i64,
                        (row as u32 * (2 * t + 12) + dy) as i64,
                    );
                }
            }
        }
        sheet.save(format!("{dir}/variants.png")).unwrap();
        // And each recipe's base laid out 4×4 with its variants mixed by a
        // hash of position, the way a tilemap would place them.
        let mut map = RgbaImage::new(recipes.len() as u32 * (4 * t + 12), 4 * t);
        for (i, (_, r)) in recipes.iter().enumerate() {
            let v = render(r, n, 1, 4, &[]).unwrap();
            for cy in 0..4u32 {
                for cx in 0..4u32 {
                    let k = (noise::variant_seed(cx as u64 * 31 + cy as u64, 0) % 4) as usize;
                    let big =
                        image::imageops::resize(&v[k], t, t, image::imageops::FilterType::Nearest);
                    image::imageops::overlay(
                        &mut map,
                        &big,
                        (i as u32 * (4 * t + 12) + cx * t) as i64,
                        (cy * t) as i64,
                    );
                }
            }
        }
        map.save(format!("{dir}/mixed.png")).unwrap();
    }
}
