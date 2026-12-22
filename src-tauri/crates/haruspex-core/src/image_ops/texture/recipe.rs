//! A texture recipe: a base material and a list of layers over it.
//!
//! The vocabulary is fixed on purpose. A model writes these, and a recipe it
//! can only build from layers that wrap at the tile edge is a texture that
//! cannot fail to tile, whatever it asked for. Positions and sizes are in the
//! pixels of a 32-pixel tile and are scaled to the size rendered.

use serde::{Deserialize, Serialize};

use super::expr;
use super::mix::{self, LayerEntry};

/// The tile size positions and sizes are written for.
pub const DESIGN_SIZE: f32 = 32.0;

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TextureRecipe {
    pub base: BaseLayer,
    #[serde(default)]
    pub layers: Vec<LayerEntry>,
    /// A darker band along the bottom, for walls drawn with a front face.
    /// Absent for a flat, top-down tile.
    #[serde(default)]
    #[ts(optional)]
    pub wall_face: Option<WallFace>,
    /// Smooth style: how deep its shading and its normal map look, 0 to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub depth: Option<f32>,
}

/// The material itself: noise mapped onto a ramp of shades, dark to light.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct BaseLayer {
    /// 2 to 8 colours, `#rrggbb`, darkest first.
    pub ramp: Vec<String>,
    /// Noise cells across the tile: 2 is broad patches, 8 is fine grain.
    #[serde(default = "default_cells")]
    #[ts(optional)]
    pub cells: Option<u32>,
    #[serde(default = "default_octaves")]
    #[ts(optional)]
    pub octaves: Option<u32>,
    /// Ordered dithering between shades. Off gives flat bands.
    #[serde(default = "default_true")]
    #[ts(optional)]
    pub dither: Option<bool>,
    /// The noise's shape; soft when left out.
    #[serde(default)]
    #[ts(optional)]
    pub noise: Option<BaseNoise>,
    #[serde(default)]
    #[ts(optional)]
    pub stretch: Option<Stretch>,
    /// 0 to 1: how much of the broad light and dark areas to take out, so no
    /// spot shows in every copy. Fine detail stays.
    #[serde(default)]
    #[ts(optional)]
    pub even: Option<f32>,
    /// Smooth style: how bumpy it is, 0 to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub relief: Option<f32>,
    /// Smooth style: 0 is a mirror, 1 is chalk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub roughness: Option<f32>,
    /// Smooth style: 1 is bare metal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub metalness: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum BaseNoise {
    /// Smooth clouds.
    Soft,
    /// Sharp light ridges: rock, veins.
    Ridged,
    /// Soft clumps with dark creases between: turf, mud, snow.
    Billow,
    /// Rounded lumps, one to a cell: pebbled ground.
    Cellular,
}

/// Noise drawn out along one axis: sand ripples, wood, strata.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct Stretch {
    pub axis: Axis,
    /// How many times longer than wide, a whole number so it wraps.
    pub by: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ScatterShape {
    Leaf,
    Petal,
    Twig,
    Chip,
}

