//! Noise that wraps at the tile edge, and the seeded generator behind it.
//!
//! Every field here is periodic over the tile: the lattice has a whole number
//! of cells across it, and distances are measured on a torus. That is what
//! makes a texture tile by construction rather than by repair — the seam pass
//! the image model needs exists because its output does not.

use super::join;

/// SplitMix64: small, fast, and the same sequence on every platform, so a
/// recipe and a seed always give the same pixels.
///
/// A variant's also follows the first variant's numbers, for what the two
/// must agree on ([`Rng::both`]).
pub struct Rng {
    state: u64,
    first: Option<u64>,
    /// How far in from the edges the two agree beyond the edge itself, in
    /// pixels: a warp moves what lies there onto the edge.
    pub margin: u32,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng {
            state: seed,
            first: None,
            margin: 0,
        }
    }

    pub fn state(&self) -> u64 {
        self.state
    }

    /// Follow the first variant's numbers from where it was at `state`.
    pub fn follow(&mut self, state: u64) {
        self.first = Some(state);
    }

    /// The first variant's generator, where [`Rng::both`] has left it.
    pub fn first(&self) -> Option<Rng> {
        self.first.map(Rng::new)
    }

    /// What `f` draws from this variant's numbers, and what it drew from the
    /// first's; None in the first itself. Within a layer, everything drawn
    /// before a `both` has to be drawn with one, to keep the two in step.
    pub fn both<T>(&mut self, f: impl Fn(&mut Rng) -> T) -> (T, Option<T>) {
        let mut own = Rng::new(self.state);
        let drawn = f(&mut own);
        self.state = own.state;
        let first = self.first().map(|mut first| {
            let drawn = f(&mut first);
            self.first = Some(first.state);
            drawn
        });
        (drawn, first)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }
}

/// One variant's seed from the entry's seed: distinct, and stable across runs.
pub fn variant_seed(seed: u64, k: u32) -> u64 {
    let mut r = Rng::new(seed ^ (k as u64).wrapping_mul(0xD1B5_4A32_D192_ED03));
    r.next_u64()
}

/// A `n`×`n` field of f32, row-major.
pub type Field = Vec<f32>;

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Value noise with `cells` lattice cells across an `n`-pixel tile, in 0..1.
pub fn value_noise(rng: &mut Rng, n: u32, cells: u32) -> Field {
    value_noise_xy(rng, n, [cells, cells])
}

/// As [`value_noise`], with its own count of cells across and down.
fn value_noise_xy(rng: &mut Rng, n: u32, cells: [u32; 2]) -> Field {
    let [cx, cy] = cells.map(|c| c.clamp(1, n) as usize);
    let lattice: Vec<f32> = (0..cx * cy).map(|_| rng.next_f32()).collect();
    let at = |x: usize, y: usize| lattice[(y % cy) * cx + (x % cx)];
    let n_us = n as usize;
    // Per-axis lattice index and blend, shared by every row and column.
    let axis = |c: usize| -> Vec<(usize, f32)> {
        (0..n_us)
            .map(|i| {
                let t = i as f32 * c as f32 / n as f32;
                let i0 = t.floor() as usize;
                (i0, smooth(t - i0 as f32))
            })
            .collect()
    };
    let (across, down) = (axis(cx), axis(cy));
    let mut out = vec![0.0; n_us * n_us];
    for (y, &(y0, fy)) in down.iter().enumerate() {
        for (x, &(x0, fx)) in across.iter().enumerate() {
            let a = at(x0, y0);
            let b = at(x0 + 1, y0);
            let cc = at(x0, y0 + 1);
            let d = at(x0 + 1, y0 + 1);
            let top = a + (b - a) * fx;
            let bottom = cc + (d - cc) * fx;
            out[y * n_us + x] = top + (bottom - top) * fy;
        }
    }
    out
}

/// Fractal noise with its own count of cells across and down, each octave
/// shaped by `shape` (0..1 to 0..1), rescaled to fill 0..1.
pub fn fbm_shaped(
    rng: &mut Rng,
    n: u32,
    cells: [u32; 2],
    octaves: u32,
    shape: impl Fn(f32) -> f32,
) -> Field {
    join::field(rng, n, |rng| {
        let mut out = vec![0.0; (n * n) as usize];
        let mut amp = 1.0;
        for o in 0..octaves.clamp(1, 6) {
            let layer = value_noise_xy(rng, n, cells.map(|c| (c.max(1) << o).min(n)));
            for (v, l) in out.iter_mut().zip(layer) {
                *v += amp * shape(l);
            }
            amp *= 0.5;
        }
        normalize(&mut out);
        out
    })
}

