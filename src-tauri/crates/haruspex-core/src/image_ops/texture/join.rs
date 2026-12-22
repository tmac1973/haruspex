//! What lets any two variants of a texture sit side by side.
//!
//! Each variant wraps onto itself, but a stone or a stain that crosses its edge
//! is only half a stone beside another variant. So whatever crosses an edge is
//! the first variant's, in every variant, and only what lies inside differs.
//! The first variant is drawn as it would be alone.

use std::collections::HashMap;

use super::noise::{Field, Rng};
use super::shade::NONE;

/// How many pixels in from the nearest edge pixel `i` is.
pub fn from_edge(i: u32, n: u32) -> u32 {
    let near = |v: u32| v.min(n - 1 - v);
    near(i % n).min(near(i / n))
}

/// A field drawn with `f`: a variant's own in the middle, easing into the
/// first variant's at the edges.
pub fn field(rng: &mut Rng, n: u32, f: impl Fn(&mut Rng) -> Field) -> Field {
    let (mut own, first) = rng.both(f);
    let Some(first) = first else { return own };
    let ease = (n / 4) as f32;
    for (i, (v, f)) in (0u32..).zip(own.iter_mut().zip(first)) {
        let t = (from_edge(i, n).saturating_sub(rng.margin) as f32 / ease).min(1.0);
        *v = f + (*v - f) * t * t * (3.0 - 2.0 * t);
    }
    own
}

/// Things placed one by one: a variant's own, with the first variant's in the
/// place of each where either would cross an edge.
pub fn placed<T>(
    rng: &mut Rng,
    f: impl Fn(&mut Rng) -> Vec<T>,
    crosses: impl Fn(&T) -> bool,
) -> Vec<T> {
    let (own, first) = rng.both(f);
    let Some(first) = first else { return own };
    let pick = |(own, first): (T, T)| {
        if crosses(&own) || crosses(&first) {
            first
        } else {
            own
        }
    };
    own.into_iter().zip(first).map(pick).collect()
}

/// The cell each pixel of a layer is in, [`NONE`] in a gap.
pub struct Cells {
    pub id: Vec<u32>,
    /// Of a variant's cells that cross an edge, the first variant's there,
    /// whose colour they take.
    same: HashMap<u32, u32>,
}

impl Cells {
    /// `first` is the first variant's cells, for any variant after it, and
    /// `margin` as in [`Rng`].
    pub fn new(id: Vec<u32>, first: Option<&[u32]>, n: u32, margin: u32) -> Self {
        let mut same = HashMap::new();
        for (i, theirs) in (0u32..).zip(first.into_iter().flatten()) {
            let own = id[i as usize];
            if margin > 0 && from_edge(i, n) <= margin && own != NONE && *theirs != NONE {
                same.entry(own).or_insert(*theirs);
            }
        }
        if let Some(first) = first {
            let last = n - 1;
            for k in 0..n {
                for (a, b) in [(k * n, k * n + last), (k, last * n + k)] {
                    let (a, b) = (a as usize, b as usize);
                    let theirs = [first[a], first[b]].into_iter().find(|c| *c != NONE);
                    if let (true, Some(theirs)) = (id[a] != NONE && id[a] == id[b], theirs) {
                        same.entry(id[a]).or_insert(theirs);
                    }
                }
            }
        }
        Self { id, same }
    }

