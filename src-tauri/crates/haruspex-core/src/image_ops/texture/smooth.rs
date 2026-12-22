//! The smooth style: a recipe drawn with soft edges and a height, at the size
//! a 3D material wants.
//!
//! It works in the recipe's own units, 32 to the tile, and samples them at any
//! size, so a recipe looks the same at 128 pixels as at 1024. Each layer gives
//! a [`Surface`] (its colour, where it covers, how far it rises) and the
//! surfaces are mixed into one [`Canvas`], which the colour and every map are
//! read from: that is why they line up.
//!
//! The pixel style shares none of this, so its tiles keep their pixels.

use super::cells::{each, smooth_fbm, Grid, Near};
use super::expr::{self, Inputs};
use super::join::{field, from_edge};
use super::layers::{herringbone_brick, rgb};
use super::mix::{mortared, Blend, LayerEntry, Mask, DEFAULT_EDGE};
use super::natural::{self, Item};
use super::noise::{
    blur, count_for, lumps, normalize, ridge, spread_points, variant_seed, Field, Rng,
};
use super::recipe::{Axis, BaseLayer, BaseNoise, Layer, ScatterShape, TextureRecipe, DESIGN_SIZE};
use super::shade::JITTER;
use crate::image_ops::ground::lightness;

/// The tile's edge in design units.
const TILE: u32 = DESIGN_SIZE as u32;
/// Where the layers' seeds start, clear of the pixel style's.
const LAYER_SEEDS: u32 = 2000;
/// How much a layer rises when it doesn't say.
const RELIEF: f32 = 0.5;
/// How far stones and cracks wander off a straight line, in units.
const WOBBLE: f32 = 0.7;

pub type Rgb = [f32; 3];

/// Everything drawn so far, a value to a pixel. Colours are linear light.
pub struct Canvas {
    pub n: u32,
    pub colour: Vec<Rgb>,
    /// In design units, so a slope is the same at every size.
    pub height: Field,
    pub roughness: Field,
    pub metalness: Field,
    pub glow: Vec<Rgb>,
}

/// One layer, before it is mixed in.
struct Surface {
    colour: Vec<Rgb>,
    /// How much of the colour under it to add to its own: a brick keeps the
    /// base's grain. Apart from the colour, so that a warp doesn't bend it.
    grain: Option<Field>,
    /// How much of it covers each pixel, 0 to 1.
    cover: Field,
    rise: Field,
    parts: Option<Parts>,
}

/// What a layer of cells or lines leaves for later layers' masks.
struct Parts {
    /// 1 in the mortar, a seam or a crack; 0 on a cell.
    gap: Field,
    /// The cell each pixel is in or nearest.
    id: Vec<u32>,
    /// How far from the gap it is, in units.
    inside: Field,
}

pub fn linear(c: [u8; 3]) -> Rgb {
    c.map(|v| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

pub fn srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t)
}

fn times(c: Rgb, by: f32) -> Rgb {
    c.map(|v| v * by)
}

