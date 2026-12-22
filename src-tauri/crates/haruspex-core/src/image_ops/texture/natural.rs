//! Loose ground: pebbles, things scattered on it, and a cover of grass.
//!
//! What lies on the ground is placed one to a square of a jittered grid, so it
//! never clumps into a spot that shows in every copy of the tile. The squares
//! that hold something are spread out too, and each takes the same random
//! numbers whether or not it does, so asking for more adds to what is there and
//! moves none of it.

use std::f32::consts::{PI, TAU};

use image::RgbaImage;

use super::join::{self, Cells};
use super::layers::{put, rgb, scaled};
use super::noise::{count_for, Rng};
use super::recipe::ScatterShape;
use super::shade::{jitter_cells, relief_raised, NONE};

/// How dark the lower edge of a scattered shape is.
const LOWER_EDGE: f32 = 0.72;

/// Steps of the plastic-number sequence, which spreads points over a square
/// however many of them there are.
const SPREAD: (f32, f32) = (0.754_877_7, 0.569_840_3);

/// One thing on the ground.
pub struct Item {
    pub x: f32,
    pub y: f32,
    /// How it is turned, as a unit vector along it.
    pub along: (f32, f32),
    pub len: f32,
    /// Its own proportions, 0.75 to 1.25.
    pub fat: f32,
    pub colour: [u8; 3],
}

/// `amount` of the squares of a `squares`² grid hold an item about `len`
/// pixels long.
pub fn items(
    rng: &mut Rng,
    n: u32,
    squares: u32,
    amount: f32,
    len: f32,
    colors: &[String],
) -> Vec<Option<Item>> {
    let step = n as f32 / squares as f32;
    let shades: Vec<[u8; 3]> = colors.iter().map(|c| rgb(c)).collect();
    let margin = rng.margin as f32;
    let place = |rng: &mut Rng| {
        let start = rng.next_f32();
        (0..squares * squares)
            .map(|i| {
                let (gx, gy) = ((i % squares) as f32, (i / squares) as f32);
                // Low numbers fall far apart, where a random pick would clump.
                let here = (start + gx * SPREAD.0 + gy * SPREAD.1).fract() < amount;
                let (jx, jy) = (rng.next_f32(), rng.next_f32());
                let turn = rng.next_f32() * TAU;
                let item = Item {
                    x: (gx + jx) * step,
                    y: (gy + jy) * step,
                    along: (turn.cos(), turn.sin()),
                    len: len * (0.75 + 0.5 * rng.next_f32()),
                    fat: 0.75 + 0.5 * rng.next_f32(),
                    colour: shades[rng.below(shades.len())],
                };
                here.then_some(item)
            })
            .collect()
    };
    join::placed(rng, place, |item| {
        item.as_ref().is_some_and(|i| {
            // The longest reach any shape has from its middle.
            let reach = 0.65 * i.len + 1.0 + margin;
            let out = |v: f32| v < reach || v + reach > n as f32;
            out(i.x) || out(i.y)
        })
    })
}

/// Which item each pixel shows, the later over the earlier, [`NONE`] for
/// bare ground. `covers` is asked for a pixel's place along and across an
/// item, in pixels from its middle.
fn lay(items: &[Option<Item>], n: u32, covers: impl Fn(&Item, f32, f32) -> bool) -> Vec<u32> {
    let mut owner = vec![NONE; (n * n) as usize];
    for (id, item) in (0u32..).zip(items) {
        let Some(item) = item else { continue };
        let (cx, cy) = (item.x.floor() as i64, item.y.floor() as i64);
        // Never more than the tile, or an item would wrap onto itself.
        let reach = ((item.len * 0.8).ceil() as i64 + 1).min(n as i64 / 2 - 1);
        for y in cy - reach..=cy + reach {
            for x in cx - reach..=cx + reach {
                let (dx, dy) = (x as f32 + 0.5 - item.x, y as f32 + 0.5 - item.y);
                let along = dx * item.along.0 + dy * item.along.1;
                let across = dy * item.along.0 - dx * item.along.1;
                // The middle pixel always, so a small one never vanishes.
                if (x, y) == (cx, cy) || covers(item, along, across) {
                    let wrap = |v: i64| v.rem_euclid(n as i64) as u32;
                    owner[(wrap(y) * n + wrap(x)) as usize] = id;
                }
            }
        }
    }
    owner
}