/// Rounded lumps, highest in the middle of each: one to a cell, in 0..1.
pub fn lumps(rng: &mut Rng, n: u32, cells: [u32; 2]) -> Field {
    let [cx, cy] = cells.map(|c| c.clamp(1, n) as i64);
    let pts: Vec<(f32, f32)> = (0..cx * cy)
        .map(|_| (rng.next_f32(), rng.next_f32()))
        .collect();
    let mut out = Vec::with_capacity((n * n) as usize);
    for y in 0..n {
        for x in 0..n {
            // Distances are in cells, so a stretched one is a long lump.
            let px = (x as f32 + 0.5) * cx as f32 / n as f32;
            let py = (y as f32 + 0.5) * cy as f32 / n as f32;
            let mut near = f32::MAX;
            // A point of this cell is within √2, so none past two cells away
            // is nearer.
            for gy in py as i64 - 2..=py as i64 + 2 {
                for gx in px as i64 - 2..=px as i64 + 2 {
                    let (qx, qy) = pts[(gy.rem_euclid(cy) * cx + gx.rem_euclid(cx)) as usize];
                    let (dx, dy) = (gx as f32 + qx - px, gy as f32 + qy - py);
                    near = near.min(dx * dx + dy * dy);
                }
            }
            out.push(-near.sqrt());
        }
    }
    normalize(&mut out);
    out
}

/// The mean of the square `radius` pixels each way about each pixel, wrapping.
pub fn blur(f: &[f32], n: u32, radius: u32) -> Field {
    let n = n as usize;
    // Never further than the tile: a square that wraps counts pixels twice.
    let r = (radius as usize).min((n - 1) / 2);
    let width = 2 * r + 1;
    let line = |at: &dyn Fn(usize) -> f32| -> Vec<f32> {
        let mut sum: f64 = (0..width).map(|k| at((n - r + k) % n) as f64).sum();
        (0..n)
            .map(|i| {
                let mean = sum / width as f64;
                sum += at((i + r + 1) % n) as f64 - at((i + n - r) % n) as f64;
                mean as f32
            })
            .collect()
    };
    let rows: Vec<f32> = (0..n).flat_map(|y| line(&|x| f[y * n + x])).collect();
    let mut out = vec![0.0; n * n];
    for x in 0..n {
        for (y, v) in line(&|y| rows[y * n + x]).into_iter().enumerate() {
            out[y * n + x] = v;
        }
    }
    out
}

/// Fractal value noise, rescaled to fill 0..1.
pub fn fbm(rng: &mut Rng, n: u32, cells: u32, octaves: u32) -> Field {
    fbm_shaped(rng, n, [cells, cells], octaves, |v| v)
}

/// Stretch a field to exactly 0..1.
pub fn normalize(f: &mut [f32]) {
    let (lo, hi) = f
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    let span = (hi - lo).max(1e-6);
    for v in f.iter_mut() {
        *v = (*v - lo) / span;
    }
}

/// How far apart two places are along one axis of a torus `size` around.
fn wrap(d: f32, size: f32) -> f32 {
    let d = d.abs();
    d.min(size - d)
}

fn apart(a: (f32, f32), b: (f32, f32), size: f32) -> f32 {
    let (dx, dy) = (wrap(a.0 - b.0, size), wrap(a.1 - b.1, size));
    (dx * dx + dy * dy).sqrt()
}

/// The nearest and second-nearest of `pts` to `at`: their distances and places
/// in the list.
fn nearest(pts: &[(f32, f32)], at: (f32, f32), size: f32) -> [(f32, usize); 2] {
    let (mut a, mut b) = ((f32::MAX, 0), (f32::MAX, 0));
    for (k, p) in pts.iter().enumerate() {
        let d = apart(at, *p, size);
        if d < a.0 {
            b = a;
            a = (d, k);
        } else if d < b.0 {
            b = (d, k);
        }
    }
    [a, b]
}

/// How many places a variant tries for each point inside it.
const TRIES: usize = 24;

