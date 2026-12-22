//! A smooth texture's files: its colour, and the maps a 3D material takes
//! beside it, all read from the one [`Canvas`] so that they line up.

use image::{GrayImage, RgbImage};
use serde::{Deserialize, Serialize};

use super::cells::each;
use super::noise::{blur, variant_seed, Field};
use super::recipe::{validate, TextureRecipe, DESIGN_SIZE};
use super::smooth::{draw, srgb, Canvas, Rgb};
use crate::image_ops::png::{encode_grey, encode_grey16, encode_rgb};

/// The sizes a smooth texture can have.
pub const SMOOTH_SIZES: [u32; 4] = [128, 256, 512, 1024];

/// Most variants a texture with maps may have.
pub const MAX_MAP_VARIANTS: u32 = 2;

/// How deep a texture looks when its recipe doesn't say.
const DEPTH: f32 = 0.5;

/// Towards the light: left, up, and out of the surface.
const LIGHT: [f32; 3] = [-0.45, 0.45, 0.77];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Map {
    Normal,
    Roughness,
    Metalness,
    Ao,
    Height,
    Emissive,
}

impl Map {
    pub const ALL: [Map; 6] = [
        Map::Normal,
        Map::Roughness,
        Map::Metalness,
        Map::Ao,
        Map::Height,
        Map::Emissive,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Map::Normal => "normal",
            Map::Roughness => "roughness",
            Map::Metalness => "metalness",
            Map::Ao => "ao",
            Map::Height => "height",
            Map::Emissive => "emissive",
        }
    }

    pub fn named(name: &str) -> Option<Map> {
        Map::ALL.into_iter().find(|m| m.name() == name)
    }
}

/// The file of `map` for the texture at `path`: `bark.png`'s are
/// `bark_normal.png` and so on.
pub fn map_path(path: &str, map: Map) -> String {
    let stem = path.len() - ".png".len();
    format!("{}_{}{}", &path[..stem], map.name(), &path[stem..])
}

/// One variant of a smooth texture, drawn.
pub struct Material {
    pub n: u32,
    pub colour: RgbImage,
    pub normal: Vec<[f32; 3]>,
    pub ao: Field,
    canvas: Canvas,
    /// The lowest and highest place in any of its variants: their height maps
    /// have to share one scale to meet.
    range: (f32, f32),
}

/// Whether anything in the recipe gives off light.
pub fn glows(r: &TextureRecipe) -> bool {
    r.layers
        .iter()
        .any(|l| l.mix.material.glows() || l.mix.gap_material.as_ref().is_some_and(|g| g.glows()))
}

/// Draw `variants` of `r`, any two of which can sit side by side. `lit` bakes
/// the light into the colour, for a texture used without its normal map.
pub fn render_smooth(
    r: &TextureRecipe,
    size: u32,
    seed: u64,
    variants: u32,
    lit: bool,
) -> Result<Vec<Material>, String> {
    validate(r)?;
    if !SMOOTH_SIZES.contains(&size) {
        return Err(format!(
            "A smooth texture is 128, 256, 512 or 1024 px across, not {size}."
        ));
    }
    if !(1..=super::MAX_VARIANTS).contains(&variants) {
        return Err(format!(
            "Variants must be 1 to {}, not {variants}.",
            super::MAX_VARIANTS
        ));
    }
    let first = variant_seed(seed, 0);
    let drawn: Vec<Canvas> = (0..variants)
        .map(|k| {
            let own = (k > 0).then_some(first);
            draw(r, size, variant_seed(seed, k), own)
        })
        .collect();
    let heights = drawn.iter().flat_map(|c| &c.height);
    let range = heights.fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    Ok(drawn
        .into_iter()
        .map(|canvas| material(canvas, range, r.depth, lit))
        .collect())
}

fn material(canvas: Canvas, range: (f32, f32), depth: Option<f32>, lit: bool) -> Material {
    let n = canvas.n;
    let normal = normals(&canvas.height, n, 2.0 * depth.unwrap_or(DEPTH));
    let ao = occlusion(&canvas.height, n);
    let shade = |i: usize| match lit {
        true => light_on(normal[i]) * (0.4 + 0.6 * ao[i]),
        false => 1.0,
    };
    let colour = rgb_image(n, |i| {
        let by = shade(i);
        canvas.colour[i].map(|v| v * by)
    });
    Material {
        n,
        colour,
        normal,
        ao,
        canvas,
        range,
    }
}