fn default_cells() -> Option<u32> {
    Some(4)
}
fn default_octaves() -> Option<u32> {
    Some(3)
}
fn default_true() -> Option<bool> {
    Some(true)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Axis {
    /// A line running left to right.
    X,
    /// A line running top to bottom.
    Y,
}

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub enum Layer {
    /// Single pixels scattered at random: grit, gravel, flecks.
    Speckle { color: String, amount: f32 },
    /// Thin lines along the borders of irregular cells: cracked asphalt,
    /// dried mud, flagstones. `coverage` 0 cracks everywhere, 1 nowhere.
    Cracks {
        color: String,
        cells: u32,
        coverage: f32,
        #[serde(default = "default_crack_width")]
        #[ts(optional)]
        width: Option<f32>,
        /// 0 to 1: how deeply the cracks look cut in, lit from the top left.
        #[serde(default)]
        #[ts(optional)]
        relief: Option<f32>,
    },
    /// Irregular patches: stains, moss, puddles, bare earth. Higher
    /// `threshold` means fewer, smaller patches.
    Blotches {
        color: String,
        cells: u32,
        threshold: f32,
        /// 0 to 1: how raised the patches look, lit from the top left.
        #[serde(default)]
        #[ts(optional)]
        relief: Option<f32>,
    },
    /// Bricks or blocks in rows, each a random one of `colors`, with mortar.
    Bricks {
        w: f32,
        h: f32,
        gap: f32,
        offset: bool,
        colors: Vec<String>,
        mortar: String,
        /// 0 to 1: how raised the bricks look, lit from the top left.
        #[serde(default)]
        #[ts(optional)]
        relief: Option<f32>,
        /// 0 to 1: how much each brick's shade differs from its colour.
        #[serde(default)]
        #[ts(optional)]
        jitter: Option<f32>,
    },
    /// A painted line, solid or dashed: lane markings, parking bays.
    Stripes {
        axis: Axis,
        pos: f32,
        width: f32,
        #[serde(default)]
        #[ts(optional)]
        dash: Option<[f32; 2]>,
        color: String,
        #[serde(default)]
        #[ts(optional)]
        wear: Option<f32>,
    },
    /// Wavy highlight lines: water. `freq` is waves down a 32-pixel tile.
    Waves {
        color: String,
        freq: u32,
        threshold: f32,
    },
    /// Straight seams on a square grid: floor tiles, panels, grates.
    Grid {
        step: f32,
        #[serde(default = "default_one")]
        #[ts(optional)]
        width: Option<f32>,
        color: String,
    },
    /// Boards in rows along `axis`, their ends staggered row to row: wood
    /// floors, decks, bridges. `grain` darkens streaks along each board.
    Planks {
        axis: Axis,
        w: f32,
        len: f32,
        gap: f32,
        colors: Vec<String>,
        seam: String,
        #[serde(default)]
        #[ts(optional)]
        grain: Option<f32>,
        #[serde(default)]
        #[ts(optional)]
        relief: Option<f32>,
        #[serde(default)]
        #[ts(optional)]
        jitter: Option<f32>,
    },
    /// Irregular rounded stones with mortar between: cobbles, pebbles,
    /// dry-stone walls. `cells` stones across the tile.
    Stones {
        cells: u32,
        gap: f32,
        colors: Vec<String>,
        mortar: String,
        #[serde(default)]
        #[ts(optional)]
        relief: Option<f32>,
        #[serde(default)]
        #[ts(optional)]
        jitter: Option<f32>,
    },
    /// Pointy-topped hexagons `size` across: hex paving, honeycomb.
    Hex {
        size: f32,
        gap: f32,
        colors: Vec<String>,
        mortar: String,
        #[serde(default)]
        #[ts(optional)]
        relief: Option<f32>,
        #[serde(default)]
        #[ts(optional)]
        jitter: Option<f32>,
    },
    /// 2:1 bricks at right angles, `w` the short side: herringbone paths,
    /// parquet.
    Herringbone {
        w: f32,
        gap: f32,
        colors: Vec<String>,
        mortar: String,
        #[serde(default)]
        #[ts(optional)]
        relief: Option<f32>,
        #[serde(default)]
        #[ts(optional)]
        jitter: Option<f32>,
    },
    /// Clumps of short upright blades: grass, reeds, weeds through gravel.
    /// `light` tips each blade.
    Tufts {
        color: String,
        #[serde(default)]
        #[ts(optional)]
        light: Option<String>,
        density: f32,
        height: f32,
    },
    /// A light top-left and dark bottom-right edge on each grid cell, so
    /// tiles or plates look raised.
    Bevel {
        step: f32,
        light: String,
        dark: String,
    },
    /// Separate rounded stones about `size` across with bare ground between,
    /// `cells` places for one across the tile: pebbled paths, rubble.
    Pebbles {
        cells: u32,
        size: f32,
        amount: f32,
        colors: Vec<String>,
        #[serde(default)]
        #[ts(optional)]
        relief: Option<f32>,
        #[serde(default)]
        #[ts(optional)]
        jitter: Option<f32>,
    },
    /// Small flat shapes at every angle: fallen leaves, petals, twigs.
    Scatter {
        shape: ScatterShape,
        colors: Vec<String>,
        amount: f32,
        size: f32,
    },
    /// A full cover of grass. `colors` run from a blade's root to its tip.
    Blades {
        colors: Vec<String>,
        density: f32,
        height: f32,
        #[serde(default)]
        #[ts(optional)]
        lean: Option<f32>,
    },
    /// A pattern from a formula, for what no other layer covers: see
    /// `expr.rs`. `value`, 0 to 1, picks from `ramp`.
    Expr {
        #[serde(deserialize_with = "expr::written")]
        value: String,
        ramp: Vec<String>,
        /// Another formula: how much of the layer shows, 0 to 1.
        #[serde(default, deserialize_with = "expr::written_maybe")]
        #[ts(optional)]
        cover: Option<String>,
        /// Another: how high it stands in the smooth style, 0 to 1.
        #[serde(
            default,
            deserialize_with = "expr::written_maybe",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        height: Option<String>,
    },
}

fn default_crack_width() -> Option<f32> {
    Some(0.8)
}
fn default_one() -> Option<f32> {
    Some(1.0)
}

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct WallFace {
    /// Rows of the face, in 32-pixel-tile pixels.
    pub height: f32,
    /// How dark the face is, 0 (black) to 1 (unchanged).
    pub shade: f32,
}

/// `#rrggbb` (or `rrggbb`) to RGB.
pub fn parse_color(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn color(field: &str, s: &str) -> Result<[u8; 3], String> {
    parse_color(s).ok_or_else(|| format!("{field}: \"{s}\" is not a #rrggbb colour."))
}

pub(super) fn range(field: &str, v: f32, lo: f32, hi: f32) -> Result<(), String> {
    if v.is_finite() && v >= lo && v <= hi {
        Ok(())
    } else {
        Err(format!("{field}: {v} is outside {lo}–{hi}."))
    }
}

/// 1 to 6 colours, each `#rrggbb`.
fn palette(field: &str, colors: &[String]) -> Result<(), String> {
    if colors.is_empty() || colors.len() > 6 {
        return Err(format!("{field}: give 1 to 6 colours."));
    }
    for (k, c) in colors.iter().enumerate() {
        color(&format!("{field}[{k}]"), c)?;
    }
    Ok(())
}

/// `least` to 8 colours, each `#rrggbb`.
fn ramp(field: &str, colors: &[String], least: usize) -> Result<(), String> {
    if !(least..=8).contains(&colors.len()) {
        return Err(format!(
            "{field}: give {least} to 8 colours, darkest first."
        ));
    }
    for (i, c) in colors.iter().enumerate() {
        color(&format!("{field}[{i}]"), c)?;
    }
    Ok(())
}

/// A formula that can be read.
pub(super) fn formula(field: &str, text: &str) -> Result<(), String> {
    expr::parse(text)
        .map(|_| ())
        .map_err(|e| format!("{field}: {e}"))
}

/// An optional 0-to-1 strength, checked when given.
pub(super) fn unit(field: &str, v: Option<f32>) -> Result<(), String> {
    v.map_or(Ok(()), |v| range(field, v, 0.0, 1.0))
}

pub(super) fn range_u(field: &str, v: u32, lo: u32, hi: u32) -> Result<(), String> {
    range(field, v as f32, lo as f32, hi as f32)
}

/// Refuse anything the renderer would have to guess at, naming the field. The
/// message goes back to the model that wrote the recipe, so it says what is
/// wrong rather than that something is.
pub fn validate(r: &TextureRecipe) -> Result<(), String> {
    let b = &r.base;
    ramp("base.ramp", &b.ramp, 2)?;
    range_u("base.cells", b.cells.unwrap_or(4), 1, 16)?;
    range_u("base.octaves", b.octaves.unwrap_or(3), 1, 4)?;
    range_u("base.stretch.by", b.stretch.map_or(1, |s| s.by), 1, 8)?;
    unit("base.even", b.even)?;
    unit("base.relief", b.relief)?;
    unit("base.roughness", b.roughness)?;
    unit("base.metalness", b.metalness)?;
    unit("depth", r.depth)?;
    if r.layers.len() > 8 {
        return Err("layers: at most 8.".into());
    }
    for (i, l) in r.layers.iter().enumerate() {
        let p = |f: &str| format!("layers[{i}].{f}");
        mix::validate(i, &r.layers)?;
        match &l.layer {
            Layer::Speckle { color: c, amount } => {
                color(&p("color"), c)?;
                range(&p("amount"), *amount, 0.0, 0.5)?;
            }
            Layer::Cracks {
                color: c,
                cells,
                coverage,
                width,
                relief,
            } => {
                color(&p("color"), c)?;
                range_u(&p("cells"), *cells, 1, 12)?;
                range(&p("coverage"), *coverage, 0.0, 1.0)?;
                range(&p("width"), width.unwrap_or(0.8), 0.2, 4.0)?;
                unit(&p("relief"), *relief)?;
            }
            Layer::Blotches {
                color: c,
                cells,
                threshold,
                relief,
            } => {
                color(&p("color"), c)?;
                range_u(&p("cells"), *cells, 1, 16)?;
                range(&p("threshold"), *threshold, 0.0, 1.0)?;
                unit(&p("relief"), *relief)?;
            }
            Layer::Bricks {
                w,
                h,
                gap,
                colors,
                mortar,
                relief,
                jitter,
                ..
            } => {
                range(&p("w"), *w, 2.0, DESIGN_SIZE)?;
                range(&p("h"), *h, 2.0, DESIGN_SIZE)?;
                range(&p("gap"), *gap, 0.0, 4.0)?;
                if colors.is_empty() || colors.len() > 6 {
                    return Err(format!("{}: give 1 to 6 colours.", p("colors")));
                }
                for (k, c) in colors.iter().enumerate() {
                    color(&format!("{}[{k}]", p("colors")), c)?;
                }
                color(&p("mortar"), mortar)?;
                unit(&p("relief"), *relief)?;
                unit(&p("jitter"), *jitter)?;
            }
            Layer::Stripes {
                pos,
                width,
                dash,
                color: c,
                wear,
                ..
            } => {
                range(&p("pos"), *pos, 0.0, DESIGN_SIZE - 1.0)?;
                range(&p("width"), *width, 1.0, DESIGN_SIZE / 2.0)?;
                if let Some([on, off]) = dash {
                    range(&p("dash[0]"), *on, 1.0, DESIGN_SIZE)?;
                    range(&p("dash[1]"), *off, 1.0, DESIGN_SIZE)?;
                }
                color(&p("color"), c)?;
                range(&p("wear"), wear.unwrap_or(0.0), 0.0, 0.9)?;
            }
            Layer::Waves {
                color: c,
                freq,
                threshold,
            } => {
                color(&p("color"), c)?;
                range_u(&p("freq"), *freq, 1, 16)?;
                range(&p("threshold"), *threshold, -1.0, 1.0)?;
            }
            Layer::Grid {
                step,
                width,
                color: c,
            } => {
                range(&p("step"), *step, 2.0, DESIGN_SIZE)?;
                range(&p("width"), width.unwrap_or(1.0), 1.0, 4.0)?;
                color(&p("color"), c)?;
            }
            Layer::Planks {
                w,
                len,
                gap,
                colors,
                seam,
                grain,
                relief,
                jitter,
                ..
            } => {
                range(&p("w"), *w, 2.0, 16.0)?;
                range(&p("len"), *len, 4.0, DESIGN_SIZE)?;
                range(&p("gap"), *gap, 0.0, 2.0)?;
                palette(&p("colors"), colors)?;
                color(&p("seam"), seam)?;
                unit(&p("grain"), *grain)?;
                unit(&p("relief"), *relief)?;
                unit(&p("jitter"), *jitter)?;
            }
            Layer::Stones {
                cells,
                gap,
                colors,
                mortar,
                relief,
                jitter,
            } => {
                range_u(&p("cells"), *cells, 2, 12)?;
                range(&p("gap"), *gap, 0.0, 3.0)?;
                palette(&p("colors"), colors)?;
                color(&p("mortar"), mortar)?;
                unit(&p("relief"), *relief)?;
                unit(&p("jitter"), *jitter)?;
            }
            Layer::Hex {
                size,
                gap,
                colors,
                mortar,
                relief,
                jitter,
            } => {
                range(&p("size"), *size, 4.0, DESIGN_SIZE)?;
                range(&p("gap"), *gap, 0.0, 2.0)?;
                palette(&p("colors"), colors)?;
                color(&p("mortar"), mortar)?;
                unit(&p("relief"), *relief)?;
                unit(&p("jitter"), *jitter)?;
            }
            Layer::Herringbone {
                w,
                gap,
                colors,
                mortar,
                relief,
                jitter,
            } => {
                range(&p("w"), *w, 2.0, 8.0)?;
                range(&p("gap"), *gap, 0.0, 2.0)?;
                palette(&p("colors"), colors)?;
                color(&p("mortar"), mortar)?;
                unit(&p("relief"), *relief)?;
                unit(&p("jitter"), *jitter)?;
            }
            Layer::Tufts {
                color: c,
                light,
                density,
                height,
            } => {
                color(&p("color"), c)?;
                if let Some(l) = light {
                    color(&p("light"), l)?;
                }
                range(&p("density"), *density, 0.01, 0.3)?;
                range(&p("height"), *height, 1.0, 6.0)?;
            }
            Layer::Bevel { step, light, dark } => {
                range(&p("step"), *step, 4.0, DESIGN_SIZE)?;
                color(&p("light"), light)?;
                color(&p("dark"), dark)?;
            }
            Layer::Pebbles {
                cells,
                size,
                amount,
                colors,
                relief,
                jitter,
            } => {
                range_u(&p("cells"), *cells, 3, 12)?;
                range(&p("size"), *size, 1.0, 6.0)?;
                range(&p("amount"), *amount, 0.0, 1.0)?;
                palette(&p("colors"), colors)?;
                unit(&p("relief"), *relief)?;
                unit(&p("jitter"), *jitter)?;
            }
            Layer::Scatter {
                colors,
                amount,
                size,
                ..
            } => {
                palette(&p("colors"), colors)?;
                range(&p("amount"), *amount, 0.0, 1.0)?;
                range(&p("size"), *size, 1.0, 6.0)?;
            }
            Layer::Blades {
                colors,
                density,
                height,
                lean,
            } => {
                palette(&p("colors"), colors)?;
                if !(2..=4).contains(&colors.len()) {
                    return Err(format!(
                        "{}: give 2 to 4 colours, from root to tip.",
                        p("colors")
                    ));
                }
                range(&p("density"), *density, 0.0, 1.0)?;
                range(&p("height"), *height, 2.0, 8.0)?;
                range(&p("lean"), lean.unwrap_or(0.0), -1.0, 1.0)?;
            }
            Layer::Expr {
                value,
                ramp: colors,
                cover,
                height,
            } => {
                formula(&p("value"), value)?;
                if let Some(height) = height {
                    formula(&p("height"), height)?;
                }
                ramp(&p("ramp"), colors, 1)?;
                if let Some(cover) = cover {
                    formula(&p("cover"), cover)?;
                }
            }
        }
    }
    if let Some(f) = &r.wall_face {
        range("wall_face.height", f.height, 1.0, DESIGN_SIZE / 2.0)?;
        range("wall_face.shade", f.shade, 0.0, 1.0)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(layers: Vec<Layer>) -> TextureRecipe {
        TextureRecipe {
            base: BaseLayer {
                ramp: vec!["#202020".into(), "#808080".into()],
                cells: Some(4),
                octaves: Some(3),
                dither: Some(true),
                noise: None,
                stretch: None,
                even: None,
                relief: None,
                roughness: None,
                metalness: None,
            },
            layers: layers.into_iter().map(Into::into).collect(),
            wall_face: None,
            depth: None,
        }
    }

    fn err_of(r: &TextureRecipe) -> String {
        validate(r).expect_err("expected the recipe to be refused")
    }

    #[test]
    fn parse_color_accepts_six_hex_digits_with_or_without_hash() {
        assert_eq!(parse_color("#ff8000"), Some([255, 128, 0]));
        assert_eq!(parse_color("FF8000"), Some([255, 128, 0]));
        assert_eq!(parse_color("  #0a0B0c "), Some([10, 11, 12]));
        assert_eq!(parse_color("#000000"), Some([0, 0, 0]));
        assert_eq!(parse_color("#ffffff"), Some([255, 255, 255]));
    }

    #[test]
    fn parse_color_rejects_malformed_strings() {
        for bad in [
            "", "#", "#12", "#123", "#12345", "#1234567", "#gggggg", "#12345g", "red", "12 345",
            "#+12345", "#-12345", "#ff80 0",
        ] {
            assert_eq!(parse_color(bad), None, "{bad:?} should be refused");
        }
        // Multi-byte characters must not slip past a byte-length check.
        assert_eq!(parse_color("#ééé"), None);
    }

    #[test]
    fn validate_accepts_a_recipe_using_every_layer() {
        let r = recipe(vec![
            Layer::Speckle {
                color: "#111111".into(),
                amount: 0.5,
            },
            Layer::Cracks {
                color: "#111111".into(),
                cells: 12,
                coverage: 0.0,
                width: None,
                relief: None,
            },
            Layer::Blotches {
                color: "#111111".into(),
                cells: 1,
                threshold: 1.0,
                relief: None,
            },
            Layer::Bricks {
                w: 8.0,
                h: DESIGN_SIZE,
                gap: 0.0,
                offset: true,
                colors: vec!["#aa0000".into(); 6],
                mortar: "#cccccc".into(),
                relief: None,
                jitter: None,
            },
            Layer::Stripes {
                axis: Axis::X,
                pos: DESIGN_SIZE - 1.0,
                width: DESIGN_SIZE / 2.0,
                dash: Some([1.0, DESIGN_SIZE]),
                color: "#ffff00".into(),
                wear: Some(0.9),
            },
            Layer::Waves {
                color: "#0000ff".into(),
                freq: 16,
                threshold: -1.0,
            },
            Layer::Grid {
                step: 2.0,
                width: None,
                color: "#333333".into(),
            },
            Layer::Bevel {
                step: 4.0,
                light: "#eeeeee".into(),
                dark: "#111111".into(),
            },
        ]);
        let mut r = r;
        r.wall_face = Some(WallFace {
            height: 1.0,
            shade: 0.0,
        });
        validate(&r).unwrap();
    }

    #[test]
    fn validate_checks_the_base() {
        let mut r = recipe(vec![]);
        r.base.ramp = vec!["#000000".into()];
        assert!(err_of(&r).starts_with("base.ramp: give 2 to 8"));
        r.base.ramp = vec!["#000000".into(); 9];
        assert!(err_of(&r).starts_with("base.ramp: give 2 to 8"));
        r.base.ramp = vec!["#000000".into(), "#12".into()];
        assert!(err_of(&r).starts_with("base.ramp[1]:"));

        let mut r = recipe(vec![]);
        r.base.cells = Some(0);
        assert!(err_of(&r).starts_with("base.cells:"));
        r.base.cells = Some(17);
        assert!(err_of(&r).starts_with("base.cells:"));

        let mut r = recipe(vec![]);
        r.base.octaves = Some(5);
        assert!(err_of(&r).starts_with("base.octaves:"));
        r.base.octaves = None; // defaults to 3
        validate(&r).unwrap();
    }

    #[test]
    fn validate_caps_the_layer_count() {
        let speckle = Layer::Speckle {
            color: "#111111".into(),
            amount: 0.1,
        };
        validate(&recipe(vec![speckle.clone(); 8])).unwrap();
        assert_eq!(err_of(&recipe(vec![speckle; 9])), "layers: at most 8.");
    }

    #[test]
    fn validate_names_the_out_of_range_layer_field() {
        let mut cases: Vec<(Layer, &str)> = vec![
            (
                Layer::Speckle {
                    color: "#111111".into(),
                    amount: 0.51,
                },
                "layers[0].amount:",
            ),
            (
                Layer::Speckle {
                    color: "#111111".into(),
                    amount: f32::NAN,
                },
                "layers[0].amount:",
            ),
            (
                Layer::Speckle {
                    color: "111".into(),
                    amount: 0.1,
                },
                "layers[0].color:",
            ),
            (
                Layer::Cracks {
                    color: "#111111".into(),
                    cells: 13,
                    coverage: 0.5,
                    width: None,
                    relief: None,
                },
                "layers[0].cells:",
            ),
            (
                Layer::Cracks {
                    color: "#111111".into(),
                    cells: 4,
                    coverage: 0.5,
                    width: Some(0.1),
                    relief: None,
                },
                "layers[0].width:",
            ),
            (
                Layer::Blotches {
                    color: "#111111".into(),
                    cells: 4,
                    threshold: 1.1,
                    relief: None,
                },
                "layers[0].threshold:",
            ),
            (
                Layer::Bricks {
                    w: 1.0,
                    h: 4.0,
                    gap: 1.0,
                    offset: false,
                    colors: vec!["#111111".into()],
                    mortar: "#222222".into(),
                    relief: None,
                    jitter: None,
                },
                "layers[0].w:",
            ),
            (
                Layer::Bricks {
                    w: 4.0,
                    h: 4.0,
                    gap: 1.0,
                    offset: false,
                    colors: vec![],
                    mortar: "#222222".into(),
                    relief: None,
                    jitter: None,
                },
                "layers[0].colors: give 1 to 6",
            ),
            (
                Layer::Bricks {
                    w: 4.0,
                    h: 4.0,
                    gap: 1.0,
                    offset: false,
                    colors: vec!["#111111".into(), "#gggggg".into()],
                    mortar: "#222222".into(),
                    relief: None,
                    jitter: None,
                },
                "layers[0].colors[1]:",
            ),
            (
                Layer::Bricks {
                    w: 4.0,
                    h: 4.0,
                    gap: 1.0,
                    offset: false,
                    colors: vec!["#111111".into()],
                    mortar: "nope".into(),
                    relief: None,
                    jitter: None,
                },
                "layers[0].mortar:",
            ),
            (
                Layer::Stripes {
                    axis: Axis::Y,
                    pos: DESIGN_SIZE,
                    width: 2.0,
                    dash: None,
                    color: "#111111".into(),
                    wear: None,
                },
                "layers[0].pos:",
            ),
            (
                Layer::Stripes {
                    axis: Axis::Y,
                    pos: 0.0,
                    width: 2.0,
                    dash: Some([0.5, 2.0]),
                    color: "#111111".into(),
                    wear: None,
                },
                "layers[0].dash[0]:",
            ),
            (
                Layer::Stripes {
                    axis: Axis::Y,
                    pos: 0.0,
                    width: 2.0,
                    dash: None,
                    color: "#111111".into(),
                    wear: Some(0.95),
                },
                "layers[0].wear:",
            ),
            (
                Layer::Waves {
                    color: "#111111".into(),
                    freq: 0,
                    threshold: 0.0,
                },
                "layers[0].freq:",
            ),
            (
                Layer::Grid {
                    step: 2.0,
                    width: Some(5.0),
                    color: "#111111".into(),
                },
                "layers[0].width:",
            ),
            (
                Layer::Bevel {
                    step: 3.0,
                    light: "#ffffff".into(),
                    dark: "#000000".into(),
                },
                "layers[0].step:",
            ),
        ];
        cases.push((
            Layer::Bricks {
                w: 4.0,
                h: 4.0,
                gap: 1.0,
                offset: false,
                colors: vec!["#111111".into()],
                mortar: "#222222".into(),
                relief: Some(1.1),
                jitter: None,
            },
            "layers[0].relief:",
        ));
        cases.push((
            Layer::Bricks {
                w: 4.0,
                h: 4.0,
                gap: 1.0,
                offset: false,
                colors: vec!["#111111".into()],
                mortar: "#222222".into(),
                relief: None,
                jitter: Some(-0.1),
            },
            "layers[0].jitter:",
        ));
        cases.push((
            Layer::Cracks {
                color: "#111111".into(),
                cells: 4,
                coverage: 0.5,
                width: None,
                relief: Some(2.0),
            },
            "layers[0].relief:",
        ));
        cases.push((
            Layer::Planks {
                axis: Axis::X,
                w: 1.0,
                len: 8.0,
                gap: 1.0,
                colors: vec!["#111111".into()],
                seam: "#222222".into(),
                grain: None,
                relief: None,
                jitter: None,
            },
            "layers[0].w:",
        ));
        cases.push((
            Layer::Stones {
                cells: 13,
                gap: 1.0,
                colors: vec!["#111111".into()],
                mortar: "#222222".into(),
                relief: None,
                jitter: None,
            },
            "layers[0].cells:",
        ));
        cases.push((
            Layer::Hex {
                size: 8.0,
                gap: 1.0,
                colors: vec![],
                mortar: "#222222".into(),
                relief: None,
                jitter: None,
            },
            "layers[0].colors: give 1 to 6",
        ));
        cases.push((
            Layer::Herringbone {
                w: 9.0,
                gap: 1.0,
                colors: vec!["#111111".into()],
                mortar: "#222222".into(),
                relief: None,
                jitter: None,
            },
            "layers[0].w:",
        ));
        cases.push((
            Layer::Tufts {
                color: "#111111".into(),
                light: Some("green".into()),
                density: 0.1,
                height: 3.0,
            },
            "layers[0].light:",
        ));
        cases.push((
            Layer::Tufts {
                color: "#111111".into(),
                light: None,
                density: 0.5,
                height: 3.0,
            },
            "layers[0].density:",
        ));
        for (layer, want) in cases {
            let msg = err_of(&recipe(vec![layer]));
            assert!(msg.starts_with(want), "{msg:?} should start with {want:?}");
        }
    }

    #[test]
    fn validate_names_what_is_wrong_with_a_formula() {
        let expr = |value: &str, ramp: &[&str], cover: Option<&str>| {
            validate(&recipe(vec![Layer::Expr {
                value: value.into(),
                ramp: ramp.iter().map(|c| c.to_string()).collect(),
                cover: cover.map(Into::into),
                height: None,
            }]))
        };
        let two = ["#101010", "#f0f0f0"];
        assert_eq!(expr("tri_x(4)", &two, Some("noise(4) > 0.5")), Ok(()));
        assert_eq!(expr("1", &two[..1], None), Ok(()));
        for (got, want) in [
            (
                expr("x", &two, None),
                "layers[0].value: at character 1: there is no x",
            ),
            (
                expr("1", &two, Some("1 +")),
                "layers[0].cover: at character 4",
            ),
            (expr("1", &[], None), "layers[0].ramp: give 1 to 8 colours"),
            (
                expr("1", &["#101010", "red"], None),
                "layers[0].ramp[1]: \"red\"",
            ),
        ] {
            let got = got.unwrap_err();
            assert!(got.starts_with(want), "{got}");
        }
        let mut masked = recipe(vec![Layer::Speckle {
            color: "#111111".into(),
            amount: 0.5,
        }]);
        masked.layers[0].mix.mask = Some(mix::Mask::Expr {
            value: "wave_x(0)".into(),
            invert: None,
        });
        let got = validate(&masked).unwrap_err();
        assert!(
            got.starts_with("layers[0].mask.value: at character 1"),
            "{got}"
        );
    }

    #[test]
    fn validate_checks_the_wall_face() {
        let mut r = recipe(vec![]);
        r.wall_face = Some(WallFace {
            height: DESIGN_SIZE / 2.0 + 1.0,
            shade: 0.5,
        });
        assert!(err_of(&r).starts_with("wall_face.height:"));
        r.wall_face = Some(WallFace {
            height: 4.0,
            shade: -0.1,
        });
        assert!(err_of(&r).starts_with("wall_face.shade:"));
    }

    #[test]
    fn deserialize_rejects_unknown_fields() {
        let ok = r##"{"base":{"ramp":["#000000","#ffffff"]},"layers":[{"type":"speckle","color":"#111111","amount":0.2}]}"##;
        let r: TextureRecipe = serde_json::from_str(ok).unwrap();
        assert_eq!(r.base.cells, Some(4));
        validate(&r).unwrap();
        let bad = r##"{"base":{"ramp":["#000000","#ffffff"],"colour":1}}"##;
        assert!(serde_json::from_str::<TextureRecipe>(bad).is_err());
    }
}
