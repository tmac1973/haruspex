//! How a material looks in the light: laid 3×3 on a flat wall with a lamp at
//! its top left, and its maps in a strip below. A model shown the maps alone
//! can't tell wet stone from dry.

use image::imageops::{replace, resize, FilterType};
use image::{Rgb as Pixel, RgbImage};

use super::cells::each;
use super::maps::{Map, Material};
use super::smooth::{srgb, Rgb};

/// The wall's edge in pixels.
const EDGE: u32 = 768;
/// The space between the strip's pictures, and above it.
const GAP: u32 = 8;
const GROUND: Pixel<u8> = Pixel([24, 24, 26]);

fn dot(a: Rgb, b: Rgb) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(v: Rgb) -> Rgb {
    let long = dot(v, v).sqrt().max(1e-6);
    v.map(|c| c / long)
}

/// What one lamp gives a place: GGX for the highlight, Lambert for the rest.
fn lit(albedo: Rgb, rough: f32, metal: f32, facing: Rgb, lamp: Rgb, eye: Rgb) -> Rgb {
    let half = unit([0, 1, 2].map(|k| lamp[k] + eye[k]));
    let to_lamp = dot(facing, lamp).max(0.0);
    let to_eye = dot(facing, eye).max(0.05);
    // Never a perfect mirror: its highlight would be smaller than a pixel.
    let a2 = rough.max(0.15).powi(4);
    let spread = dot(facing, half).max(0.0).powi(2) * (a2 - 1.0) + 1.0;
    let highlight = a2 / (std::f32::consts::PI * spread * spread);
    let k = (rough + 1.0).powi(2) / 8.0;
    let hidden = 1.0 / ((to_lamp * (1.0 - k) + k) * (to_eye * (1.0 - k) + k) * 4.0);
    let grazing = (1.0 - dot(half, eye).max(0.0)).powi(5);
    [0, 1, 2].map(|c| {
        let face_on = 0.04 + (albedo[c] - 0.04) * metal;
        let mirrored = face_on + (1.0 - face_on) * grazing;
        let matt = (1.0 - mirrored) * (1.0 - metal) * albedo[c] / std::f32::consts::PI;
        (matt + mirrored * highlight * hidden) * to_lamp
    })
}

/// `m`'s colour laid 3×3, for a texture with no maps.
pub fn tiled_preview(m: &Material) -> RgbImage {
    let cell = EDGE / 3;
    let tile = resize(&m.colour, cell, cell, FilterType::Triangle);
    let mut out = RgbImage::new(EDGE, EDGE);
    for k in 0..9 {
        let at = |v: u32| i64::from(v * cell);
        replace(&mut out, &tile, at(k % 3), at(k / 3));
    }
    out
}

/// The picture of `m`, with `maps` below in their order.
pub fn lit_preview(m: &Material, maps: &[Map]) -> RgbImage {
    let small = |img: &RgbImage, to: u32| resize(img, to, to, FilterType::Triangle);
    // Several of its pixels to one of the picture's, read and averaged.
    let step = (3 * m.n).div_ceil(EDGE).max(1);
    let wall = each((EDGE * EDGE) as usize, |i| {
        let (px, py) = (i as u32 % EDGE, i as u32 / EDGE);
        let (u, v) = (px as f32 / EDGE as f32, py as f32 / EDGE as f32);
        // The wall is one unit across, the eye before its middle.
        let eye = unit([0.5 - u, v - 0.5, 1.8]);
        let lamp = [0.12 - u, v - 0.12, 0.7];
        let far = dot(lamp, lamp);
        let lamp = unit(lamp);
        let mut sum = [0.0; 3];
        for s in 0..step * step {
            let at = |p: u32, s: u32| (p * 3 * m.n / EDGE + s) % m.n;
            let i = (at(py, s / step) * m.n + at(px, s % step)) as usize;
            let (rough, metal) = m.finish(i);
            let albedo = m.albedo(i);
            let c = lit(albedo, rough, metal, m.normal[i], lamp, eye);
            for k in 0..3 {
                // The room's own light, which metal gives back too.
                let room = 0.35 * albedo[k] * m.ao[i];
                sum[k] += c[k] * 3.6 / (0.4 + far) + room + m.glow(i)[k];
            }
        }
        let share = 1.0 / (step * step) as f32;
        // Bright spots roll off in place of clipping flat.
        sum.map(|v| {
            let v = v * share;
            (srgb(v / (1.0 + 0.25 * v)) * 255.0).round() as u8
        })
    });
    let wall = RgbImage::from_raw(EDGE, EDGE, wall.into_flattened()).expect("three to a pixel");
    let count = maps.len() as u32 + 1;
    let cell = ((EDGE - GAP * (count - 1)) / count).min(180);
    let mut out = RgbImage::from_pixel(EDGE, EDGE + GAP + cell, GROUND);
    replace(&mut out, &wall, 0, 0);
    let strip = std::iter::once(small(&m.colour, cell))
        .chain(maps.iter().map(|map| small(&m.picture(*map), cell)));
    for (k, picture) in (0i64..).zip(strip) {
        let x = k * i64::from(cell + GAP);
        replace(&mut out, &picture, x, i64::from(EDGE + GAP));
    }
    out
}