/// How bright a surface facing `normal` is beside a flat one.
fn light_on(normal: [f32; 3]) -> f32 {
    let facing: f32 = (0..3).map(|k| normal[k] * LIGHT[k]).sum();
    (facing / LIGHT[2]).clamp(0.25, 1.7)
}

/// Which way each pixel faces: right, up, and out. The slope is a wrapped
/// Sobel's, in units of height to units across, so it is one at every size.
fn normals(height: &[f32], n: u32, strength: f32) -> Vec<[f32; 3]> {
    let n = n as usize;
    let by = strength * n as f32 / DESIGN_SIZE / 8.0;
    each(n * n, |i| {
        let (x, y) = (i % n, i / n);
        let (left, right) = ((x + n - 1) % n, (x + 1) % n);
        let (up, down) = ((y + n - 1) % n * n, (y + 1) % n * n);
        let y = y * n;
        let h = |at: usize| height[at];
        let across = h(up + right) + 2.0 * h(y + right) + h(down + right)
            - h(up + left)
            - 2.0 * h(y + left)
            - h(down + left);
        let down = h(down + left) + 2.0 * h(down + x) + h(down + right)
            - h(up + left)
            - 2.0 * h(up + x)
            - h(up + right);
        let (nx, ny) = (-across * by, down * by);
        let long = (nx * nx + ny * ny + 1.0).sqrt();
        [nx / long, ny / long, 1.0 / long]
    })
}

