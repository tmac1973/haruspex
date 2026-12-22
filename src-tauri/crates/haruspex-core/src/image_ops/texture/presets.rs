//! Named materials: recipes `draw_texture` starts from, so a model changes one
//! part of a known one instead of writing it whole.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde_json::Value;

static PRESETS: LazyLock<BTreeMap<String, Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("presets.json")).expect("presets.json is valid")
});

/// Every preset's name, in order.
pub fn preset_names() -> Vec<&'static str> {
    PRESETS.keys().map(String::as_str).collect()
}

/// The recipe called `name`, however it is cased or its words are joined
/// ("Oak_Planks").
pub fn preset(name: &str) -> Option<Value> {
    let words: Vec<String> = name
        .split(|c: char| c.is_whitespace() || c == '-' || c == '_')
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    PRESETS.get(&words.join(" ")).cloned()
}

#[cfg(test)]
mod tests {
    use super::super::noise::variant_seed;
    use super::super::{render, TextureRecipe};
    use super::*;

    #[test]
    fn a_name_is_read_however_it_is_written() {
        assert_eq!(preset_names().len(), 34);
        assert_eq!(preset(" Oak_Planks "), preset("oak planks"));
        assert!(preset("oak-planks").is_some());
        assert!(preset("lava").is_none());
    }

    /// The step across the tile's edge is no bigger than the steps inside it.
    #[test]
    fn every_preset_draws_and_tiles() {
        for name in preset_names() {
            let recipe: TextureRecipe = serde_json::from_value(preset(name).unwrap()).unwrap();
            for size in [16u32, 32, 64] {
                let tiles = render(&recipe, size, 7, 1, &[]);
                let img = &tiles.unwrap_or_else(|e| panic!("{name} at {size}: {e}"))[0];
                let step = |a: (u32, u32), b: (u32, u32)| -> u64 {
                    let (p, q) = (img.get_pixel(a.0, a.1).0, img.get_pixel(b.0, b.1).0);
                    (0..3).map(|c| u64::from(p[c].abs_diff(q[c]))).sum()
                };
                let across = |x: u32| (0..size).map(|y| step((x, y), ((x + 1) % size, y))).sum();
                let down = |y: u32| (0..size).map(|x| step((x, y), (x, (y + 1) % size))).sum();
                for (way, sums) in [
                    ("across", (0..size).map(across).collect::<Vec<u64>>()),
                    ("down", (0..size).map(down).collect()),
                ] {
                    let (edge, inside) = sums.split_last().unwrap();
                    let most = *inside.iter().max().unwrap();
                    assert!(
                        *edge <= most + most / 4,
                        "{name} at {size}, {way}: {edge} against {most}"
                    );
                }
            }
        }
    }

    /// Every preset laid 6×6, for a person to look at.
    #[test]
    #[ignore = "writes a picture for a person: set PRESETS_OUT"]
    fn write_a_sheet() {
        let out = std::env::var("PRESETS_OUT").unwrap();
        // How many variants to mix; one unless asked.
        let variants = std::env::var("PRESETS_VARIANTS").map_or(1, |v| v.parse().unwrap());
        let mut sheet = image::RgbaImage::new(6 * 392, 5 * 392);
        for (i, name) in (0u32..).zip(preset_names()) {
            let recipe: TextureRecipe = serde_json::from_value(preset(name).unwrap()).unwrap();
            let tiles = render(&recipe, 32, 7, variants, &[]).unwrap();
            for (x, y) in (0..384).flat_map(|x| (0..384).map(move |y| (x, y))) {
                let cell = variant_seed(x as u64 / 64 * 6 + y as u64 / 64, 0);
                let px =
                    *tiles[(cell % variants as u64) as usize].get_pixel(x / 2 % 32, y / 2 % 32);
                sheet.put_pixel(i % 6 * 392 + x, i / 6 * 392 + y, px);
            }
        }
        sheet.save(out).unwrap();
    }
}