fn ease(from: f32, to: f32, v: f32) -> f32 {
    let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A colour of `ramp`, mixed between its two nearest.
fn on_ramp(ramp: &[Rgb], v: f32) -> Rgb {
    let at = v.clamp(0.0, 1.0) * (ramp.len() - 1) as f32;
    let low = (at as usize).min(ramp.len() - 1);
    blend(ramp[low], ramp[(low + 1).min(ramp.len() - 1)], at.fract())
}

fn ramp_of(colors: &[String]) -> Vec<Rgb> {
    colors.iter().map(|c| linear(rgb(c))).collect()
}

/// A rounded shoulder: 0 at the edge, 1 from `width` in.
fn shoulder(inside: f32, width: f32) -> f32 {
    let t = (inside / width).clamp(0.0, 1.0);
    (1.0 - (1.0 - t) * (1.0 - t)).sqrt()
}

/// Soften by a pixel, for what has hard steps in it.
fn soften(f: &mut [f32], n: u32) {
    let was = f.to_vec();
    let n = n as usize;
    for y in 0..n {
        let rows = [(y + n - 1) % n * n, y * n, (y + 1) % n * n];
        for x in 0..n {
            let cols = [(x + n - 1) % n, x, (x + 1) % n];
            let mut sum = 0.0;
            for (row, a) in rows.iter().zip([1.0, 2.0, 1.0]) {
                for (col, b) in cols.iter().zip([1.0, 2.0, 1.0]) {
                    sum += a * b * was[row + col];
                }
            }
            f[y * n + x] = sum / 16.0;
        }
    }
}

fn soften_colour(c: &mut [Rgb], n: u32) {
    for k in 0..3 {
        let mut one: Field = c.iter().map(|c| c[k]).collect();
        soften(&mut one, n);
        c.iter_mut().zip(one).for_each(|(c, v)| c[k] = v);
    }
}

/// Where one layer draws: its size and its random numbers. Every use of them
/// has a number of its own, so nothing depends on what was drawn before it.
struct Brush {
    n: u32,
    seed: u64,
    /// The first variant's, for any after it: the two agree along the edges.
    first: Option<u64>,
    /// How deep a strip along the edges they agree in, in units.
    reach: f32,
}

impl Brush {
    /// Units to a pixel.
    fn unit(&self) -> f32 {
        DESIGN_SIZE / self.n as f32
    }

    fn len(&self) -> usize {
        (self.n * self.n) as usize
    }

    /// A pixel's middle, in units.
    fn at(&self, i: usize) -> (f32, f32) {
        let (x, y) = (i as u32 % self.n, i as u32 / self.n);
        (
            (x as f32 + 0.5) * self.unit(),
            (y as f32 + 0.5) * self.unit(),
        )
    }

    /// The numbers of use `what`, with the margin in pixels of a tile `n` wide.
    fn rng(&self, what: u32, n: u32) -> Rng {
        let mut rng = Rng::new(variant_seed(self.seed, what));
        if let Some(first) = self.first {
            rng.follow(variant_seed(first, what));
        }
        rng.margin = (self.reach * n as f32 / DESIGN_SIZE).ceil() as u32;
        rng
    }

    /// Fractal noise, with octaves added until its finest cells are 4 pixels.
    fn noise(&self, what: u32, cells: [u32; 2], shape: impl Fn(f32) -> f32 + Sync) -> Field {
        smooth_fbm(
            &mut self.rng(what, self.n),
            self.n,
            cells,
            self.octaves(cells),
            shape,
        )
    }

    fn octaves(&self, cells: [u32; 2]) -> u32 {
        let finest = cells[0].max(cells[1]).max(1);
        (self.n / 4 / finest).max(2).ilog2() + 1
    }

    /// 1 inside, 0 outside, soft over a pixel and a half. `d` is how far in.
    fn soft(&self, d: f32) -> f32 {
        let half = 0.75 * self.unit();
        ease(-half, half, d)
    }

    fn cells(&self, what: u32, c: u32, wobble: f32) -> Vec<Near> {
        let grid = Grid::new(spread_points(&mut self.rng(what, TILE), TILE, c), c, c, 1.0);
        let bend = [what + 1, what + 2].map(|w| self.noise(w, [6, 6], |v| v));
        each(self.len(), |i| {
            let (x, y) = self.at(i);
            let by = |f: &Field| (2.0 * f[i] - 1.0) * wobble;
            grid.near((x + by(&bend[0]), y + by(&bend[1])))
        })
    }

    /// Whether each of `count` cells comes within the strip along the edges.
    fn on_edge(&self, id: &[u32], count: usize) -> Vec<bool> {
        let margin = (self.reach / self.unit()).ceil() as u32;
        let mut on = vec![false; count];
        for (i, id) in (0u32..).zip(id) {
            if from_edge(i, self.n) <= margin {
                on[*id as usize] = true;
            }
        }
        on
    }

    /// A value to a cell: this variant's own, the first's where one crosses
    /// the edge.
    fn per_cell<T: Copy>(
        &self,
        what: u32,
        id: &[u32],
        count: usize,
        value: impl Fn(&mut Rng) -> T,
    ) -> Vec<T> {
        let draw = |rng: &mut Rng| (0..count).map(|_| value(rng)).collect::<Vec<T>>();
        let (mut own, first) = self.rng(what, TILE).both(draw);
        if let Some(first) = first {
            let on = self.on_edge(id, count);
            for (k, on) in on.into_iter().enumerate() {
                if on {
                    own[k] = first[k];
                }
            }
        }
        own
    }

    /// Bricks, stones or boards: `inside` is how far each pixel is from its
    /// cell's gap, below 0 in the gap, and `round` how wide their shoulder is.
    fn cobbled(&self, id: Vec<u32>, inside: Field, round: f32, look: &Look) -> Surface {
        let count = id.iter().max().map_or(0, |m| *m as usize + 1);
        let tones = ramp_of(look.colors);
        let tone = self.per_cell(90, &id, count, |rng| tones[rng.below(tones.len())]);
        let jitter = look.jitter.unwrap_or(0.0) * JITTER;
        let factor = self.per_cell(91, &id, count, |rng| {
            1.0 + jitter * (2.0 * rng.next_f32() - 1.0)
        });
        let mortar = linear(rgb(look.mortar));
        let tall = 1.6 * look.relief.unwrap_or(RELIEF);
        let on: Field = inside.iter().map(|d| self.soft(*d)).collect();
        // Half its own colour, and half what is under it.
        let half: Field = id
            .iter()
            .zip(&on)
            .map(|(cell, on)| 0.5 * on * factor[*cell as usize])
            .collect();
        let colour = (0..self.len())
            .map(|i| {
                let own = times(tone[id[i] as usize], half[i]);
                [0, 1, 2].map(|k| mortar[k] * (1.0 - on[i]) + own[k])
            })
            .collect();
        Surface {
            colour,
            grain: Some(half),
            cover: vec![1.0; self.len()],
            rise: inside.iter().map(|d| tall * shoulder(*d, round)).collect(),
            parts: Some(Parts {
                gap: on.iter().map(|v| 1.0 - v).collect(),
                id,
                inside,
            }),
        }
    }

    /// Lay `items` over one another. `inside` says how far in from an item's
    /// outline a place along and across it is, and how high it stands there.
    fn laid(
        &self,
        items: &[Option<Item>],
        shade: impl Fn(&Item, f32, f32) -> f32,
        inside: impl Fn(&Item, f32, f32) -> (f32, f32),
    ) -> Surface {
        let mut s = Surface {
            colour: vec![[0.0; 3]; self.len()],
            grain: None,
            cover: vec![0.0; self.len()],
            rise: vec![0.0; self.len()],
            parts: None,
        };
        let mut id = vec![0; self.len()];
        let mut depth = vec![-1.0f32; self.len()];
        for (k, item) in (0u32..).zip(items) {
            let Some(item) = item else { continue };
            let tone = linear(item.colour);
            self.around(item.x, item.y, 0.8 * item.len + 1.0, |i, dx, dy| {
                let along = dx * item.along.0 + dy * item.along.1;
                let across = dy * item.along.0 - dx * item.along.1;
                let (d, high) = inside(item, along, across);
                let on = self.soft(d);
                if on <= 0.0 {
                    return;
                }
                let c = times(tone, shade(item, along, across));
                // The first thing on a pixel gives its colour whole, so a soft
                // edge doesn't mix in black.
                let mix = if s.cover[i] <= 0.0 { 1.0 } else { on };
                s.colour[i] = blend(s.colour[i], c, mix);
                s.rise[i] += (high - s.rise[i]) * on;
                s.cover[i] += (1.0 - s.cover[i]) * on;
                if on >= 0.5 {
                    (id[i], depth[i]) = (k, d);
                }
            });
        }
        s.parts = Some(Parts {
            gap: s.cover.iter().map(|c| 1.0 - c).collect(),
            id,
            inside: depth,
        });
        s
    }

    /// Call `f` with each pixel within `reach` units of a place, wrapping, and
    /// how far across and down from it the pixel is.
    fn around(&self, x: f32, y: f32, reach: f32, mut f: impl FnMut(usize, f32, f32)) {
        // Never more than the tile, or a thing would lie on itself.
        let reach = reach.min(DESIGN_SIZE / 2.0 - self.unit());
        let (n, u) = (self.n as i64, self.unit());
        let from = |v: f32| ((v - reach) / u).floor() as i64;
        let to = |v: f32| ((v + reach) / u).ceil() as i64;
        for py in from(y)..to(y) {
            for px in from(x)..to(x) {
                let i = py.rem_euclid(n) * n + px.rem_euclid(n);
                let (dx, dy) = ((px as f32 + 0.5) * u - x, (py as f32 + 0.5) * u - y);
                f(i as usize, dx, dy);
            }
        }
    }
}

/// What the layers made of cells have in common.
struct Look<'a> {
    colors: &'a [String],
    mortar: &'a str,
    relief: Option<f32>,
    jitter: Option<f32>,
}

/// How far in from the nearest side of its box a place is.
fn in_box(x: f32, y: f32, w: f32, h: f32) -> f32 {
    x.min(w - x).min(y).min(h - y)
}

