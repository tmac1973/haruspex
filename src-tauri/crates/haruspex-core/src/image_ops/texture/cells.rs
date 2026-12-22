//! The smooth style's cell search, and drawing a tile's pixels on every core.

use super::join::from_edge;
use super::noise::{spread_points, Field, Rng};
use super::recipe::DESIGN_SIZE;

/// Work out one value for each of `len` pixels, `threads` rows of them at a
/// time. `f` knows only the pixel's number, so the threads change nothing.
pub fn each_on<T: Send>(threads: usize, len: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let share = len.div_ceil(threads.max(1)).max(1);
    let f = &f;
    std::thread::scope(|scope| {
        let parts: Vec<_> = (0..len)
            .step_by(share)
            .map(|from| {
                let to = (from + share).min(len);
                scope.spawn(move || (from..to).map(f).collect::<Vec<T>>())
            })
            .collect();
        let mut out = Vec::with_capacity(len);
        for part in parts {
            out.extend(part.join().expect("a pixel is only sums"));
        }
        out
    })
}

/// [`each_on`] as many threads as the machine has, up to 8.
pub fn each<T: Send>(len: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    // A small tile is done before the threads have started.
    if len < 128 * 128 {
        return (0..len).map(f).collect();
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    each_on(threads.min(8), len, f)
}

/// Gradient noise with `cells` across and down, about 0 to 1. The pixel
/// style's value noise shows its square lattice at these sizes.
fn gradient_noise(rng: &mut Rng, n: u32, [cx, cy]: [u32; 2]) -> Field {
    let slopes: Vec<(f32, f32)> = (0..cx * cy)
        .map(|_| (rng.next_f32() * std::f32::consts::TAU).sin_cos())
        .collect();
    // It is flat at the corners of its lattice: moved, so that no two octaves
    // have theirs in one place.
    let (ox, oy) = (rng.next_f32(), rng.next_f32());
    each((n * n) as usize, |i| {
        let x = ((i as u32 % n) as f32 + 0.5) * cx as f32 / n as f32 + ox;
        let y = ((i as u32 / n) as f32 + 0.5) * cy as f32 / n as f32 + oy;
        let (x0, y0) = (x as u32, y as u32);
        let (fx, fy) = (x.fract(), y.fract());
        let corner = |dx: u32, dy: u32| {
            let (gx, gy) = slopes[((y0 + dy) % cy * cx + (x0 + dx) % cx) as usize];
            gx * (fx - dx as f32) + gy * (fy - dy as f32)
        };
        let ease = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
        let (u, v) = (ease(fx), ease(fy));
        let top = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * u;
        let low = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * u;
        0.5 + 0.8 * (top + (low - top) * v)
    })
}

/// How far value noise strays from its middle on average, which this is
/// brought to, so that a recipe's thresholds cover as much in both styles.
const SPREAD: f32 = 0.19;

/// [`fbm_shaped`](super::noise::fbm_shaped) for the smooth style.
pub fn smooth_fbm(
    rng: &mut Rng,
    n: u32,
    cells: [u32; 2],
    octaves: u32,
    shape: impl Fn(f32) -> f32 + Sync,
) -> Field {
    super::join::field(rng, n, |rng| {
        let mut out = vec![0.0; (n * n) as usize];
        for o in 0..octaves.clamp(1, 8) {
            let layer = gradient_noise(rng, n, cells.map(|c| (c.max(1) << o).min(n)));
            let amp = 0.5f32.powi(o as i32);
            for (v, l) in out.iter_mut().zip(layer) {
                *v += amp * shape(l.clamp(0.0, 1.0));
            }
        }
        let count = out.len() as f64;
        let mean = out.iter().map(|v| f64::from(*v)).sum::<f64>() / count;
        let strays = out
            .iter()
            .map(|v| (f64::from(*v) - mean).powi(2))
            .sum::<f64>()
            / count;
        let by = SPREAD / (strays.sqrt() as f32).max(1e-6);
        out.iter_mut()
            .for_each(|v| *v = (0.5 + (*v - mean as f32) * by).clamp(0.0, 1.0));
        out
    })
}

/// [`cell_values`](super::noise::cell_values) for the smooth style: a random
/// value to each irregular cell, and how far into its cell each pixel is.
pub fn smooth_cell_values(rng: &mut Rng, n: u32, cells: u32) -> (Field, Field) {
    let unit = DESIGN_SIZE / n as f32;
    let mut points = Rng::new(rng.state());
    if let Some(first) = rng.first() {
        points.follow(first.state());
    }
    points.margin = (rng.margin as f32 * unit).ceil() as u32;
    let grid = Grid::new(
        spread_points(&mut points, DESIGN_SIZE as u32, cells),
        cells,
        cells,
        1.0,
    );
    let near = each((n * n) as usize, |i| {
        let (x, y) = (i as u32 % n, i as u32 / n);
        grid.near(((x as f32 + 0.5) * unit, (y as f32 + 0.5) * unit))
    });
    let (mut values, first) = rng.both(|rng| {
        (0..cells * cells)
            .map(|_| rng.next_f32())
            .collect::<Vec<_>>()
    });
    for (i, near) in (0u32..).zip(&near) {
        if let (Some(first), true) = (&first, from_edge(i, n) <= rng.margin) {
            values[near.id as usize] = first[near.id as usize];
        }
    }
    let across = DESIGN_SIZE / cells as f32;
    (
        near.iter().map(|c| values[c.id as usize]).collect(),
        near.iter()
            .map(|c| ((c.second - c.first) / across).min(1.0))
            .collect(),
    )
}

/// Which cell a pixel is in, and how far it is from the nearest two middles.
pub struct Near {
    pub first: f32,
    pub second: f32,
    pub id: u32,
}

/// Points on a torus, sorted into a grid of `across` by `down` with one point
/// to a square, so the nearest are found without asking all of them.
pub struct Grid {
    points: Vec<(f32, f32)>,
    across: u32,
    down: u32,
    /// How much further apart points are down than across.
    stretch: f32,
    /// The points in each square: a variant's own can lie outside theirs.
    squares: Vec<Vec<u32>>,
}

impl Grid {
    pub fn new(points: Vec<(f32, f32)>, across: u32, down: u32, stretch: f32) -> Self {
        let mut squares = vec![vec![]; (across * down) as usize];
        for (k, (x, y)) in (0u32..).zip(&points) {
            let place =
                |v: f32, count: u32| ((v / DESIGN_SIZE * count as f32) as u32).min(count - 1);
            squares[(place(*y, down) * across + place(*x, across)) as usize].push(k);
        }
        Self {
            points,
            across,
            down,
            stretch,
            squares,
        }
    }

    fn measure(&self, at: (f32, f32), near: &mut Near, k: u32) {
        let (x, y) = self.points[k as usize];
        let wrap = |d: f32| {
            let d = d.abs() % DESIGN_SIZE;
            d.min(DESIGN_SIZE - d)
        };
        let (dx, dy) = (wrap(at.0 - x), wrap(at.1 - y) * self.stretch);
        let d = (dx * dx + dy * dy).sqrt();
        if d < near.first {
            (near.second, near.first, near.id) = (near.first, d, k);
        } else if d < near.second {
            near.second = d;
        }
    }

    fn all(&self, at: (f32, f32)) -> Near {
        let mut near = Near {
            first: f32::MAX,
            second: f32::MAX,
            id: 0,
        };
        for k in 0..self.points.len() as u32 {
            self.measure(at, &mut near, k);
        }
        near
    }

    /// The nearest two points: rings of squares outward, until no square
    /// further out can hold a nearer one.
    pub fn near(&self, at: (f32, f32)) -> Near {
        let (w, h) = (
            DESIGN_SIZE / self.across as f32,
            DESIGN_SIZE / self.down as f32 * self.stretch,
        );
        let square =
            |v: f32, count: u32| (v.rem_euclid(DESIGN_SIZE) / DESIGN_SIZE * count as f32) as i64;
        let (cx, cy) = (square(at.0, self.across), square(at.1, self.down));
        let mut near = Near {
            first: f32::MAX,
            second: f32::MAX,
            id: 0,
        };
        for ring in 0i64.. {
            // A wrapped ring this wide would meet the same square twice.
            if 2 * ring + 1 > i64::from(self.across.min(self.down)) {
                return self.all(at);
            }
            for dy in -ring..=ring {
                let edge = dy.abs() == ring;
                let step = if edge || ring == 0 { 1 } else { 2 * ring };
                let mut dx = -ring;
                while dx <= ring {
                    let x = (cx + dx).rem_euclid(i64::from(self.across));
                    let y = (cy + dy).rem_euclid(i64::from(self.down));
                    for k in &self.squares[(y * i64::from(self.across) + x) as usize] {
                        self.measure(at, &mut near, *k);
                    }
                    dx += step;
                }
            }
            // Anything in the next ring is at least this far away.
            if near.second <= ring as f32 * w.min(h) {
                return near;
            }
        }
        unreachable!("the rings end at the tile's size")
    }
}

#[cfg(test)]
mod tests {
    use super::super::noise::{fbm, fbm_shaped, ridge};
    use super::*;

    #[test]
    fn threads_change_nothing() {
        let f = |i: usize| (i as f32 * 0.37).sin().to_bits();
        for len in [0, 1, 7, 4096] {
            let one = each_on(1, len, f);
            assert_eq!(one, (0..len).map(f).collect::<Vec<_>>());
            assert_eq!(one, each_on(8, len, f));
        }
    }

    /// Every distance and cell the rings find is the one a full search does.
    #[test]
    fn the_nearest_two_are_found_without_asking_them_all() {
        for c in 1..=16 {
            for seed in 0..50 {
                let mut rng = Rng::new(seed);
                let grid = Grid::new(spread_points(&mut rng, 32, c), c, c, 1.0);
                for _ in 0..40 {
                    let at = (rng.next_f32() * 40.0 - 4.0, rng.next_f32() * 40.0 - 4.0);
                    let (near, all) = (grid.near(at), grid.all(at));
                    assert_eq!(near.id, all.id, "{c} cells, seed {seed}, {at:?}");
                    assert_eq!((near.first, near.second), (all.first, all.second));
                }
            }
        }
    }

    /// A threshold in a recipe covers about as much in either style.
    #[test]
    fn smooth_noise_strays_as_far_as_the_pixel_styles() {
        let over = |f: Field, v: f32| f.iter().filter(|f| **f > v).count() as f32 / f.len() as f32;
        let mean = |f: &dyn Fn(u64) -> f32| (0..12).map(f).sum::<f32>() / 12.0;
        for above in [0.5, 0.7, 0.8] {
            let pixel = mean(&|s| over(fbm(&mut Rng::new(s), 64, 4, 2), above));
            let smooth =
                mean(&|s| over(smooth_fbm(&mut Rng::new(s), 128, [4, 4], 4, |v| v), above));
            println!("{above}: {pixel} {smooth}");
            assert!((pixel - smooth).abs() < 0.06, "{above}: {pixel} {smooth}");
        }
        let std = |f: Field| {
            let m = f.iter().sum::<f32>() / f.len() as f32;
            (f.iter().map(|v| (v - m).powi(2)).sum::<f32>() / f.len() as f32).sqrt()
        };
        println!("{}", mean(&|s| std(fbm(&mut Rng::new(s), 64, 4, 2))));
        println!(
            "{}",
            mean(&|s| std(fbm_shaped(&mut Rng::new(s), 64, [4, 4], 3, ridge)))
        );
    }
}