fn fill(img: &mut RgbaImage, items: &[Option<Item>], owner: &[u32]) {
    let n = img.width();
    for (i, id) in (0u32..).zip(owner) {
        if let Some(Some(item)) = items.get(*id as usize) {
            put(img, i % n, i / n, item.colour);
        }
    }
}

/// Separate rounded stones about `size` across. Returns the stone each pixel
/// is in. `first` is what it returned for the first variant.
#[allow(clippy::too_many_arguments)]
pub fn pebbles(
    img: &mut RgbaImage,
    rng: &mut Rng,
    first: Option<&[u32]>,
    cells: u32,
    size: f32,
    amount: f32,
    colors: &[String],
    relief: Option<f32>,
    jitter: Option<f32>,
) -> Cells {
    let n = img.width();
    let squares = cells.clamp(1, n / 2);
    let stones = items(rng, n, squares, amount, scaled(size, n, 1.0), colors);
    let owner = lay(&stones, n, |s, u, v| {
        let (a, b) = (s.len / 2.0, s.len / 2.0 * s.fat);
        (u / a).powi(2) + (v / b).powi(2) <= 1.0
    });
    fill(img, &stones, &owner);
    let cells = Cells::new(owner, first, n, rng.margin);
    if let Some(j) = jitter.filter(|j| *j > 0.0) {
        jitter_cells(img, &cells, first, j, rng);
    }
    if let Some(r) = relief.filter(|r| *r > 0.0) {
        relief_raised(img, &cells.id, r);
    }
    cells
}

/// How far apart things `len` long lie when they hide the ground.
pub fn pitch(shape: ScatterShape, len: f32) -> f32 {
    let share = match shape {
        ScatterShape::Leaf | ScatterShape::Petal => 0.6,
        ScatterShape::Twig | ScatterShape::Chip => 0.7,
    };
    (len * share).max(1.5)
}

/// How wide each side of a thing is at `u` along it, and how far that is from
/// its nearer end, all as shares of its length; ±0.5 is an end.
pub fn half_width(shape: ScatterShape, fat: f32, u: f32) -> (f32, f32) {
    let end = 0.5 - u.abs();
    match shape {
        // Pointed at both ends.
        ScatterShape::Leaf => (0.3 * fat * (1.0 - (2.0 * u).powi(2)), end),
        // Round, and narrower at one end.
        ScatterShape::Petal => (
            0.36 * fat * (1.0 - (2.0 * u).powi(4)) * (0.75 + 0.5 * u),
            end,
        ),
        ScatterShape::Twig => (0.05, end),
        // Cut square, one end narrower.
        ScatterShape::Chip => (0.25 * fat * (1.0 + u), 0.4 - u.abs()),
    }
}

/// Small flat shapes at every angle, `amount` 1 enough to hide the ground.
pub fn scatter(
    img: &mut RgbaImage,
    rng: &mut Rng,
    shape: ScatterShape,
    colors: &[String],
    amount: f32,
    size: f32,
) {
    let n = img.width();
    let len = scaled(size, n, 1.0);
    let squares = count_for(n, pitch(shape, len));
    let things = items(rng, n, squares, amount, len, colors);
    let owner = lay(&things, n, |s, along, across| {
        // From the middle, as a share of the length: ±0.5 is an end.
        let (u, v) = (along / s.len, (across / s.len).abs());
        let (half, end) = half_width(shape, s.fat, u);
        // A twig is a line, however long.
        match shape {
            ScatterShape::Twig => end >= 0.0 && across.abs() <= (half * s.len).max(0.6),
            _ => end >= 0.0 && v <= half,
        }
    });
    fill(img, &things, &owner);
    for y in 0..n {
        for x in 0..n {
            let at = |y: u32| owner[(y % n * n + x) as usize];
            // Only where there is more of it above, so a thin one keeps its
            // colour.
            if at(y) != NONE && at(y + 1) != at(y) && at(y + n - 1) == at(y) {
                let p = img.get_pixel(x, y).0;
                let c = |k: usize| (p[k] as f32 * LOWER_EDGE).round() as u8;
                put(img, x, y, [c(0), c(1), c(2)]);
            }
        }
    }
}