/// Draw one layer over `canvas`, whose colour some of them take up.
fn surface(b: &Brush, l: &Layer, canvas: &Canvas) -> Surface {
    let plain = |color: &str, cover: Field, rise: Field| Surface {
        colour: vec![linear(rgb(color)); b.len()],
        grain: None,
        cover,
        rise,
        parts: None,
    };
    match l {
        Layer::Speckle { color, amount } => {
            let mut s = b.laid(
                &natural::grains(&mut b.rng(0, TILE), TILE, *amount, rgb(color)),
                |_, _, _| 1.0,
                |g, along, across| {
                    let r = (along.powi(2) + (across / g.fat).powi(2)).sqrt();
                    (0.5 * g.len - r, 0.12)
                },
            );
            s.parts = None;
            s
        }
        Layer::Cracks {
            color,
            cells,
            coverage,
            width,
            relief,
        } => {
            let near = b.cells(0, *cells, WOBBLE);
            let keep = b.noise(3, [2, 2], |v| v);
            let width = width.unwrap_or(0.8);
            let deep = 1.6 * relief.unwrap_or(RELIEF);
            let half: Field = keep
                .iter()
                // A crack thins to nothing where it ends.
                .map(|k| {
                    0.5 * width
                        * if *coverage <= 0.0 {
                            1.0
                        } else {
                            ease(*coverage, *coverage + 0.08, *k)
                        }
                })
                .collect();
            let inside: Field = near
                .iter()
                .zip(&half)
                .map(|(c, half)| {
                    if *half > 0.0 {
                        half - 0.5 * (c.second - c.first)
                    } else {
                        -1.0
                    }
                })
                .collect();
            let cover: Field = inside.iter().map(|d| b.soft(*d)).collect();
            let mut s = plain(
                color,
                cover.clone(),
                inside
                    .iter()
                    .map(|d| -deep * (d / (0.5 * width)).clamp(0.0, 1.0).sqrt())
                    .collect(),
            );
            s.parts = Some(Parts {
                gap: cover,
                id: near.iter().map(|c| c.id).collect(),
                inside: inside.iter().map(|d| -d).collect(),
            });
            s
        }
        Layer::Blotches {
            color,
            cells,
            threshold,
            relief,
        } => {
            let c = (*cells).max(4);
            let f = b.noise(0, [c, c], |v| v);
            let tall = 1.2 * relief.unwrap_or(0.0);
            plain(
                color,
                f.iter()
                    .map(|v| ease(threshold - 0.02, threshold + 0.02, *v))
                    .collect(),
                f.iter()
                    .map(|v| tall * shoulder(v - threshold, 0.15))
                    .collect(),
            )
        }
        Layer::Bricks {
            w,
            h,
            gap,
            offset,
            colors,
            mortar,
            relief,
            jitter,
        } => {
            let cols = count_for(TILE, *w);
            let mut rows = count_for(TILE, *h);
            if *offset && rows % 2 == 1 && rows > 1 {
                rows -= 1;
            }
            let (bw, bh) = (DESIGN_SIZE / cols as f32, DESIGN_SIZE / rows as f32);
            let (id, inside) = (0..b.len())
                .map(|i| {
                    let (x, y) = b.at(i);
                    let row = ((y / bh) as u32).min(rows - 1);
                    let shift = if *offset && row % 2 == 1 {
                        bw / 2.0
                    } else {
                        0.0
                    };
                    let x = (x + shift) % DESIGN_SIZE;
                    let col = ((x / bw) as u32).min(cols - 1);
                    let d = in_box(x - col as f32 * bw, y - row as f32 * bh, bw, bh);
                    (row * cols + col, d - gap / 2.0)
                })
                .unzip();
            let look = Look {
                colors,
                mortar,
                relief: *relief,
                jitter: *jitter,
            };
            b.cobbled(id, inside, 0.8, &look)
        }
        Layer::Stripes {
            axis,
            pos,
            width,
            dash,
            color,
            wear,
        } => {
            let worn = b.noise(0, [16, 16], |v| v);
            let wear = wear.unwrap_or(0.0);
            let cover = (0..b.len())
                .map(|i| {
                    let (x, y) = b.at(i);
                    let (along, across) = if *axis == Axis::X { (x, y) } else { (y, x) };
                    let mut d = (across - pos).min(pos + width - across);
                    if let Some([on, off]) = dash {
                        let period = DESIGN_SIZE / count_for(TILE, on + off) as f32;
                        let long = period * on / (on + off);
                        let at = along % period;
                        d = d.min(if at < long {
                            at.min(long - at)
                        } else {
                            long - at
                        });
                    }
                    b.soft(d)
                        * if wear > 0.0 {
                            ease(wear - 0.05, wear + 0.05, worn[i])
                        } else {
                            1.0
                        }
                })
                .collect();
            plain(color, cover, vec![0.0; b.len()])
        }
        Layer::Waves {
            color,
            freq,
            threshold,
        } => {
            let phase = b.noise(0, [4, 4], |v| v);
            let wave: Field = (0..b.len())
                .map(|i| {
                    let turns = b.at(i).1 * *freq as f32 / DESIGN_SIZE + phase[i];
                    (turns * std::f32::consts::TAU).sin()
                })
                .collect();
            plain(
                color,
                wave.iter()
                    .map(|s| ease(threshold - 0.12, threshold + 0.12, *s))
                    .collect(),
                wave.iter().map(|s| 0.35 * (0.5 + 0.5 * s)).collect(),
            )
        }
        Layer::Grid { step, width, color } => {
            let count = count_for(TILE, *step);
            let cell = DESIGN_SIZE / count as f32;
            let half = width.unwrap_or(1.0) / 2.0;
            let (id, inside): (Vec<u32>, Field) = (0..b.len())
                .map(|i| {
                    let (x, y) = b.at(i);
                    let place = |v: f32| ((v / cell) as u32).min(count - 1);
                    let (col, row) = (place(x), place(y));
                    let d = in_box(x - col as f32 * cell, y - row as f32 * cell, cell, cell);
                    (row * count + col, d - half)
                })
                .unzip();
            let line: Field = inside.iter().map(|d| b.soft(-d)).collect();
            let mut s = plain(
                color,
                line.clone(),
                inside
                    .iter()
                    .map(|d| -0.3 * (1.0 - shoulder(d + half, half)))
                    .collect(),
            );
            s.parts = Some(Parts {
                gap: line,
                id,
                inside,
            });
            s
        }
        Layer::Planks {
            axis,
            w,
            len,
            gap,
            colors,
            seam,
            grain,
            relief,
            jitter,
        } => {
            let rows = count_for(TILE, *w);
            let segs = count_for(TILE, *len);
            let (wide, long) = (DESIGN_SIZE / rows as f32, DESIGN_SIZE / segs as f32);
            // The first variant's ends in every one, so that the boards across
            // the edge are the same boards.
            let ends = |rng: &mut Rng| {
                (0..rows)
                    .map(|_| rng.next_f32() * DESIGN_SIZE)
                    .collect::<Vec<_>>()
            };
            let (own, first) = b.rng(0, TILE).both(ends);
            let shift = first.unwrap_or(own);
            let (id, inside): (Vec<u32>, Field) = (0..b.len())
                .map(|i| {
                    let (x, y) = b.at(i);
                    let (along, across) = if *axis == Axis::X { (x, y) } else { (y, x) };
                    let row = ((across / wide) as u32).min(rows - 1);
                    let along = (along + shift[row as usize]) % DESIGN_SIZE;
                    let seg = ((along / long) as u32).min(segs - 1);
                    let d = in_box(
                        along - seg as f32 * long,
                        across - row as f32 * wide,
                        long,
                        wide,
                    );
                    (row * segs + seg, d - gap / 2.0)
                })
                .unzip();
            let grain = grain.unwrap_or(0.0);
            let look = Look {
                colors,
                mortar: seam,
                relief: *relief,
                jitter: *jitter,
            };
            let mut s = b.cobbled(id, inside, 0.6, &look);
            if grain > 0.0 {
                let cells = if *axis == Axis::X { [2, 24] } else { [24, 2] };
                // The first variant's in all of them, since a board takes its
                // piece from anywhere in it.
                let whole = Brush {
                    seed: b.first.unwrap_or(b.seed),
                    first: None,
                    ..*b
                };
                let streaks = whole.noise(1, cells, |v| v);
                let parts = s.parts.as_ref().expect("cobbled gives parts");
                for i in 0..b.len() {
                    // Each board takes its own piece of the one field.
                    let (n, k) = (b.n as usize, parts.id[i] as usize * 37 % TILE as usize);
                    let by = k * n / TILE as usize;
                    let (x, y) = (i % n, i / n);
                    let from = match axis {
                        Axis::X => (y + by) % n * n + x,
                        Axis::Y => y * n + (x + by) % n,
                    };
                    let v = streaks[from] * (1.0 - parts.gap[i]);
                    let by = 1.0 - 0.45 * grain * v;
                    s.colour[i] = times(s.colour[i], by);
                    s.grain.iter_mut().for_each(|g| g[i] *= by);
                    s.rise[i] -= 0.25 * grain * v;
                }
            }
            s
        }
        Layer::Stones {
            cells,
            gap,
            colors,
            mortar,
            relief,
            jitter,
        } => {
            let near = b.cells(0, *cells, WOBBLE);
            // Never closed up, as in the pixel style, but as fine a line as it likes.
            let gap = gap.max(0.2);
            let inside = near
                .iter()
                .map(|c| 0.5 * (c.second - c.first - gap))
                .collect();
            let id = near.iter().map(|c| c.id).collect();
            let look = Look {
                colors,
                mortar,
                relief: *relief,
                jitter: *jitter,
            };
            b.cobbled(id, inside, 0.3 * DESIGN_SIZE / *cells as f32, &look)
        }
        Layer::Hex {
            size,
            gap,
            colors,
            mortar,
            relief,
            jitter,
        } => {
            let c = count_for(TILE, *size);
            // Rows alternate their offset, so an even count wraps.
            let r = count_for(TILE, size * 0.866).max(2).next_multiple_of(2);
            let points = (0..r)
                .flat_map(|j| {
                    (0..c).map(move |i| {
                        let off = if j % 2 == 1 { 0.75 } else { 0.25 };
                        (
                            (i as f32 + off) * DESIGN_SIZE / c as f32,
                            (j as f32 + 0.5) * DESIGN_SIZE / r as f32,
                        )
                    })
                })
                .collect();
            // Down is stretched, so that the hexagons are true ones.
            let grid = Grid::new(points, c, r, 0.866 * r as f32 / c as f32);
            let near: Vec<Near> = (0..b.len()).map(|i| grid.near(b.at(i))).collect();
            let inside = near
                .iter()
                .map(|c| 0.5 * (c.second - c.first - gap))
                .collect();
            let id = near.iter().map(|c| c.id).collect();
            let look = Look {
                colors,
                mortar,
                relief: *relief,
                jitter: *jitter,
            };
            b.cobbled(id, inside, 0.8, &look)
        }
        Layer::Herringbone {
            w,
            gap,
            colors,
            mortar,
            relief,
            jitter,
        } => {
            let units = 4 * i64::from(count_for(TILE, w * 4.0));
            let s = DESIGN_SIZE / units as f32;
            let (id, inside) = (0..b.len())
                .map(|i| {
                    let (x, y) = b.at(i);
                    let (x, y) = (x / s, y / s);
                    let ((ox, oy), upright) = herringbone_brick(x as i64, y as i64);
                    let (y0, w, h) = if upright {
                        (oy + 1, 1.0, 2.0)
                    } else {
                        (oy, 2.0, 1.0)
                    };
                    let d = in_box(x - ox as f32, y - y0 as f32, w, h) * s;
                    let id = (ox.rem_euclid(units) * units + oy.rem_euclid(units)) * 2;
                    (id as u32 + u32::from(upright), d - gap / 2.0)
                })
                .unzip();
            let look = Look {
                colors,
                mortar,
                relief: *relief,
                jitter: *jitter,
            };
            b.cobbled(id, inside, 0.8, &look)
        }
        Layer::Tufts {
            color,
            light,
            density,
            height,
        } => {
            let clumps = (density * 64.0).round() as usize;
            let tip = linear(rgb(light.as_deref().unwrap_or(color)));
            let root = linear(rgb(color));
            let blades = natural::tufts(&mut b.rng(0, TILE), TILE, clumps, *height);
            b.grass(&blades, 0.3, |f| blend(root, tip, f * f), 1.0)
        }
        Layer::Bevel { step, dark, .. } => {
            let cell = DESIGN_SIZE / count_for(TILE, *step) as f32;
            let inside: Field = (0..b.len())
                .map(|i| {
                    let (x, y) = b.at(i);
                    in_box(x % cell, y % cell, cell, cell)
                })
                .collect();
            // The light side is the light's to draw: only the seam is painted.
            plain(
                dark,
                inside.iter().map(|d| b.soft(0.3 - d)).collect(),
                inside.iter().map(|d| (d / 1.5).min(1.0)).collect(),
            )
        }
        Layer::Pebbles {
            cells,
            size,
            amount,
            colors,
            relief,
            jitter,
        } => {
            let stones = natural::items(&mut b.rng(0, TILE), TILE, *cells, *amount, *size, colors);
            let tall = 0.7 * relief.unwrap_or(RELIEF);
            let jitter = jitter.unwrap_or(0.0) * JITTER;
            b.laid(
                &stones,
                // Its own proportions vary with it, so they give its shade too.
                |s, _, _| 1.0 + jitter * (4.0 * (s.fat - 1.0)),
                |s, along, across| {
                    let (a, c) = (s.len / 2.0, s.len / 2.0 * s.fat);
                    let r = ((along / a).powi(2) + (across / c).powi(2)).sqrt();
                    (
                        (1.0 - r) * a.min(c),
                        tall * s.len * (1.0 - r * r).max(0.0).sqrt(),
                    )
                },
            )
        }
        Layer::Scatter {
            shape,
            colors,
            amount,
            size,
        } => {
            let squares = count_for(TILE, natural::pitch(*shape, *size));
            let things = natural::items(&mut b.rng(0, TILE), TILE, squares, *amount, *size, colors);
            let shape = *shape;
            let mut s = b.laid(
                &things,
                |s, along, across| {
                    // A leaf's rib, and a little darker towards one side.
                    let rib = if shape == ScatterShape::Leaf {
                        1.0 - 0.3 * b.soft(0.035 * s.len - across.abs())
                    } else {
                        1.0
                    };
                    rib * (1.0 - 0.25 * (across / s.len) + 0.1 * (along / s.len))
                },
                |s, along, across| {
                    let (half, end) = natural::half_width(shape, s.fat, along / s.len);
                    let d = (half * s.len - across.abs()).min(end * s.len);
                    (d, 0.25 + 0.35 * shoulder(d, 0.15 * s.len))
                },
            );
            s.parts = None;
            s
        }
        Layer::Blades {
            colors,
            density,
            height,
            lean,
        } => {
            let ramp = ramp_of(colors);
            let blades = natural::lawn(
                &mut b.rng(0, TILE),
                TILE,
                *density,
                *height,
                lean.unwrap_or(0.0),
            );
            let mut s = b.grass(&blades, 0.36, |f| on_ramp(&ramp, f), 1.5);
            // A full cover: what no blade reaches is the shade between them.
            for i in 0..b.len() {
                s.colour[i] = blend(ramp[0], s.colour[i], s.cover[i]);
                s.cover[i] = 1.0;
            }
            s
        }
        Layer::Expr {
            value,
            ramp,
            cover,
            height,
        } => {
            let light = canvas.lightness();
            let from = Inputs::smooth(&mut b.rng(0, b.n), b.n, light);
            // `validate` refuses a formula that can't be read.
            let drawn = |f: &str| expr::parse(f).map(|e| e.draw(&from)).ok();
            let ramp = ramp_of(ramp);
            let value = drawn(value).unwrap_or_else(|| vec![0.0; b.len()]);
            let mut colour: Vec<Rgb> = value.iter().map(|v| on_ramp(&ramp, *v)).collect();
            soften_colour(&mut colour, b.n);
            let all = |f: &Option<String>, or: f32| {
                let mut v = f
                    .as_deref()
                    .and_then(drawn)
                    .unwrap_or_else(|| vec![or; b.len()]);
                soften(&mut v, b.n);
                v
            };
            let cover = all(cover, 1.0);
            let high = all(height, 0.0);
            let rise = high.iter().zip(&cover).map(|(h, c)| 1.6 * h * c).collect();
            Surface {
                colour,
                grain: None,
                cover,
                rise,
                parts: None,
            }
        }
    }
}