/// How open each pixel is to the light, 1 in the open: its height against the
/// mean of what is near, a little further and further still.
fn occlusion(height: &[f32], n: u32) -> Field {
    let mut out = vec![1.0f32; height.len()];
    for (units, weight) in [(0.4, 0.35), (1.2, 0.35), (3.5, 0.25)] {
        let radius = ((units * n as f32 / DESIGN_SIZE).round() as u32).max(1);
        // Twice, for a round fall-off in place of a square one.
        let near = blur(&blur(height, n, radius), n, radius);
        for (i, v) in out.iter_mut().enumerate() {
            *v -= weight * (near[i] - height[i]).max(0.0) / (units * 0.5 + 0.2);
        }
    }
    out.iter_mut().for_each(|v| *v = v.clamp(0.15, 1.0));
    out
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// An image of linear colours.
fn rgb_image(n: u32, at: impl Fn(usize) -> Rgb + Sync) -> RgbImage {
    let bytes = each((n * n) as usize, |i| at(i).map(|v| byte(srgb(v))));
    RgbImage::from_raw(n, n, bytes.into_flattened()).expect("three bytes to a pixel")
}

impl Material {
    /// A pixel's roughness and metalness.
    pub fn finish(&self, i: usize) -> (f32, f32) {
        (self.canvas.roughness[i], self.canvas.metalness[i])
    }

    pub fn albedo(&self, i: usize) -> Rgb {
        self.canvas.colour[i]
    }

    pub fn glow(&self, i: usize) -> Rgb {
        self.canvas.glow[i]
    }

    #[cfg(test)]
    pub fn high(&self, i: usize) -> f32 {
        self.canvas.height[i]
    }

    /// Its colour with no light drawn into it.
    #[cfg(test)]
    pub fn unlit(&self) -> RgbImage {
        rgb_image(self.n, |i| self.canvas.colour[i])
    }

    /// Its colour as a PNG.
    pub fn colour_png(&self) -> Result<Vec<u8>, String> {
        encode_rgb(&self.colour, "texture")
    }

    fn grey(&self, f: &[f32]) -> GrayImage {
        let bytes = f.iter().map(|v| byte(*v)).collect();
        GrayImage::from_raw(self.n, self.n, bytes).expect("a byte to a pixel")
    }

    /// `map` in colours, as it is shown to a model.
    pub fn picture(&self, map: Map) -> RgbImage {
        let grey = |f: &[f32]| image::DynamicImage::from(self.grey(f)).to_rgb8();
        match map {
            Map::Normal => {
                let bytes: Vec<u8> = self
                    .normal
                    .iter()
                    // 128 is flat, which half of 255 isn't.
                    .flat_map(|d| d.map(|v| (128.0 + 127.0 * v).round() as u8))
                    .collect();
                RgbImage::from_raw(self.n, self.n, bytes).expect("three bytes to a pixel")
            }
            Map::Roughness => grey(&self.canvas.roughness),
            Map::Metalness => grey(&self.canvas.metalness),
            Map::Ao => grey(&self.ao),
            Map::Height => grey(&self.level()),
            Map::Emissive => rgb_image(self.n, |i| self.canvas.glow[i]),
        }
    }

    /// Its height, from 0 at its lowest to 1 at its highest.
    fn level(&self) -> Field {
        let (lo, hi) = self.range;
        let span = (hi - lo).max(1e-6);
        self.canvas.height.iter().map(|v| (v - lo) / span).collect()
    }

    /// `map` as a PNG.
    pub fn map_png(&self, map: Map) -> Result<Vec<u8>, String> {
        match map {
            Map::Normal | Map::Emissive => encode_rgb(&self.picture(map), map.name()),
            Map::Roughness => encode_grey(&self.grey(&self.canvas.roughness), map.name()),
            Map::Metalness => encode_grey(&self.grey(&self.canvas.metalness), map.name()),
            Map::Ao => encode_grey(&self.grey(&self.ao), map.name()),
            // In 16 bits: 256 steps show as terraces on a displaced surface.
            Map::Height => {
                let level = self.level();
                let steps: Vec<u16> = level.iter().map(|v| (v * 65535.0).round() as u16).collect();
                encode_grey16(&steps, self.n, map.name())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::lit_preview::lit_preview;
    use super::super::presets::{preset, preset_names};
    use super::*;

    use crate::image_ops::png::decode;
    use serde_json::{json, Value};

    fn drawn(recipe: Value) -> Material {
        let r = serde_json::from_value(recipe).unwrap();
        render_smooth(&r, 128, 3, 1, false).unwrap().remove(0)
    }

    fn flat() -> Value {
        json!({ "ramp": ["#808080", "#808080"], "relief": 0 })
    }

    #[test]
    fn a_flat_recipe_faces_straight_out_and_nothing_shades_it() {
        let m = drawn(json!({ "base": flat() }));
        let all = |map, c: [u8; 3]| assert!(m.picture(map).pixels().all(|p| p.0 == c), "{map:?}");
        all(Map::Normal, [128, 128, 255]);
        all(Map::Ao, [255; 3]);
        all(Map::Roughness, [204; 3]);
        all(Map::Metalness, [0; 3]);
        all(Map::Emissive, [0; 3]);
    }

    /// One slab with its gap at the tile's edge: 128 pixels, 4 to a unit.
    #[test]
    fn a_raised_slab_leans_out_at_each_side_and_is_darkest_in_its_gap() {
        let m = drawn(json!({ "base": flat(), "layers": [
            { "type": "bricks", "w": 32, "h": 32, "gap": 2, "offset": false,
              "colors": ["#808080"], "mortar": "#808080", "relief": 1 }
        ] }));
        let normal = m.picture(Map::Normal);
        let at = |x, y| normal.get_pixel(x, y).0;
        assert!(at(5, 64)[0] < 110, "left leans left: {:?}", at(5, 64));
        assert!(at(122, 64)[0] > 146, "right leans right: {:?}", at(122, 64));
        assert!(at(64, 5)[1] > 146, "top leans up: {:?}", at(64, 5));
        assert!(at(64, 122)[1] < 110, "bottom leans down: {:?}", at(64, 122));
        assert_eq!(at(64, 64), [128, 128, 255]);
        let ao = m.picture(Map::Ao);
        assert!(ao.get_pixel(1, 64)[0] < 200 && ao.get_pixel(64, 64)[0] > 250);
    }

    #[test]
    fn rust_is_rough_and_no_metal_where_it_lies_on_metal() {
        let m = drawn(json!({
            "base": { "ramp": ["#808080", "#909090"], "metalness": 1, "roughness": 0.3 },
            "layers": [{ "type": "blotches", "color": "#8a3a10", "cells": 4, "threshold": 0.5,
                "metalness": 0, "roughness": 1 }]
        }));
        let (mut rust, mut bare) = (0, 0);
        for i in 0..128 * 128 {
            let (rough, metal) = m.finish(i);
            // They change together, whatever the mix.
            assert!(
                (rough - (1.0 - 0.7 * metal)).abs() < 0.01,
                "{rough} {metal}"
            );
            rust += usize::from(metal < 0.01);
            bare += usize::from(metal > 0.99);
        }
        assert!(rust > 1000 && bare > 1000, "{rust} {bare}");
    }

    #[test]
    fn mortar_has_a_material_of_its_own_and_a_glow_shines_in_its_colour() {
        let m = drawn(json!({ "base": flat(), "layers": [
            { "type": "bricks", "w": 32, "h": 32, "gap": 4, "offset": false,
              "colors": ["#808080"], "mortar": "#ff0000", "roughness": 0.2,
              "gap_material": { "roughness": 1, "glow": 1 } }
        ] }));
        let (gap, brick) = (0, 64 * 128 + 64);
        assert_eq!(m.finish(gap).0, 1.0);
        assert!((m.finish(brick).0 - 0.2).abs() < 1e-6);
        let glow = m.picture(Map::Emissive);
        assert_eq!(glow.get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(glow.get_pixel(64, 64).0, [0, 0, 0]);
    }

    #[test]
    fn each_map_is_written_in_its_own_depth() {
        let m = drawn(preset("cobbles").unwrap());
        for map in Map::ALL {
            let png = decode(&m.map_png(map).unwrap(), "map").unwrap();
            let bits = match map {
                Map::Normal | Map::Emissive => image::ColorType::Rgb8,
                Map::Height => image::ColorType::L16,
                _ => image::ColorType::L8,
            };
            assert_eq!(png.color(), bits, "{map:?}");
            assert_eq!((png.width(), png.height()), (128, 128));
        }
        let height = decode(&m.map_png(Map::Height).unwrap(), "map").unwrap();
        let height = height.into_luma16();
        let values = || height.pixels().map(|p| p[0]);
        assert_eq!((values().min(), values().max()), (Some(0), Some(65535)));
    }

    #[test]
    fn light_is_drawn_into_the_colour_only_when_asked() {
        let r: TextureRecipe = serde_json::from_value(preset("cobbles").unwrap()).unwrap();
        let of = |lit| render_smooth(&r, 128, 3, 1, lit).unwrap().remove(0);
        assert_eq!(of(false).colour, of(false).unlit());
        assert_ne!(of(true).colour, of(true).unlit());
    }

    /// Not a check: how long the largest set takes. Run with `--release`.
    #[test]
    #[ignore = "a measurement"]
    fn time_every_preset_at_1024_with_every_map() {
        for name in preset_names() {
            let recipe: TextureRecipe = serde_json::from_value(preset(name).unwrap()).unwrap();
            let start = std::time::Instant::now();
            let drawn = render_smooth(&recipe, 1024, 7, 1, false).unwrap().remove(0);
            let made = start.elapsed();
            let mut largest = drawn.colour_png().unwrap().len();
            for map in Map::ALL {
                largest = largest.max(drawn.map_png(map).unwrap().len());
            }
            println!(
                "{name}: {made:?} drawn, {:?} in all, {largest} bytes",
                start.elapsed()
            );
        }
    }

    /// Not a check: writes every preset, lit, to `SMOOTH_OUT`, to be looked at.
    /// `SMOOTH_ONLY` names some, `SMOOTH_SIZE` the size.
    #[test]
    #[ignore = "writes pictures"]
    fn write_the_lit_sheets() {
        let Ok(out) = std::env::var("SMOOTH_OUT") else {
            return;
        };
        let only = std::env::var("SMOOTH_ONLY").unwrap_or_default();
        let size = std::env::var("SMOOTH_SIZE").map_or(512, |s| s.parse().unwrap());
        for name in preset_names() {
            if !only.is_empty() && !only.split(',').any(|o| o == name) {
                continue;
            }
            let recipe: TextureRecipe = serde_json::from_value(preset(name).unwrap()).unwrap();
            let start = std::time::Instant::now();
            let drawn = render_smooth(&recipe, size, 7, 1, false).unwrap().remove(0);
            println!("{name}: {:?}", start.elapsed());
            let maps = &Map::ALL[..5 + usize::from(glows(&recipe))];
            let picture = lit_preview(&drawn, maps);
            picture.save(format!("{out}/{name}.png")).unwrap();
        }
    }
}