/// A full cover of grass, seen from above and a little in front: `colors` from
/// a blade's root to its tip, the deepest shade between the blades.
pub fn blades(
    img: &mut RgbaImage,
    rng: &mut Rng,
    colors: &[String],
    density: f32,
    height: f32,
    lean: f32,
) {
    let n = img.width();
    let shades: Vec<[u8; 3]> = colors.iter().map(|c| rgb(c)).collect();
    let tall = scaled(height, n, 2.0);
    let wide = scaled(1.0, n, 1.0).round() as u32;
    let columns = n / wide;
    // Down a column, a blade's tip shows as far as the next blade's: closer
    // blades show less of their roots.
    let rows = count_for(n, (tall * (1.3 - 0.9 * density)).max(1.5));
    // How far above its root the nearest blade is at each pixel, 0 for none.
    // The root of the nearest is the lowest on the screen, and at any pixel
    // that is the blade showing the highest part of itself.
    let mut up = vec![0.0f32; (n * n) as usize];
    let mut shown = vec![shades[0]; (n * n) as usize];
    let grow = |rng: &mut Rng| {
        (0..columns)
            .flat_map(|column| (0..rows).map(move |row| (column, row)))
            .map(|(column, row)| {
                let root = ((row as f32 + rng.next_f32()) * n as f32 / rows as f32) as i64;
                let h = tall * (0.65 + 0.35 * rng.next_f32());
                let bend = (lean + 0.5 * (rng.next_f32() - 0.5)) * h * 0.6;
                (column * wide, root, h, bend)
            })
            .collect::<Vec<(u32, i64, f32, f32)>>()
    };
    let edge = 1.0 + rng.margin as f32;
    let crosses = |(x, root, h, bend): &(u32, i64, f32, f32)| {
        let (left, right) = (*x as f32 + bend.min(0.0), *x as f32 + bend.max(0.0));
        *root as f32 <= *h + edge
            || left < edge
            || right + wide as f32 + edge > n as f32
            || *root as f32 + edge > n as f32
    };
    for (at, root, h, bend) in join::placed(rng, grow, crosses) {
        for t in 0..h.round() as i64 {
            let f = (t as f32 + 0.5) / h;
            let x0 = at as i64 + (bend * f * (PI * f / 2.0).sin()).round() as i64;
            let shade = shades[((f * shades.len() as f32) as usize).min(shades.len() - 1)];
            for x in x0..x0 + wide as i64 {
                let (x, y) = (x.rem_euclid(n as i64), (root - t).rem_euclid(n as i64));
                let i = (y * n as i64 + x) as usize;
                if t as f32 + 1.0 > up[i] {
                    up[i] = t as f32 + 1.0;
                    shown[i] = shade;
                }
            }
        }
    }
    for (i, c) in (0u32..).zip(shown) {
        put(img, i % n, i / n, c);
    }
}

/// Grit for the smooth style: grains of every size up to a unit, `amount` of
/// the tile covered by them.
pub fn grains(rng: &mut Rng, n: u32, amount: f32, colour: [u8; 3]) -> Vec<Option<Item>> {
    let squares = 2 * n;
    let margin = rng.margin as f32;
    let strew = |rng: &mut Rng| {
        (0..squares * squares)
            .map(|i| {
                let here = rng.next_f32() < 0.8 * amount;
                let (jx, jy) = (rng.next_f32(), rng.next_f32());
                let turn = rng.next_f32() * TAU;
                let item = Item {
                    x: ((i % squares) as f32 + jx) / 2.0,
                    y: ((i / squares) as f32 + jy) / 2.0,
                    along: (turn.cos(), turn.sin()),
                    len: 0.3 + 0.6 * rng.next_f32(),
                    fat: 0.6 + 0.4 * rng.next_f32(),
                    colour,
                };
                here.then_some(item)
            })
            .collect()
    };
    join::placed(rng, strew, |g: &Option<Item>| {
        g.as_ref().is_some_and(|g| {
            let out = |v: f32| v < 1.0 + margin || v + 1.0 + margin > n as f32;
            out(g.x) || out(g.y)
        })
    })
}

/// A blade of grass, for the smooth style.
pub struct Blade {
    pub x: f32,
    pub root: f32,
    pub height: f32,
    /// How far its tip is from above its root.
    pub bend: f32,
}

impl Blade {
    /// Whether it comes within `margin` of the edge of a tile `n` across.
    fn crosses(&self, margin: f32, n: f32) -> bool {
        let edge = 1.0 + margin;
        let (left, right) = (self.x + self.bend.min(0.0), self.x + self.bend.max(0.0));
        left < edge || right + edge > n || self.root - self.height < edge || self.root + edge > n
    }
}