    /// The first variant's cell that `id` stands for, when it crosses an edge.
    pub fn first(&self, id: u32) -> Option<u32> {
        self.same.get(&id).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::super::recipe::TextureRecipe;
    use super::super::{presets, render};
    use image::RgbaImage;
    use serde_json::{json, Value};

    fn variants(base: Value, layers: Value, n: u32) -> Vec<RgbaImage> {
        let r: TextureRecipe =
            serde_json::from_value(json!({ "base": base, "layers": layers })).unwrap();
        render(&r, n, 3, 6, &[]).unwrap()
    }

    fn edge(img: &RgbaImage) -> Vec<[u8; 4]> {
        let (n, last) = (img.width(), img.width() - 1);
        (0..n)
            .flat_map(|k| [(0, k), (last, k), (k, 0), (k, last)])
            .map(|(x, y)| img.get_pixel(x, y).0)
            .collect()
    }

    /// Everything but loose specks, which nothing runs across an edge from.
    #[test]
    fn variants_have_one_edge_and_different_middles() {
        let flat = json!({ "ramp": ["#808080", "#808080"] });
        let mut cases = vec![];
        for noise in ["soft", "ridged", "billow", "cellular"] {
            let base = json!({ "ramp": ["#101010", "#808080", "#f0f0f0"], "noise": noise,
                "even": 0.7, "stretch": { "axis": "x", "by": 2 } });
            cases.push((noise.to_string(), base, json!([])));
        }
        for l in [
            json!({ "type": "bricks", "w": 8, "h": 8, "gap": 1, "offset": true, "jitter": 1,
                "colors": ["#ff0000", "#0000ff"], "mortar": "#000000", "warp": 1 }),
            json!({ "type": "planks", "axis": "x", "w": 8, "len": 16, "gap": 1, "jitter": 1,
                "colors": ["#ff0000", "#0000ff"], "seam": "#000000", "warp": 1 }),
            json!({ "type": "stones", "cells": 6, "gap": 1, "jitter": 1, "relief": 0.5,
                "colors": ["#ff0000", "#0000ff"], "mortar": "#000000", "warp": 0.6 }),
            json!({ "type": "scatter", "shape": "chip", "colors": ["#ff0000", "#0000ff"],
                "amount": 0.6, "size": 3, "warp": 0.6 }),
            json!({ "type": "cracks", "cells": 5, "coverage": 0.3, "color": "#ff0000" }),
            json!({ "type": "blotches", "cells": 5, "threshold": 0.5, "color": "#ff0000" }),
            json!({ "type": "waves", "freq": 5, "threshold": 0.5, "color": "#ff0000" }),
            json!({ "type": "blotches", "cells": 5, "threshold": 0.5, "color": "#ff0000",
                "warp": 0.5, "mask": { "in": "noise", "cells": 4, "above": 0.4 } }),
            json!({ "type": "stones", "cells": 5, "gap": 1, "colors": ["#808080"],
                "mortar": "#000000" }),
            json!({ "type": "expr", "ramp": ["#000000", "#808080", "#ffffff"],
                "value": "cell(6) * smoothstep(0, 0.3, cell_edge(6)) + ridged(4) * tri_x(3)",
                "cover": "noise(4, 2) > 0.3" }),
            json!({ "type": "expr", "ramp": ["#000000", "#808080", "#ffffff"],
                "value": "cell(6)", "warp": 0.6, "mask": { "in": "expr", "value": "noise(5)" } }),
        ] {
            cases.push((l.to_string(), flat.clone(), json!([l])));
        }
        for (name, base, layers) in cases {
            for n in [16, 32, 64] {
                let v = variants(base.clone(), layers.clone(), n);
                for (k, img) in v.iter().enumerate().skip(1) {
                    assert_eq!(edge(img), edge(&v[0]), "{name} at {n}, variant {k}");
                    assert_ne!(img, &v[0], "{name} at {n}, variant {k}");
                }
            }
        }
    }

    /// How much sharper the step is between two different tiles than where one
    /// meets itself, over every preset and pair.
    #[test]
    fn every_preset_joins_its_variants_as_it_joins_itself() {
        for name in presets::preset_names() {
            let r: TextureRecipe = serde_json::from_value(presets::preset(name).unwrap()).unwrap();
            for n in [32, 64] {
                let (mut alone, mut mixed) = (0.0, 0.0);
                for seed in 1..=3 {
                    let v = render(&r, n, seed, 6, &[]).unwrap();
                    for (i, a) in v.iter().enumerate() {
                        for (j, b) in v.iter().enumerate() {
                            let step: u32 = (0..n)
                                .flat_map(|k| {
                                    let across = (a.get_pixel(n - 1, k), b.get_pixel(0, k));
                                    let down = (a.get_pixel(k, n - 1), b.get_pixel(k, 0));
                                    [across, down]
                                })
                                .flat_map(|(p, q)| (0..3).map(|c| p[c].abs_diff(q[c]) as u32))
                                .sum();
                            match i == j {
                                true => alone += step as f32 / 6.0,
                                false => mixed += step as f32 / 30.0,
                            }
                        }
                    }
                }
                assert!(
                    mixed <= alone * 1.1 + n as f32,
                    "{name} at {n}: {mixed:.0} between variants, {alone:.0} alone"
                );
            }
        }
    }

    /// Bricks and boards that cross an edge are one colour on both sides.
    #[test]
    fn a_brick_across_the_edge_is_one_colour() {
        let base = json!({ "ramp": ["#808080", "#808080"] });
        for l in [
            json!({ "type": "bricks", "w": 8, "h": 8, "gap": 1, "offset": true, "jitter": 1,
                "colors": ["#ff0000", "#00ff00", "#0000ff"], "mortar": "#000000" }),
            json!({ "type": "planks", "axis": "x", "w": 8, "len": 16, "gap": 1, "jitter": 1,
                "colors": ["#ff0000", "#00ff00", "#0000ff"], "seam": "#000000" }),
        ] {
            let v = variants(base.clone(), json!([l]), 32);
            let mut met = 0;
            for (a, b) in v.iter().flat_map(|a| v.iter().map(move |b| (a, b))) {
                // The middles of the four rows.
                for y in [4, 12, 20, 28] {
                    let (p, q) = (a.get_pixel(31, y).0, b.get_pixel(0, y).0);
                    let mortar = |p: [u8; 4]| p[..3] == [0, 0, 0];
                    if !mortar(p) && !mortar(q) {
                        met += 1;
                        assert_eq!(p, q, "{l}");
                    }
                }
            }
            assert!(met > 36, "{met}");
            assert_ne!(v[0], v[1]);
        }
    }
}