impl Surface {
    /// Bend it: each pixel is taken from up to `4 × amount` units away.
    fn warp(&mut self, b: &Brush, amount: f32) {
        let far = 4.0 * amount / b.unit();
        let [dx, dy] = [95, 96].map(|w| b.noise(w, [4, 4], |v| v));
        let from: Vec<(f32, f32)> = (0..b.len())
            .map(|i| {
                let (x, y) = (i % b.n as usize, i / b.n as usize);
                let by = |v: f32| (v * 2.0 - 1.0) * far;
                (x as f32 + by(dx[i]), y as f32 + by(dy[i]))
            })
            .collect();
        let n = b.n as i64;
        let taken = |f: &Field| -> Field {
            let at = |x: i64, y: i64| f[(y.rem_euclid(n) * n + x.rem_euclid(n)) as usize];
            from.iter()
                .map(|(x, y)| {
                    let (x0, y0) = (x.floor(), y.floor());
                    let (fx, fy) = (x - x0, y - y0);
                    let (x0, y0) = (x0 as i64, y0 as i64);
                    let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1, y0) * fx;
                    let low = at(x0, y0 + 1) * (1.0 - fx) + at(x0 + 1, y0 + 1) * fx;
                    top * (1.0 - fy) + low * fy
                })
                .collect()
        };
        self.cover = taken(&self.cover);
        self.grain = self.grain.as_ref().map(taken);
        self.rise = taken(&self.rise);
        for k in 0..3 {
            let one = taken(&self.colour.iter().map(|c| c[k]).collect());
            self.colour.iter_mut().zip(one).for_each(|(c, v)| c[k] = v);
        }
        if let Some(p) = &mut self.parts {
            p.gap = taken(&p.gap);
            p.inside = taken(&p.inside);
            p.id = from
                .iter()
                .map(|(x, y)| {
                    let (x, y) = (x.round() as i64, y.round() as i64);
                    p.id[(y.rem_euclid(n) * n + x.rem_euclid(n)) as usize]
                })
                .collect();
        }
    }
}