/// `clumps` tufts, each a fan of blades `height` tall.
pub fn tufts(rng: &mut Rng, n: u32, clumps: usize, height: f32) -> Vec<Blade> {
    let (n, margin) = (n as f32, rng.margin as f32);
    let grow = |rng: &mut Rng| {
        (0..clumps)
            .map(|_| {
                let (x, root) = (rng.next_f32() * n, rng.next_f32() * n);
                (0..7)
                    .map(|k| {
                        // Out from the middle, the outer ones shorter.
                        let out = (k as f32 - 3.0) / 3.0;
                        Blade {
                            x: x + 0.7 * out,
                            root: root + 0.3 * rng.next_f32(),
                            height: height
                                * (1.0 - 0.35 * out.abs())
                                * (0.8 + 0.4 * rng.next_f32()),
                            bend: 0.35 * height * (out + 0.6 * (rng.next_f32() - 0.5)),
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let crosses = |c: &Vec<Blade>| c.iter().any(|b| b.crosses(margin, n));
    let clumps = join::placed(rng, grow, crosses);
    clumps.into_iter().flatten().collect()
}

/// A full cover of grass blades, as [`blades`] plants them but finer.
pub fn lawn(rng: &mut Rng, n: u32, density: f32, height: f32, lean: f32) -> Vec<Blade> {
    let columns = 2 * n;
    let rows = count_for(n, (height * (1.3 - 0.9 * density)).max(1.5));
    let margin = rng.margin as f32;
    let n = n as f32;
    let grow = |rng: &mut Rng| {
        (0..columns * rows)
            .map(|i| {
                let (column, row) = ((i % columns) as f32, (i / columns) as f32);
                let tall = height * (0.65 + 0.35 * rng.next_f32());
                Blade {
                    x: (column + rng.next_f32()) * n / columns as f32,
                    root: (row + rng.next_f32()) * n / rows as f32,
                    height: tall,
                    bend: (lean + 0.7 * (rng.next_f32() - 0.5)) * tall * 0.6,
                }
            })
            .collect()
    };
    join::placed(rng, grow, |b: &Blade| b.crosses(margin, n))
}

#[cfg(test)]
mod tests {
    use super::super::recipe::TextureRecipe;
    use super::super::render;
    use super::*;
    use serde_json::{json, Value};

    const GROUND: [u8; 4] = [0, 0, 0, 255];

    fn draw(layer: Value, n: u32, seed: u64) -> RgbaImage {
        let r: TextureRecipe = serde_json::from_value(json!({
            "base": { "ramp": ["#000000", "#000000"] }, "layers": [layer]
        }))
        .unwrap();
        render(&r, n, seed, 1, &[]).unwrap().remove(0)
    }

    fn painted(img: &RgbaImage) -> usize {
        img.pixels().filter(|p| p.0 != GROUND).count()
    }

    fn scattered(shape: &str, amount: f32) -> RgbaImage {
        draw(
            json!({ "type": "scatter", "shape": shape, "colors": ["#ffffff"],
                "amount": amount, "size": 5 }),
            32,
            3,
        )
    }

    #[test]
    fn more_of_a_shape_adds_to_what_is_there() {
        for shape in ["leaf", "petal", "twig", "chip"] {
            assert_eq!(painted(&scattered(shape, 0.0)), 0);
            let (some, more) = (scattered(shape, 0.3), scattered(shape, 0.8));
            assert!(
                painted(&some) > 0 && painted(&more) > painted(&some),
                "{shape}"
            );
            for (a, b) in some.pixels().zip(more.pixels()) {
                assert!(a.0 == GROUND || b.0 != GROUND, "{shape} moved");
            }
        }
    }

    #[test]
    fn full_leaves_hide_most_of_the_ground() {
        let share = painted(&scattered("leaf", 1.0)) as f32 / 1024.0;
        assert!(share > 0.8, "{share}");
    }

    #[test]
    fn every_pebble_shows_however_small_and_there_is_ground_between() {
        let layer = json!({ "type": "pebbles", "cells": 4, "size": 1, "amount": 1,
            "colors": ["#ffffff"] });
        for n in [8, 16, 32, 64] {
            let shown = painted(&draw(layer.clone(), n, 1));
            assert!(
                shown >= 10 && shown < (n * n) as usize / 2,
                "{shown} at {n}"
            );
        }
    }

    #[test]
    fn blades_cover_everything_in_their_own_colours() {
        let img = draw(
            json!({ "type": "blades", "colors": ["#103010", "#206020", "#40a040"],
                "density": 0.5, "height": 5, "lean": 0.4 }),
            32,
            1,
        );
        let mut seen: Vec<[u8; 4]> = img.pixels().map(|p| p.0).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(!seen.contains(&GROUND));
    }
}