/// `c`² jittered points. A variant keeps the first variant's that shape the
/// cells along the tile's edges, and spreads its own over what is left.
fn points(rng: &mut Rng, n: u32, c: usize) -> Vec<(f32, f32)> {
    let size = n as f32;
    let step = size / c as f32;
    let (own, first) = rng.both(|rng| {
        (0..c * c)
            .map(|i| {
                let (gx, gy) = ((i % c) as f32, (i / c) as f32);
                ((gx + rng.next_f32()) * step, (gy + rng.next_f32()) * step)
            })
            .collect::<Vec<_>>()
    });
    let Some(mut pts) = first else { return own };
    // An edge pixel's cell and gap come from its two nearest points: those
    // stay, and no other may come nearer.
    let mut stays = vec![false; pts.len()];
    let edge: Vec<_> = (0..n * n)
        .filter(|i| join::from_edge(*i, n) <= rng.margin)
        .map(|i| ((i % n) as f32 + 0.5, (i / n) as f32 + 0.5))
        .map(|at| {
            let [a, b] = nearest(&pts, at, size);
            (stays[a.1], stays[b.1]) = (true, true);
            (at, b.0)
        })
        .collect();
    let free = |p: (f32, f32)| edge.iter().all(|(at, d)| apart(*at, p, size) > *d);
    let mut placed: Vec<_> = (0..pts.len())
        .filter(|k| stays[*k])
        .map(|k| pts[k])
        .collect();
    for k in (0..pts.len()).filter(|k| !stays[*k]) {
        // The place farthest from the points already there: two that crowd
        // make a sliver of a stone, or a knot of cracks.
        let room = |p: &(f32, f32)| {
            let near = placed.iter().map(|q| apart(*p, *q, size));
            near.fold(f32::MAX, f32::min)
        };
        let tried = (0..TRIES).map(|_| (rng.next_f32() * size, rng.next_f32() * size));
        let best = tried
            .filter(|p| free(*p))
            .max_by(|a, b| room(a).total_cmp(&room(b)));
        pts[k] = best.unwrap_or(pts[k]);
        placed.push(pts[k]);
    }
    pts
}

/// The points of [`worley`]'s cells in a tile `size` across, whatever its
/// pixels. They are placed on a finer grid, so that a variant's edge holds
/// between the pixels of a small one. `rng.margin` is in units of the tile.
pub fn spread_points(rng: &mut Rng, size: u32, c: u32) -> Vec<(f32, f32)> {
    let margin = rng.margin;
    rng.margin = (margin + 1) * SPREAD_ON / size;
    let pts = points(rng, SPREAD_ON, c as usize);
    rng.margin = margin;
    let to = size as f32 / SPREAD_ON as f32;
    pts.into_iter().map(|(x, y)| (x * to, y * to)).collect()
}

const SPREAD_ON: u32 = 128;

/// Distance to the nearest and second-nearest of `cells`² jittered points,
/// measured on the torus. `f2 - f1` is small along the borders between cells,
/// which is where cracks and mortar between cobbles go.
pub fn worley(rng: &mut Rng, n: u32, cells: u32) -> (Field, Field) {
    let (f1, f2, _) = worley_ids(rng, n, cells);
    (f1, f2)
}

/// As [`worley`], also naming each pixel's nearest point, so the cells can
/// be coloured and shaded one by one.
pub fn worley_ids(rng: &mut Rng, n: u32, cells: u32) -> (Field, Field, Vec<u32>) {
    let pts = points(rng, n, cells.clamp(1, n) as usize);
    let len = (n * n) as usize;
    let (mut f1, mut f2, mut ids) = (vec![0.0; len], vec![0.0; len], vec![0; len]);
    for i in 0..n * n {
        let at = ((i % n) as f32 + 0.5, (i / n) as f32 + 0.5);
        let [a, b] = nearest(&pts, at, n as f32);
        let i = i as usize;
        (f1[i], f2[i], ids[i]) = (a.0, b.0, a.1 as u32);
    }
    (f1, f2, ids)
}

