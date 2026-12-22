//! How a layer goes over what is under it: its opacity, its blend mode, a
//! mask that keeps it to part of the tile, and a warp that bends it.
//!
//! A layer with none of these draws straight onto the tile, as it always has.
//! One with any draws onto a copy, and the copy is mixed in. The masks and the
//! warp take their random numbers from a stream of their own, so adding one
//! moves nothing else in the texture.

use image::{Rgba, RgbaImage};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::expr::{self, Inputs};
use super::join::Cells;
use super::noise::{fbm, variant_seed, Rng};
use super::recipe::{formula, range, range_u, unit, Layer, DESIGN_SIZE};
use super::shade::NONE;

/// One layer of a recipe, and how it is mixed in. In JSON the two are one flat
/// object: `{ "type": "speckle", …, "opacity": 0.5 }`.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct LayerEntry {
    #[serde(flatten)]
    pub layer: Layer,
    #[serde(flatten)]
    pub mix: LayerMix,
}

impl From<Layer> for LayerEntry {
    fn from(layer: Layer) -> Self {
        Self {
            layer,
            mix: LayerMix::default(),
        }
    }
}

/// The keys of a [`LayerMix`], taken out of a layer before the rest is read.
const MIX_KEYS: [&str; 8] = [
    "opacity",
    "blend",
    "warp",
    "mask",
    "roughness",
    "metalness",
    "glow",
    "gap_material",
];

/// By hand, because serde can't refuse unknown keys on a flattened struct.
impl<'de> Deserialize<'de> for LayerEntry {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut layer = Map::<String, Value>::deserialize(d)?;
        let mix = MIX_KEYS
            .iter()
            .filter_map(|k| layer.remove(*k).map(|v| (k.to_string(), v)))
            .collect();
        let layer = serde_json::from_value(Value::Object(layer)).map_err(|e| {
            let e = e.to_string();
            D::Error::custom(match e.contains("unknown field") {
                true => format!("{e}, or for any layer {}", MIX_KEYS.join(", ")),
                false => e,
            })
        })?;
        let mix = serde_json::from_value(Value::Object(mix)).map_err(D::Error::custom)?;
        Ok(Self { layer, mix })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct LayerMix {
    /// 0 (not there) to 1 (the default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub opacity: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blend: Option<Blend>,
    /// 0 to 1: how far the layer's shapes are bent out of line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub warp: Option<f32>,
    /// The part of the tile the layer is kept to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mask: Option<Mask>,
    /// What the layer is made of, for the smooth style's maps. Each is 0 to 1,
    /// and what is under it stays where one is left out.
    #[serde(flatten)]
    pub material: Surfacing,
    /// The mortar's own, on a layer of bricks, stones or boards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gap_material: Option<Surfacing>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct Surfacing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub roughness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub metalness: Option<f32>,
    /// How much light it gives off, in its own colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub glow: Option<f32>,
}

impl Surfacing {
    fn validate(&self, field: &dyn Fn(&str) -> String) -> Result<(), String> {
        unit(&field("roughness"), self.roughness)?;
        unit(&field("metalness"), self.metalness)?;
        unit(&field("glow"), self.glow)
    }