impl Brush {
    /// Blades of grass, the one whose highest part shows in front. `colour` is
    /// asked for a place up the blade, 0 to 1; `wide` is half its width.
    fn grass(
        &self,
        blades: &[natural::Blade],
        wide: f32,
        colour: impl Fn(f32) -> Rgb,
        tall: f32,
    ) -> Surface {
        let mut up = vec![0.0f32; self.len()];
        let mut s = Surface {
            colour: vec![colour(0.0); self.len()],
            grain: None,
            cover: vec![0.0; self.len()],
            rise: vec![0.0; self.len()],
            parts: None,
        };
        for blade in blades {
            let (x, y) = (blade.x, blade.root - blade.height / 2.0);
            let reach = (blade.height / 2.0).max(blade.bend.abs() + wide) + 1.0;
            self.around(x, y, reach, |i, dx, dy| {
                let above = blade.height / 2.0 - dy;
                let f = above / blade.height;
                if !(0.0..=1.0).contains(&f) || above <= up[i] {
                    return;
                }
                let middle = blade.bend * f * (std::f32::consts::FRAC_PI_2 * f).sin();
                let half = wide * (1.0 - f * f) + 0.06;
                let d = half - (dx - middle).abs();
                if d > 0.0 {
                    up[i] = above;
                    s.cover[i] = 1.0;
                    // Lighter along its middle, as a folded blade is.
                    s.colour[i] = times(colour(f), 0.85 + 0.15 * (d / half));
                    s.rise[i] = tall * (0.3 + 0.7 * f) * (0.6 + 0.4 * d / half);
                }
            });
        }
        soften_colour(&mut s.colour, self.n);
        soften(&mut s.cover, self.n);
        soften(&mut s.rise, self.n);
        s
    }
}