/// [`worley`]'s cells for a formula: a random value to each, and how far into
/// its cell each pixel is, 0 on the border and near 1 in the middle.
pub fn cell_values(rng: &mut Rng, n: u32, cells: u32) -> (Field, Field) {
    let (f1, f2, ids) = worley_ids(rng, n, cells);
    let (own, first) = rng.both(|rng| {
        (0..cells * cells)
            .map(|_| rng.next_f32())
            .collect::<Vec<_>>()
    });
    // A cell along the edge is the first variant's, and so is its value.
    let mut values = own;
    for (i, id) in (0u32..).zip(&ids) {
        if let (Some(first), true) = (&first, join::from_edge(i, n) <= rng.margin) {
            values[*id as usize] = first[*id as usize];
        }
    }
    let across = n as f32 / cells as f32;
    let edge = f1.iter().zip(&f2).map(|(a, b)| (b - a) / across);
    (
        ids.iter().map(|id| values[*id as usize]).collect(),
        edge.map(|v| v.min(1.0)).collect(),
    )
}

/// Turns soft noise into ridges: light lines on dark.
pub fn ridge(v: f32) -> f32 {
    (1.0 - (2.0 * v - 1.0).abs()).powi(2)
}

/// Split `n` pixels into `count` cells that partition it exactly, so a
/// pattern of cells repeats with the tile. Returns (cell index, offset within
/// the cell) for pixel `x`.
pub fn cell_of(x: u32, n: u32, count: u32) -> (u32, u32) {
    let count = count.clamp(1, n);
    let cell = x * count / n;
    let start = (cell * n).div_ceil(count);
    (cell, x - start)
}

/// The length in pixels of cell `cell` when `n` is split into `count`.
pub fn cell_len(cell: u32, n: u32, count: u32) -> u32 {
    let count = count.clamp(1, n);
    let start = |c: u32| (c * n).div_ceil(count);
    start(cell + 1).min(n) - start(cell)
}

/// How many cells of about `size` pixels fit an `n`-pixel tile.
pub fn count_for(n: u32, size: f32) -> u32 {
    ((n as f32 / size.max(1.0)).round() as u32).clamp(1, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generator_repeats_for_a_seed_and_differs_across_seeds() {
        let a: Vec<u64> = (0..4).map(|_| Rng::new(7).next_u64()).collect();
        assert!(a.windows(2).all(|w| w[0] == w[1]));
        assert_ne!(Rng::new(7).next_u64(), Rng::new(8).next_u64());
        assert_ne!(variant_seed(7, 0), variant_seed(7, 1));
    }

    #[test]
    fn value_noise_wraps() {
        // The pixel after the last column is the first column: compare the
        // seam to an interior step.
        let n = 32;
        let f = value_noise(&mut Rng::new(3), n, 4);
        let at = |x: u32, y: u32| f[(y * n + x) as usize];
        let seam: f32 = (0..n).map(|y| (at(n - 1, y) - at(0, y)).abs()).sum();
        let inner: f32 = (0..n).map(|y| (at(15, y) - at(16, y)).abs()).sum();
        assert!(seam <= inner * 2.0 + 0.5, "seam {seam} inner {inner}");
    }

    #[test]
    fn blur_averages_a_wrapped_square() {
        let n = 8;
        let mut f = vec![0.0; 64];
        f[0] = 9.0;
        let b = blur(&f, n, 1);
        for y in 0..n {
            for x in 0..n {
                let near = |v: u32| v <= 1 || v == n - 1;
                let want = if near(x) && near(y) { 1.0 } else { 0.0 };
                assert!((b[(y * n + x) as usize] - want).abs() < 1e-5, "{x},{y}");
            }
        }
        let all = blur(&f, n, 99);
        assert!(all.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn cells_partition_the_tile_exactly() {
        for n in [8, 16, 32, 64] {
            for count in [1, 3, 4, 5, 7] {
                let mut seen = vec![0u32; count as usize];
                for x in 0..n {
                    let (c, off) = cell_of(x, n, count);
                    assert!(c < count);
                    seen[c as usize] += 1;
                    if off == 0 {
                        assert!(x == 0 || cell_of(x - 1, n, count).0 + 1 == c);
                    }
                }
                assert!(seen.iter().all(|s| *s > 0));
            }
        }
    }

    #[test]
    fn worley_measures_on_the_torus() {
        let n = 32;
        let (f1, f2) = worley(&mut Rng::new(5), n, 3);
        assert!(f1.iter().zip(&f2).all(|(a, b)| a <= b));
        // No distance can exceed half the diagonal of the torus.
        assert!(f1.iter().all(|d| *d <= (n as f32) * 0.71));
    }
}