    pub fn glows(&self) -> bool {
        self.glow.is_some_and(|g| g > 0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Blend {
    Normal,
    /// Darkens: stains, shade.
    Multiply,
    /// Lightens: frost, dust, glow.
    Screen,
    /// More contrast: darkens the dark and lightens the light.
    Overlay,
    /// Adds light: embers.
    Add,
}

/// Where a layer is let through. `of` is the number of an earlier layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(tag = "in", rename_all = "lowercase", deny_unknown_fields)]
#[ts(export)]
pub enum Mask {
    /// The mortar, seams or cracks of that layer.
    Gaps {
        of: usize,
        #[serde(default)]
        #[ts(optional)]
        invert: Option<bool>,
    },
    /// Its bricks, stones or boards, or a random share of them.
    Cells {
        of: usize,
        #[serde(default)]
        #[ts(optional)]
        share: Option<f32>,
        #[serde(default)]
        #[ts(optional)]
        invert: Option<bool>,
    },
    /// A band just inside each of them, or beside each crack.
    Edges {
        of: usize,
        #[serde(default)]
        #[ts(optional)]
        width: Option<f32>,
        #[serde(default)]
        #[ts(optional)]
        invert: Option<bool>,
    },
    /// Irregular patches; higher `above`, fewer and smaller.
    Noise {
        cells: u32,
        above: f32,
        /// How far a patch fades at its edge.
        #[serde(default)]
        #[ts(optional)]
        soft: Option<f32>,
        #[serde(default)]
        #[ts(optional)]
        invert: Option<bool>,
    },
    /// As far as a formula says, 0 to 1: see `expr.rs`.
    Expr {
        #[serde(deserialize_with = "expr::written")]
        value: String,
        #[serde(default)]
        #[ts(optional)]
        invert: Option<bool>,
    },
}

impl Mask {
    pub(super) fn of(&self) -> Option<usize> {
        match self {
            Mask::Gaps { of, .. } | Mask::Cells { of, .. } | Mask::Edges { of, .. } => Some(*of),
            Mask::Noise { .. } | Mask::Expr { .. } => None,
        }
    }

    pub(super) fn inverted(&self) -> bool {
        let (Mask::Gaps { invert, .. }
        | Mask::Cells { invert, .. }
        | Mask::Edges { invert, .. }
        | Mask::Noise { invert, .. }
        | Mask::Expr { invert, .. }) = self;
        *invert == Some(true)
    }
}

pub(super) const DEFAULT_EDGE: f32 = 1.0;

/// What a mask can take from a layer: whether it has cells, and whether there
/// are gaps between them.
fn parts(l: &Layer) -> (bool, bool) {
    match l {
        Layer::Bricks { gap, .. }
        | Layer::Planks { gap, .. }
        | Layer::Hex { gap, .. }
        | Layer::Herringbone { gap, .. } => (true, *gap > 0.0),
        // Stones never close up entirely, whatever their gap.
        Layer::Stones { .. } | Layer::Grid { .. } | Layer::Pebbles { .. } => (true, true),
        Layer::Cracks { .. } => (false, true),
        _ => (false, false),
    }
}

/// Whether a layer paints what lies between its cells.
pub(super) fn mortared(l: &Layer) -> bool {
    matches!(
        l,
        Layer::Bricks { .. }
            | Layer::Planks { .. }
            | Layer::Hex { .. }
            | Layer::Herringbone { .. }
            | Layer::Stones { .. }
    )
}

/// Refuse what layer `i` of `layers` says about mixing, naming the field.
pub fn validate(i: usize, layers: &[LayerEntry]) -> Result<(), String> {
    let mix = &layers[i].mix;
    let p = |f: &str| format!("layers[{i}].{f}");
    range(&p("opacity"), mix.opacity.unwrap_or(1.0), 0.0, 1.0)?;
    range(&p("warp"), mix.warp.unwrap_or(0.0), 0.0, 1.0)?;
    mix.material.validate(&p)?;
    if let Some(gap) = &mix.gap_material {
        gap.validate(&|f| p(&format!("gap_material.{f}")))?;
        if !mortared(&layers[i].layer) {
            return Err(format!(
                "{}: only bricks, planks, stones, hex and herringbone have mortar.",
                p("gap_material")
            ));
        }
    }
    let Some(mask) = &mix.mask else {
        return Ok(());
    };
    if let Some(of) = mask.of() {
        let field = p("mask.of");
        if of >= i {
            return Err(format!(
                "{field}: {of} is not a layer before this one; layers count from 0."
            ));
        }
        let (cells, gaps) = parts(&layers[of].layer);
        let wanted = match mask {
            Mask::Gaps { .. } => gaps,
            Mask::Cells { .. } => cells,
            _ => cells || gaps,
        };
        if !wanted {
            return Err(format!(
                "{field}: layer {of} has no {}.",
                match mask {
                    Mask::Gaps { .. } => "gaps",
                    Mask::Cells { .. } => "bricks, stones or boards",
                    _ => "edges",
                }
            ));
        }
    }
    match mask {
        Mask::Gaps { .. } => Ok(()),
        Mask::Cells { share, .. } => range(&p("mask.share"), share.unwrap_or(1.0), 0.0, 1.0),
        Mask::Edges { width, .. } => {
            range(&p("mask.width"), width.unwrap_or(DEFAULT_EDGE), 1.0, 6.0)
        }
        Mask::Noise {
            cells, above, soft, ..
        } => {
            // As for `blotches`: fewer cells repeat visibly.
            range_u(&p("mask.cells"), *cells, 4, 16)?;
            range(&p("mask.above"), *above, 0.0, 1.0)?;
            range(&p("mask.soft"), soft.unwrap_or(0.0), 0.0, 1.0)
        }
        Mask::Expr { value, .. } => formula(&p("mask.value"), value),
    }
}

/// What a drawn layer leaves for later layers' masks.
pub struct Area {
    cells: Cells,
    /// Where the layer's own mask let it through; None for everywhere.
    shown: Option<Vec<f32>>,
}

impl Area {
    pub fn whole(cells: Cells) -> Self {
        Self { cells, shown: None }
    }

    fn shown(&self, i: usize) -> bool {
        self.shown.as_ref().is_none_or(|s| s[i] >= 0.5)
    }
}

impl LayerMix {
    /// How deep a strip along the tile's edges the layer's warp draws from.
    pub fn margin(&self, n: u32) -> u32 {
        match self.warp {
            // One more for relief, which looks at a pixel's neighbours.
            Some(warp) if warp > 0.0 => warp_reach(n, warp).ceil() as u32 + 1,
            _ => 0,
        }
    }

    /// Nothing asked for, or only what an unmixed layer does anyway.
    pub fn is_plain(&self) -> bool {
        self.opacity.is_none_or(|o| o == 1.0)
            && self.blend.is_none_or(|b| b == Blend::Normal)
            && self.warp.is_none_or(|w| w == 0.0)
            && self.mask.is_none()
    }

    /// Draw a layer with `paint` and mix it into `img`. `rng` is the layer's
    /// own; `areas` are the layers' before it. `paint` returns its cells.
    pub fn lay(
        &self,
        img: &mut RgbaImage,
        mut rng: Rng,
        areas: &[Option<Area>],
        paint: impl FnOnce(&mut RgbaImage) -> Option<Cells>,
    ) -> Option<Area> {
        let n = img.width();
        // Painting a pixel makes it opaque, so what stays clear is what the
        // layer didn't paint, and a formula paints as opaque as its `cover`
        // says. Relief may still shade it: a crack's lit lip.
        let mut drawn = img.clone();
        drawn.pixels_mut().for_each(|p| p[3] = 0);
        let mut cells = paint(&mut drawn);

        if let Some(amount) = self.warp.filter(|w| *w > 0.0) {
            let from = warped(&mut rng, n, amount);
            let before = drawn.clone();
            for (i, p) in drawn.pixels_mut().enumerate() {
                *p = *before.get_pixel(from[i] as u32 % n, from[i] as u32 / n);
            }
            if let Some(c) = &mut cells {
                c.id = from.iter().map(|f| c.id[*f]).collect();
            }
        }
        let shown = self
            .mask
            .as_ref()
            .map(|m| strength(m, &mut rng, img, areas));

        let opacity = self.opacity.unwrap_or(1.0);
        let blend = self.blend.unwrap_or(Blend::Normal);
        for (i, (under, over)) in img.pixels_mut().zip(drawn.pixels()).enumerate() {
            let t = opacity * shown.as_ref().map_or(1.0, |s| s[i]);
            let painted = over[3] != 0;
            // Without a warp an unpainted pixel is what was under it, unless
            // relief shaded it. With one it came from somewhere else, so it
            // shows nothing.
            if t <= 0.0 || (!painted && self.warp.is_some_and(|w| w > 0.0)) {
                continue;
            }
            let (how, t) = match painted {
                true => (blend, t * over[3] as f32 / 255.0),
                false => (Blend::Normal, t),
            };
            *under = mixed(*under, *over, how, t);
        }
        cells.map(|cells| Area { cells, shown })
    }
}

fn mixed(under: Rgba<u8>, over: Rgba<u8>, how: Blend, t: f32) -> Rgba<u8> {
    let c = |k: usize| {
        let (a, b) = (under[k] as f32 / 255.0, over[k] as f32 / 255.0);
        let to = match how {
            Blend::Normal => b,
            Blend::Multiply => a * b,
            Blend::Screen => 1.0 - (1.0 - a) * (1.0 - b),
            Blend::Overlay if a < 0.5 => 2.0 * a * b,
            Blend::Overlay => 1.0 - 2.0 * (1.0 - a) * (1.0 - b),
            Blend::Add => (a + b).min(1.0),
        };
        ((a + (to - a) * t) * 255.0).round() as u8
    };
    Rgba([c(0), c(1), c(2), 255])
}

/// How far a warp of `amount` moves a pixel at most.
fn warp_reach(n: u32, amount: f32) -> f32 {
    4.0 * amount * n as f32 / DESIGN_SIZE
}

/// Where each pixel of a warped layer is taken from: a place up to
/// `4 × amount` design pixels away, wrapping.
fn warped(rng: &mut Rng, n: u32, amount: f32) -> Vec<usize> {
    let reach = warp_reach(n, amount);
    let (dx, dy) = (fbm(rng, n, 4, 2), fbm(rng, n, 4, 2));
    let moved = |at: usize, by: f32| {
        let to = at as i64 + ((by * 2.0 - 1.0) * reach).round() as i64;
        to.rem_euclid(n as i64) as usize
    };
    let n = n as usize;
    (0..n * n)
        .map(|i| moved(i / n, dy[i]) * n + moved(i % n, dx[i]))
        .collect()
}

/// How far a mask lets each pixel through, 0 to 1.
fn strength(mask: &Mask, rng: &mut Rng, img: &RgbaImage, areas: &[Option<Area>]) -> Vec<f32> {
    let n = img.width();
    let len = (n * n) as usize;
    let on = |b: bool| if b { 1.0 } else { 0.0 };
    // `validate` refuses a layer without cells; one that got past it masks
    // everything out.
    let area = mask.of().and_then(|of| areas.get(of)?.as_ref());
    let mut out: Vec<f32> = match (mask, area) {
        (Mask::Gaps { .. }, Some(a)) => (0..len)
            .map(|i| on(a.cells.id[i] == NONE && a.shown(i)))
            .collect(),
        (Mask::Cells { share, .. }, Some(a)) => {
            let share = share.unwrap_or(1.0);
            // From the cell's own number, so raising the share only adds.
            let (own, first) = rng.both(Rng::next_u64);
            let picked = |id: u32| {
                let (seed, id) = match (first, a.cells.first(id)) {
                    (Some(first), Some(id)) => (first, id),
                    _ => (own, id),
                };
                Rng::new(variant_seed(seed, id)).next_f32() < share
            };
            (0..len)
                .map(|i| on(a.cells.id[i] != NONE && a.shown(i) && picked(a.cells.id[i])))
                .collect()
        }
        (Mask::Edges { width, .. }, Some(a)) => {
            let w = width.unwrap_or(DEFAULT_EDGE) * n as f32 / DESIGN_SIZE;
            let near = near_edge(&a.cells.id, n, w.round().max(1.0) as u32);
            (0..len).map(|i| on(near[i] && a.shown(i))).collect()
        }
        (
            Mask::Noise {
                cells, above, soft, ..
            },
            _,
        ) => {
            let soft = soft.unwrap_or(0.0).max(1e-4);
            fbm(rng, n, *cells, 2)
                .into_iter()
                .map(|v| ((v - above) / soft).clamp(0.0, 1.0))
                .collect()
        }
        (Mask::Expr { value, .. }, _) => match expr::parse(value) {
            Ok(e) => e.draw(&Inputs::new(rng, img)),
            Err(_) => vec![0.0; len],
        },
        (_, None) => vec![0.0; len],
    };
    if mask.inverted() {
        out.iter_mut().for_each(|v| *v = 1.0 - *v);
    }
    out
}

/// The pixels of each cell within `width` of another cell or a gap.
fn near_edge(cells: &[u32], n: u32, width: u32) -> Vec<bool> {
    let around = |i: usize| {
        let (x, y) = (i as u32 % n, i as u32 / n);
        [(0, n - 1), (n - 1, 0), (0, 1), (1, 0)]
            .map(|(dx, dy)| ((y + dy) % n * n + (x + dx) % n) as usize)
    };
    let mut near: Vec<bool> = (0..cells.len())
        .map(|i| cells[i] != NONE && around(i).iter().any(|j| cells[*j] != cells[i]))
        .collect();
    for _ in 1..width {
        let last = near.clone();
        for i in 0..cells.len() {
            near[i] = last[i]
                || cells[i] != NONE && around(i).iter().any(|j| last[*j] && cells[*j] == cells[i]);
        }
    }
    near
}

#[cfg(test)]
mod tests {
    use super::super::recipe::{validate, TextureRecipe};
    use super::super::render;
    use super::*;
    use serde_json::json;

    const WHITE: [u8; 4] = [255, 255, 255, 255];

    /// Grey stones in black mortar on a mid-grey base, then `over`.
    fn stones_then(over: Value) -> TextureRecipe {
        recipe(json!([
            { "type": "stones", "cells": 4, "gap": 1, "colors": ["#808080"], "mortar": "#000000" },
            over
        ]))
    }

    fn recipe(layers: Value) -> TextureRecipe {
        serde_json::from_value(json!({
            "base": { "ramp": ["#808080", "#808080"] }, "layers": layers
        }))
        .unwrap()
    }

    fn draw(r: &TextureRecipe, n: u32) -> RgbaImage {
        render(r, n, 5, 1, &[]).unwrap().remove(0)
    }

    /// A layer that paints every pixel white.
    fn white(mix: Value) -> Value {
        let mut l = json!({ "type": "grid", "step": 2, "width": 4, "color": "#ffffff" });
        l.as_object_mut()
            .unwrap()
            .extend(mix.as_object().unwrap().clone());
        l
    }

    fn plain() -> RgbaImage {
        draw(&stones_then(white(json!({ "opacity": 0 }))), 32)
    }

    #[test]
    fn default_values_draw_what_leaving_them_out_draws() {
        let l = json!({ "type": "speckle", "color": "#ffffff", "amount": 0.3 });
        let mut said = l.clone();
        said["opacity"] = json!(1);
        said["blend"] = json!("normal");
        said["warp"] = json!(0);
        assert_eq!(draw(&stones_then(l), 32), draw(&stones_then(said), 32));
    }

    #[test]
    fn opacity_and_blend_mix_with_what_is_under() {
        let at = |over: Value| draw(&recipe(json!([over])), 32).get_pixel(3, 3).0[0];
        assert_eq!(at(white(json!({ "opacity": 0.5 }))), 192);
        let grey = |blend: &str| {
            let mut l = white(json!({ "blend": blend }));
            l["color"] = json!("#404040");
            at(l)
        };
        assert_eq!(grey("normal"), 0x40);
        assert_eq!(grey("multiply"), 32);
        assert_eq!(grey("screen"), 160);
        assert_eq!(grey("add"), 0xc0);
        assert!(grey("overlay") < 0x80);
    }

    #[test]
    fn a_gaps_mask_paints_only_the_mortar_and_its_inverse_only_the_stones() {
        let before = plain();
        let gaps = draw(
            &stones_then(white(json!({ "mask": { "in": "gaps", "of": 0 } }))),
            32,
        );
        let stones = draw(
            &stones_then(white(
                json!({ "mask": { "in": "gaps", "of": 0, "invert": true } }),
            )),
            32,
        );
        let mut mortar = 0;
        for (i, b) in before.pixels().enumerate() {
            let (x, y) = (i as u32 % 32, i as u32 / 32);
            let is_mortar = b.0[0] == 0;
            mortar += is_mortar as u32;
            assert_eq!(gaps.get_pixel(x, y).0 == WHITE, is_mortar);
            assert_eq!(stones.get_pixel(x, y).0 == WHITE, !is_mortar);
        }
        assert!(mortar > 0);
    }

    #[test]
    fn a_share_picks_whole_cells_and_a_bigger_share_keeps_them() {
        let bricks = json!({ "type": "bricks", "w": 8, "h": 8, "gap": 1, "offset": false,
            "colors": ["#808080"], "mortar": "#000000" });
        let picked = |share: f32| -> Vec<bool> {
            let mask = json!({ "mask": { "in": "cells", "of": 0, "share": share } });
            let img = draw(&recipe(json!([bricks, white(mask)])), 32);
            (0..16)
                .map(|i| {
                    let brick: Vec<bool> = (1..8)
                        .flat_map(|dx| (1..8).map(move |dy| (dx, dy)))
                        .map(|(dx, dy)| img.get_pixel(i % 4 * 8 + dx, i / 4 * 8 + dy).0 == WHITE)
                        .collect();
                    assert!(brick.iter().all(|p| *p == brick[0]), "brick {i} is split");
                    brick[0]
                })
                .collect()
        };
        let (some, more) = (picked(0.4), picked(0.7));
        let count = |v: &[bool]| v.iter().filter(|p| **p).count();
        assert!((1..16).contains(&count(&some)), "{}", count(&some));
        assert!(count(&more) > count(&some));
        assert!(some.iter().zip(&more).all(|(a, b)| !a || *b));
        assert_eq!(count(&picked(1.0)), 16);
    }

    #[test]
    fn an_edges_mask_is_a_band_inside_each_cell() {
        let bricks = json!({ "type": "bricks", "w": 16, "h": 16, "gap": 1, "offset": false,
            "colors": ["#808080"], "mortar": "#000000" });
        let mask = json!({ "mask": { "in": "edges", "of": 0, "width": 2 } });
        let img = draw(&recipe(json!([bricks, white(mask)])), 32);
        for (x, y, p) in img.enumerate_pixels() {
            let (dx, dy) = (x % 16, y % 16);
            let inside = dx > 0 && dy > 0;
            let band = inside && (dx <= 2 || dy <= 2 || dx >= 14 || dy >= 14);
            assert_eq!(p.0 == WHITE, band, "{x},{y}");
        }
    }

    #[test]
    fn a_warp_moves_the_cells_with_the_picture() {
        let r = recipe(json!([
            { "type": "grid", "step": 8, "color": "#000000", "warp": 0.8 },
            white(json!({ "mask": { "in": "gaps", "of": 0 } }))
        ]));
        // Every bent line is painted over: no black is left.
        let img = draw(&r, 32);
        assert!(img.pixels().all(|p| p.0[0] != 0));
        assert!(img.pixels().any(|p| p.0 == WHITE));
        let straight = recipe(json!([{ "type": "grid", "step": 8, "color": "#ffffff" }]));
        assert_ne!(img, draw(&straight, 32));
    }

    #[test]
    fn a_mask_or_a_warp_moves_no_later_layer() {
        let with = |mix: Value| {
            let mut l =
                json!({ "type": "blotches", "color": "#808080", "cells": 5, "threshold": 0.5 });
            l.as_object_mut()
                .unwrap()
                .extend(mix.as_object().unwrap().clone());
            draw(
                &recipe(json!([l, { "type": "speckle", "color": "#ffffff", "amount": 0.1 }])),
                32,
            )
        };
        let noise = json!({ "mask": { "in": "noise", "cells": 4, "above": 0.5, "soft": 0.2 } });
        assert_eq!(with(json!({})), with(noise));
        assert_eq!(with(json!({})), with(json!({ "warp": 1 })));
    }

    #[test]
    fn says_which_mix_field_is_wrong() {
        let refused = |over: Value| {
            let r: Result<TextureRecipe, _> = serde_json::from_value(json!({
                "base": { "ramp": ["#808080", "#808080"] },
                "layers": [
                    { "type": "speckle", "color": "#ffffff", "amount": 0.1 },
                    { "type": "herringbone", "w": 4, "gap": 0, "colors": ["#808080"],
                      "mortar": "#000000" },
                    over
                ]
            }));
            match r {
                Ok(r) => validate(&r).unwrap_err(),
                Err(e) => e.to_string(),
            }
        };
        let mask = |m: Value| refused(white(json!({ "mask": m })));
        for (said, names) in [
            (refused(white(json!({ "opacity": 2 }))), "layers[2].opacity"),
            (refused(white(json!({ "warp": -1 }))), "layers[2].warp"),
            (refused(white(json!({ "blend": "burn" }))), "burn"),
            (refused(white(json!({ "opasity": 1 }))), "opacity, blend"),
            (mask(json!({ "in": "gaps", "of": 2 })), "layers[2].mask.of"),
            (
                mask(json!({ "in": "cells", "of": 0 })),
                "layer 0 has no bricks",
            ),
            (
                mask(json!({ "in": "gaps", "of": 1 })),
                "layer 1 has no gaps",
            ),
            (
                mask(json!({ "in": "cells", "of": 1, "share": 3 })),
                "mask.share",
            ),
            (
                mask(json!({ "in": "edges", "of": 1, "width": 9 })),
                "mask.width",
            ),
            (
                mask(json!({ "in": "noise", "cells": 2, "above": 0.5 })),
                "mask.cells",
            ),
            (mask(json!({ "in": "gaps", "of": 1, "size": 1 })), "size"),
        ] {
            assert!(said.contains(names), "{said} should name {names}");
        }
    }

    #[test]
    fn a_recipe_reads_back_as_it_was_written() {
        let r = stones_then(white(json!({
            "opacity": 0.5, "blend": "screen", "mask": { "in": "gaps", "of": 0 }
        })));
        let written = serde_json::to_value(&r).unwrap();
        assert_eq!(written["layers"][1]["blend"], "screen");
        assert_eq!(written["layers"][1]["type"], "grid");
        assert!(written["layers"][0].get("opacity").is_none());
        let again: TextureRecipe = serde_json::from_value(written).unwrap();
        assert_eq!(draw(&again, 32), draw(&r, 32));
    }
}