/// The base: its colours and its small height.
fn base(b: &Brush, l: &BaseLayer) -> Canvas {
    let c = l.cells.unwrap_or(4);
    let cells = match l.stretch {
        Some(s) if s.axis == Axis::X => [c, c * s.by],
        Some(s) => [c * s.by, c],
        None => [c, c],
    };
    // Those it asks for, and as many more as the size has room for; one or two
    // are a plain look that more would take away.
    let octaves = match l.octaves.unwrap_or(3) {
        few @ (1 | 2) => few,
        most => most.max(b.octaves(cells)),
    };
    // All of it in one draw, evening out too, so that variants join last.
    let field = field(&mut b.rng(0, b.n), b.n, |rng| {
        let mut noise = |shape: fn(f32) -> f32| smooth_fbm(rng, b.n, cells, octaves, shape);
        let mut field = match l.noise.unwrap_or(BaseNoise::Soft) {
            BaseNoise::Soft => noise(|v| v),
            BaseNoise::Ridged => noise(ridge),
            // Rounded where the pixel style's has a crease as sharp as a cut.
            BaseNoise::Billow => noise(|v| ((2.0 * v - 1.0).powi(2) + 0.02).powf(0.25)),
            BaseNoise::Cellular => {
                let mut f = lumps(rng, b.n, cells);
                let fine = smooth_fbm(rng, b.n, cells.map(|c| c * 2), octaves, |v| v);
                f.iter_mut().zip(fine).for_each(|(v, g)| *v += 0.35 * g);
                normalize(&mut f);
                f
            }
        };
        if let Some(even) = l.even.filter(|e| *e > 0.0) {
            let broad = blur(&field, b.n, b.n / 4);
            field
                .iter_mut()
                .zip(broad)
                .for_each(|(v, b)| *v -= even * b);
            normalize(&mut field);
        }
        field
    });
    let ramp = ramp_of(&l.ramp);
    let rise = l.relief.unwrap_or(RELIEF);
    Canvas {
        n: b.n,
        colour: field.iter().map(|v| on_ramp(&ramp, *v)).collect(),
        height: field.iter().map(|v| rise * v).collect(),
        roughness: vec![l.roughness.unwrap_or(0.8); b.len()],
        metalness: vec![l.metalness.unwrap_or(0.0); b.len()],
        glow: vec![[0.0; 3]; b.len()],
    }
}

/// A drawn layer's parts, and where its own mask let it through.
struct Area {
    parts: Parts,
    shown: Option<Field>,
}

impl Canvas {
    /// How light each pixel looks, 0 to 1, for a formula's `under()`.
    fn lightness(&self) -> Field {
        self.colour
            .iter()
            .map(|c| {
                let [r, g, b] = c.map(|v| (255.0 * srgb(v)).round() as u8);
                lightness([r, g, b, 255])
            })
            .collect()
    }

    /// Mix a layer in: where it covers, as far as its opacity and mask let it.
    fn lay(&mut self, s: &Surface, entry: &LayerEntry, shown: Option<&Field>) {
        let mix = &entry.mix;
        let opacity = mix.opacity.unwrap_or(1.0);
        let how = mix.blend.unwrap_or(Blend::Normal);
        let (all, gap) = (mix.material, mix.gap_material.unwrap_or_default());
        // The mortar is another material than the bricks.
        let mortar = s.parts.as_ref().filter(|_| mortared(&entry.layer));
        for i in 0..self.colour.len() {
            let let_in = opacity * shown.map_or(1.0, |s| s[i]);
            self.height[i] += let_in * s.rise[i];
            let t = let_in * s.cover[i];
            if t <= 0.0 {
                continue;
            }
            let under = self.colour[i];
            let grain = s.grain.as_ref().map_or(0.0, |g| g[i]);
            let own = [0, 1, 2].map(|k| s.colour[i][k] + grain * under[k]);
            let over = [0, 1, 2].map(|k| {
                let (a, b) = (under[k], own[k]);
                match how {
                    Blend::Normal => b,
                    Blend::Multiply => a * b,
                    Blend::Screen => 1.0 - (1.0 - a) * (1.0 - b),
                    Blend::Overlay if a < 0.2 => 2.5 * a * b,
                    Blend::Overlay => 1.0 - 2.0 * (1.0 - a) * (1.0 - b),
                    Blend::Add => (a + b).min(1.0),
                }
            });
            self.colour[i] = blend(under, over, t);
            let between = mortar.map_or(0.0, |p| p.gap[i]);
            let part = |own: Option<f32>, gap: Option<f32>, under: f32| {
                own.unwrap_or(under) * (1.0 - between) + gap.unwrap_or(under) * between
            };
            let (r, m) = (self.roughness[i], self.metalness[i]);
            self.roughness[i] += (part(all.roughness, gap.roughness, r) - r) * t;
            self.metalness[i] += (part(all.metalness, gap.metalness, m) - m) * t;
            let glow = part(all.glow, gap.glow, 0.0);
            self.glow[i] = blend(self.glow[i], times(own, glow), t);
        }
    }
}

/// How far a mask lets each pixel through, 0 to 1.
fn strength(mask: &Mask, b: &Brush, canvas: &Canvas, areas: &[Option<Area>]) -> Field {
    let area = mask.of().and_then(|of| areas.get(of)?.as_ref());
    let within = |a: &Area, v: &dyn Fn(usize) -> f32| -> Field {
        (0..b.len())
            .map(|i| v(i) * a.shown.as_ref().map_or(1.0, |s| s[i]))
            .collect()
    };
    let mut out = match (mask, area) {
        (Mask::Gaps { .. }, Some(a)) => within(a, &|i| a.parts.gap[i]),
        (Mask::Cells { share, .. }, Some(a)) => {
            let id = &a.parts.id;
            let count = id.iter().max().map_or(0, |m| *m as usize + 1);
            // From the cell's own number, so raising the share only adds.
            let lot = b.per_cell(97, id, count, |rng| rng.next_f32());
            let share = share.unwrap_or(1.0);
            within(a, &|i| {
                if lot[id[i] as usize] < share {
                    1.0 - a.parts.gap[i]
                } else {
                    0.0
                }
            })
        }
        (Mask::Edges { width, .. }, Some(a)) => {
            let width = width.unwrap_or(DEFAULT_EDGE);
            within(a, &|i| {
                let near = 1.0 - ease(0.6 * width, 1.4 * width, a.parts.inside[i]);
                near * (1.0 - a.parts.gap[i])
            })
        }
        (
            Mask::Noise {
                cells, above, soft, ..
            },
            _,
        ) => {
            let soft = soft.unwrap_or(0.0).max(0.04);
            let f = b.noise(98, [*cells, *cells], |v| v);
            f.iter().map(|v| ease(*above, above + soft, *v)).collect()
        }
        (Mask::Expr { value, .. }, _) => {
            let from = Inputs::smooth(&mut b.rng(99, b.n), b.n, canvas.lightness());
            let mut f = match expr::parse(value) {
                Ok(e) => e.draw(&from),
                Err(_) => vec![0.0; b.len()],
            };
            soften(&mut f, b.n);
            f
        }
        (_, None) => vec![0.0; b.len()],
    };
    if mask.inverted() {
        out.iter_mut().for_each(|v| *v = 1.0 - *v);
    }
    out
}

