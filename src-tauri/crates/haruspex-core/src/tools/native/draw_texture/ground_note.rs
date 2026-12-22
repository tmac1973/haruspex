//! A texture measured against the sprites that will stand on it, for the
//! `sprites` argument: the asset job's own check, so a set made a few calls
//! at a time gets ground its sprites show up on too.

use serde_json::Value;

use crate::image_ops::ground::GroundContrast;

/// Most sprite files one call may name.
pub const MAX_SPRITES: usize = 8;

/// The lightness gap the check asks for (`MIN_GAP`), as the advice states it.
const GAP: f32 = 0.1;

/// The `sprites` argument: file paths, or what is wrong with it.
pub fn sprites_arg(raw: Option<&Value>) -> Result<Vec<String>, String> {
    let list = match raw {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) => list.clone(),
        Some(one) => vec![one.clone()],
    };
    let paths: Option<Vec<String>> = list
        .iter()
        .map(|p| {
            p.as_str()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(String::from)
        })
        .collect();
    let paths = paths.ok_or("\"sprites\" is a list of sprite file paths.")?;
    if paths.len() > MAX_SPRITES {
        return Err(format!("\"sprites\" takes at most {MAX_SPRITES} files."));
    }
    Ok(paths)
}

/// sRGB grey of OKLab lightness `l`, as #rrggbb: the value to aim a ramp at.
fn grey_of(l: f32) -> String {
    let lin = l.clamp(0.0, 1.0).powi(3);
    let c = if lin <= 0.003_130_8 {
        12.92 * lin
    } else {
        1.055 * lin.powf(1.0 / 2.4) - 0.055
    };
    let v = (c * 255.0).round() as u8;
    format!("#{v:02x}{v:02x}{v:02x}")
}

/// What to tell the model. Every sprite named here is one the user means to
/// stand on this ground, so one that blends is reported even when most show
/// up: the asset job's rule (more than half) is for a sample of a whole set.
pub fn ground_note(c: &GroundContrast, paths: &[String]) -> String {
    let ground = format!("{:.2}", c.ground);
    if c.blending == 0 {
        let theirs: Vec<String> = c.sprites.iter().map(|l| format!("{l:.2}")).collect();
        return format!(
            "The sprites show up on it: its lightness is {ground}, theirs {}.",
            theirs.join(", ")
        );
    }
    // A sprite with no opaque pixels is skipped, so the lists only line up
    // when none was.
    let which = if c.sprites.len() == paths.len() {
        let lost: Vec<String> = paths
            .iter()
            .zip(&c.sprites)
            .zip(&c.blends)
            .filter(|(_, blends)| **blends)
            .map(|((path, l), _)| format!("{path} ({l:.2})"))
            .collect();
        lost.join(", ")
    } else {
        format!("{} of the sprites", c.blending)
    };
    let lo = c.sprites.iter().copied().fold(f32::MAX, f32::min) - GAP;
    let hi = c.sprites.iter().copied().fold(f32::MIN, f32::max) + GAP;
    let mut ways = Vec::new();
    if hi <= 0.95 {
        ways.push(format!(
            "lighter than {hi:.2} (about {} in value)",
            grey_of(hi + 0.05)
        ));
    }
    if lo >= 0.05 {
        ways.push(format!(
            "darker than {lo:.2} (about {})",
            grey_of(lo - 0.05)
        ));
    }
    let way = if ways.is_empty() {
        "clearly lighter or darker than them".to_string()
    } else {
        ways.join(", or ")
    };
    format!(
        "These would be hard to see on it: {which}, against the tile's {ground} (lightness, 0 \
         black to 1 white). Make the base ramp {way}, keeping the material's own hue, and draw \
         it again with overwrite: true."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_ops::ground::SpriteTone;
    use serde_json::json;

    fn contrast(ground: f32, sprites: &[f32], blends: &[bool]) -> GroundContrast {
        GroundContrast {
            ground,
            sprites: sprites.to_vec(),
            blending: blends.iter().filter(|b| **b).count() as u32,
            blends: blends.to_vec(),
            ok: true,
            tone: SpriteTone {
                lightness: 0.22,
                target: 0.47,
                target_grey: 0x5c5c5cff,
            },
        }
    }

    fn paths() -> Vec<String> {
        ["knight", "skeleton", "bat"]
            .iter()
            .map(|n| format!("sprites/{n}.png"))
            .collect()
    }

    #[test]
    fn it_says_the_sprites_show_up_when_none_blends() {
        assert_eq!(
            ground_note(&contrast(0.6, &[0.22, 0.22, 0.37], &[false; 3]), &paths()),
            "The sprites show up on it: its lightness is 0.60, theirs 0.22, 0.22, 0.37."
        );
    }

    #[test]
    fn it_names_a_sprite_that_blends_even_when_most_show_up() {
        let c = contrast(0.4, &[0.22, 0.22, 0.37], &[false, false, true]);
        let note = ground_note(&c, &paths());
        for want in [
            "hard to see on it: sprites/bat.png (0.37)",
            "against the tile's 0.40",
            "lighter than 0.47",
            "darker than 0.12",
            "overwrite: true",
        ] {
            assert!(note.contains(want), "{want}: {note}");
        }
    }

    #[test]
    fn it_counts_when_a_sprite_had_nothing_to_measure() {
        let note = ground_note(&contrast(0.4, &[0.37], &[true]), &paths());
        assert!(note.contains("hard to see on it: 1 of the sprites"));
    }

    #[test]
    fn a_lightness_becomes_a_grey() {
        assert_eq!(grey_of(0.0), "#000000");
        assert_eq!(grey_of(1.0), "#ffffff");
        assert_eq!(grey_of(0.5), "#636363");
    }

    #[test]
    fn sprites_are_a_list_of_paths_or_one_path() {
        assert!(sprites_arg(None).unwrap().is_empty());
        assert_eq!(sprites_arg(Some(&json!(" a.png "))).unwrap(), ["a.png"]);
        assert_eq!(
            sprites_arg(Some(&json!(["a.png", "b.png"]))).unwrap(),
            ["a.png", "b.png"]
        );
        let odd = sprites_arg(Some(&json!(["a.png", 3]))).unwrap_err();
        assert!(odd.contains("list of sprite file paths"));
        let many = sprites_arg(Some(&json!(vec!["a.png"; 9]))).unwrap_err();
        assert!(many.contains("at most 8"));
    }
}