/// Draw `r` at `n` pixels from `seed`. `first` is the first variant's seed, for
/// any variant after it.
pub fn draw(r: &TextureRecipe, n: u32, seed: u64, first: Option<u64>) -> Canvas {
    let brush = |k: u32, reach: f32| {
        let own = |seed: u64| variant_seed(seed, LAYER_SEEDS + k);
        Brush {
            n,
            seed: own(seed),
            first: first.map(own),
            reach,
        }
    };
    let mut canvas = base(&brush(0, 0.0), &r.base);
    let mut areas: Vec<Option<Area>> = Vec::with_capacity(r.layers.len());
    for (k, entry) in (1u32..).zip(&r.layers) {
        let mix = &entry.mix;
        let warp = mix.warp.unwrap_or(0.0);
        // A warp, and the wobble of a crack, bring to the edge what lies this
        // far in; one more for the slope there.
        let b = brush(k, 4.0 * warp + WOBBLE + 1.0);
        let mut s = surface(&b, &entry.layer, &canvas);
        if warp > 0.0 {
            s.warp(&b, warp);
        }
        let shown = mix.mask.as_ref().map(|m| strength(m, &b, &canvas, &areas));
        canvas.lay(&s, entry, shown.as_ref());
        areas.push(s.parts.map(|parts| Area { parts, shown }));
    }
    if let Some(face) = &r.wall_face {
        for i in 0..canvas.colour.len() {
            if (i as u32 / n) as f32 * DESIGN_SIZE / n as f32 >= DESIGN_SIZE - face.height {
                canvas.colour[i] = times(canvas.colour[i], face.shade.powf(2.2));
            }
        }
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::super::maps::{render_smooth, Map, Material, SMOOTH_SIZES};
    use super::super::noise::variant_seed;
    use super::super::presets::{preset, preset_names};
    use super::super::recipe::TextureRecipe;
    use serde_json::{json, Value};

    fn read(recipe: Value) -> TextureRecipe {
        serde_json::from_value(recipe).unwrap()
    }

    fn drawn(recipe: &TextureRecipe, n: u32, seed: u64) -> Material {
        render_smooth(recipe, n, seed, 1, true).unwrap().remove(0)
    }

    /// Each layer, alone and mixed in every way there is.
    fn layers() -> Vec<(String, TextureRecipe)> {
        let c = ["#8a5a34", "#7c5030"];
        let plain = [
            json!({ "type": "speckle", "color": "#e0d0a0", "amount": 0.2 }),
            json!({ "type": "cracks", "color": "#e0d0a0", "cells": 4, "coverage": 0.2, "relief": 1 }),
            json!({ "type": "blotches", "color": "#e0d0a0", "cells": 5, "threshold": 0.5, "relief": 1 }),
            json!({ "type": "bricks", "w": 10, "h": 5, "gap": 1, "offset": true, "colors": c, "mortar": "#e0d0a0", "relief": 1, "jitter": 1 }),
            json!({ "type": "stripes", "axis": "x", "pos": 9, "width": 4, "dash": [5, 3], "color": "#e0d0a0", "wear": 0.4 }),
            json!({ "type": "waves", "color": "#e0d0a0", "freq": 3, "threshold": 0.5 }),
            json!({ "type": "grid", "step": 7, "width": 2, "color": "#e0d0a0" }),
            json!({ "type": "bevel", "step": 9, "light": "#ffffff", "dark": "#101010" }),
            json!({ "type": "planks", "axis": "y", "w": 5, "len": 20, "gap": 1, "colors": c, "seam": "#e0d0a0", "grain": 1, "relief": 1, "jitter": 1 }),
            json!({ "type": "stones", "cells": 5, "gap": 1, "colors": c, "mortar": "#e0d0a0", "relief": 1, "jitter": 1 }),
            json!({ "type": "hex", "size": 9, "gap": 1, "colors": c, "mortar": "#e0d0a0", "relief": 1, "jitter": 1 }),
            json!({ "type": "herringbone", "w": 3, "gap": 1, "colors": c, "mortar": "#e0d0a0", "relief": 1, "jitter": 1 }),
            json!({ "type": "tufts", "color": "#e0d0a0", "density": 0.2, "height": 4 }),
            json!({ "type": "pebbles", "cells": 6, "size": 4, "amount": 0.8, "colors": c, "relief": 1, "jitter": 1 }),
            json!({ "type": "scatter", "shape": "leaf", "colors": c, "amount": 0.8, "size": 5 }),
            json!({ "type": "scatter", "shape": "twig", "colors": c, "amount": 0.8, "size": 6 }),
            json!({ "type": "blades", "colors": c, "density": 0.5, "height": 5, "lean": 0.5 }),
            json!({ "type": "expr", "ramp": c, "value": "cell(5)", "cover": "cell_edge(5) > 0.2", "height": "noise(6)" }),
        ];
        let base = json!({ "ramp": ["#202020", "#605040"], "noise": "billow" });
        let mut all = vec![];
        for l in plain {
            let name = l["type"].as_str().unwrap().to_string();
            all.push((name.clone(), json!({ "base": base, "layers": [l] })));
            let mut mixed = l.clone();
            mixed["warp"] = 0.7.into();
            mixed["opacity"] = 0.8.into();
            mixed["mask"] = json!({ "in": "noise", "cells": 4, "above": 0.3 });
            all.push((
                format!("{name}, mixed"),
                json!({ "base": base, "layers": [mixed] }),
            ));
        }
        let over = |mask: Value| {
            json!({ "base": base, "layers": [
                { "type": "stones", "cells": 5, "gap": 1.5, "colors": c, "mortar": "#e0d0a0" },
                { "type": "speckle", "color": "#ff2000", "amount": 0.5, "mask": mask }
            ] })
        };
        for mask in [
            json!({ "in": "gaps", "of": 0 }),
            json!({ "in": "cells", "of": 0, "share": 0.5 }),
            json!({ "in": "edges", "of": 0, "width": 2, "invert": true }),
            json!({ "in": "expr", "value": "noise(5) > 0.5" }),
        ] {
            all.push((format!("{mask}"), over(mask)));
        }
        all.into_iter().map(|(name, r)| (name, read(r))).collect()
    }

    type Value3 = [f32; 3];

    /// Everything a pixel has, each part 0 to 1.
    fn parts(m: &Material) -> Vec<Vec<Value3>> {
        let picture = |map| {
            let p = m.picture(map);
            p.pixels()
                .map(|p| p.0.map(|v| f32::from(v) / 255.0))
                .collect()
        };
        let colour = m.colour.pixels().map(|p| p.0.map(|v| f32::from(v) / 255.0));
        let mut all: Vec<Vec<Value3>> = vec![colour.collect()];
        all.extend(Map::ALL.map(picture));
        all
    }

    /// The mean step from `a`'s last line to `b`'s first, and the biggest mean
    /// step between two lines inside `a`, across and then down.
    fn steps(a: &[Value3], b: &[Value3], n: usize) -> [(f32, f32); 2] {
        let step = |p: Value3, q: Value3| (0..3).map(|k| (p[k] - q[k]).abs()).sum::<f32>();
        [true, false].map(|across| {
            let at = |line: usize, k: usize| match across {
                true => k * n + line,
                false => line * n + k,
            };
            let mean = |f: &dyn Fn(usize) -> f32| (0..n).map(f).sum::<f32>() / n as f32;
            let seam = mean(&|k| step(a[at(n - 1, k)], b[at(0, k)]));
            let inside = (0..n - 1)
                .map(|line| mean(&|k| step(a[at(line, k)], a[at(line + 1, k)])))
                .fold(0.0, f32::max);
            (seam, inside)
        })
    }

    /// How far the steepest seam between `a` and `b` is over the steepest step
    /// inside them, and in which part.
    fn worst_seam(a: &Material, b: &Material) -> (f32, usize) {
        let mut worst = (0.0, 0);
        for (k, (a_part, b_part)) in parts(a).iter().zip(&parts(b)).enumerate() {
            for (seam, inside) in steps(a_part, b_part, a.n as usize) {
                let over = seam / (inside + 0.01);
                if over > worst.0 {
                    worst = (over, k);
                }
            }
        }
        worst
    }

    /// Bricks end at the edge, so the steepest step may well be there.
    const SEAM: f32 = 1.25;

    #[test]
    fn every_layer_and_every_map_tiles() {
        for (name, r) in layers() {
            for n in [128, 256] {
                let m = drawn(&r, n, 3);
                let (over, part) = worst_seam(&m, &m);
                assert!(over < SEAM, "{name} at {n}, part {part}: {over}");
            }
        }
    }

    /// The first variant's edge is every variant's, pixel for pixel, in all
    /// that a pixel has of its own.
    fn assert_one_edge(name: &str, all: &[Material]) {
        let n = all[0].n;
        let own = |m: &Material, i: usize| {
            let (rough, metal) = m.finish(i);
            let [r, g, b] = m.albedo(i);
            let [er, eg, eb] = m.glow(i);
            [r, g, b, rough, metal, m.high(i), er, eg, eb]
        };
        for (k, other) in all.iter().enumerate().skip(1) {
            for i in (0..n * n).filter(|i| super::from_edge(*i, n) == 0) {
                let (a, b) = (own(&all[0], i as usize), own(other, i as usize));
                let same = a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 0.004);
                assert!(same, "{name}, variant {k} at {i}: {a:?} {b:?}");
            }
        }
    }

    #[test]
    fn any_two_variants_join_and_differ() {
        for (name, r) in layers() {
            let all = render_smooth(&r, 128, 5, 3, true).unwrap();
            assert_ne!(all[1].colour, all[2].colour, "{name}");
            assert_one_edge(&name, &all);
            for (a, b) in [(0, 1), (1, 2), (2, 1)] {
                let (over, part) = worst_seam(&all[a], &all[b]);
                assert!(over < 1.4, "{name}, {a} beside {b}, part {part}: {over}");
            }
        }
    }

    /// What the test above would say of two textures that don't join.
    #[test]
    fn two_textures_that_are_not_variants_do_not_join() {
        let r = read(preset("cobbles").unwrap());
        let (over, _) = worst_seam(&drawn(&r, 128, 5), &drawn(&r, 128, 6));
        assert!(over > 1.6, "{over}");
    }

    #[test]
    fn every_preset_draws_and_its_first_variant_is_it_alone() {
        for name in preset_names() {
            let r = read(preset(name).unwrap());
            let both = render_smooth(&r, 128, 7, 2, false).unwrap();
            assert_eq!(both[0].colour, drawn(&r, 128, 7).unlit(), "{name}");
            assert_one_edge(name, &both);
        }
    }

    /// A recipe is one material whatever its size.
    #[test]
    fn it_has_the_same_colours_at_every_size() {
        for name in [
            "bark",
            "cobbles",
            "grass",
            "rusty metal",
            "sand",
            "lava crust",
        ] {
            let r = read(preset(name).unwrap());
            let mean = |n: u32| -> [f64; 3] {
                let img = drawn(&r, n, 7).unlit();
                [0, 1, 2]
                    .map(|k| img.pixels().map(|p| f64::from(p[k])).sum::<f64>() / f64::from(n * n))
            };
            let (small, large) = (mean(256), mean(1024));
            for k in 0..3 {
                let off = (small[k] - large[k]).abs();
                assert!(off < 2.0, "{name}: {small:?} {large:?}");
            }
        }
    }

    #[test]
    fn a_change_to_one_layer_leaves_the_others_alone() {
        let with = |amount: f32| {
            read(
                json!({ "base": { "ramp": ["#202020", "#605040"] }, "layers": [
                { "type": "speckle", "color": "#ff0000", "amount": amount },
                { "type": "stones", "cells": 5, "gap": 1, "colors": ["#808080"], "mortar": "#101010" }
            ] }),
            )
        };
        let stones = |amount| drawn(&with(amount), 128, 3).picture(Map::Roughness);
        assert_eq!(stones(0.0), stones(0.4));
        let height = |amount: f32| {
            let r = with(amount);
            super::draw(&r, 128, variant_seed(3, 0), None).height
        };
        let (none, some) = (height(0.0), height(0.4));
        let same = none.iter().zip(&some).filter(|(a, b)| a == b).count();
        assert!(same > none.len() / 3, "{same} of {}", none.len());
    }

    #[test]
    fn it_draws_only_at_its_own_sizes() {
        let r = read(preset("sand").unwrap());
        for n in [64, 200, 2048] {
            assert!(render_smooth(&r, n, 1, 1, true).is_err(), "{n}");
        }
        assert_eq!(SMOOTH_SIZES, [128, 256, 512, 1024]);
    }
}
