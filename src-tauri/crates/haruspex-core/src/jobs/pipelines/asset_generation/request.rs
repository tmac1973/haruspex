//! One spec entry as one image request. Ports
//! `src/lib/agent/jobs/types/asset-generation/request.ts`, and `colourWord`
//! from `anchor.ts`, which the entry prompt needs.
//!
//! Pure, and apart from the generation loop on purpose: what a request says
//! decides whether an asset is usable, and the prompt rules are easier to
//! hold still away from retries and file writes.

use std::sync::LazyLock;

use regex::Regex;

use super::prompt_budget::{fit_style, STYLE_BUDGET_CHARS};
use super::spec::{join_negative_prompts, AssetEntry, AssetSpec};
use crate::image_ops::profile::{AssetKind, NormalizeProfile};
use crate::job_images::{ImageCapabilities, ImageRequest, LoraRef};

/// The colours a diffusion model has a word for. A prompt saying "#ff00ff"
/// gives no magenta at all; one saying "magenta" gives a flat field the
/// chroma key removes.
const COLOUR_WORDS: &[([i32; 3], &str)] = &[
    ([255, 0, 255], "magenta"),
    ([0, 255, 0], "bright green"),
    ([0, 255, 255], "cyan"),
    ([255, 0, 0], "red"),
    ([0, 0, 255], "blue"),
    ([255, 255, 0], "yellow"),
    ([255, 255, 255], "white"),
    ([0, 0, 0], "black"),
    ([128, 128, 128], "grey"),
];

/// The nearest colour word for a packed `0xRRGGBBAA` (`colourWord`).
pub fn colour_word(packed: u32) -> &'static str {
    let r = ((packed >> 24) & 0xff) as i32;
    let g = ((packed >> 16) & 0xff) as i32;
    let b = ((packed >> 8) & 0xff) as i32;
    let mut best = COLOUR_WORDS[0].1;
    let mut best_d = i32::MAX;
    for (rgb, name) in COLOUR_WORDS {
        let d = (r - rgb[0]).pow(2) + (g - rgb[1]).pow(2) + (b - rgb[2]).pow(2);
        if d < best_d {
            best_d = d;
            best = name;
        }
    }
    best
}

/// The isolation scaffold. It is a precondition of background removal: on
/// SD1.5, prompts without it drew full frames with no background to remove.
/// Sprites and icons only; a texture fills its frame.
pub fn isolation_scaffold(subject: &str, background: &str) -> String {
    // The key colour is named ONCE. Measured on SDXL: naming it twice tinted
    // 30% of the subject's own pixels that colour.
    format!(
        "a single {subject}, one object only, small in frame, centred, \
         isolated on a plain flat {background} background, \
         lots of empty space around it, product shot, simple"
    )
}

pub const ISOLATION_NEGATIVE: &str = "background scenery, pattern, multiple objects, collage, \
     tiled, busy, border, frame, texture background, gradient, landscape, cropped, close-up";

/// Sprites and icons are one object on a background; a texture is the background.
pub fn wants_isolation(kind: AssetKind) -> bool {
    matches!(kind, AssetKind::Sprite | AssetKind::Icon)
}

/// The prompt for one entry: scaffold, then the style. The style has the
/// last word because the whole set shares it.
pub fn entry_prompt(entry: &AssetEntry, spec: &AssetSpec, profile: &NormalizeProfile) -> String {
    let background = colour_word(profile.background.color);
    let subject = if wants_isolation(entry.kind) {
        isolation_scaffold(&entry.prompt, background)
    } else {
        entry.prompt.clone()
    };
    // Same window as the anchor's: what falls off the end is what came last.
    let style = fit_style(&spec.style.prompt, STYLE_BUDGET_CHARS).text;
    [subject, style]
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn entry_negative_prompt(entry: &AssetEntry, spec: &AssetSpec) -> String {
    let isolation = if wants_isolation(entry.kind) {
        ISOLATION_NEGATIVE
    } else {
        ""
    };
    join_negative_prompts(
        Some(&join_negative_prompts(
            entry.negative_prompt.as_deref(),
            Some(isolation),
        )),
        spec.style.negative_prompt.as_deref(),
    )
}

static SEAMLESS_LEAD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*seamless(ly)?(\s+tiling)?[\s,]+").unwrap());
static TRAILING_STOP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.\s]+$").unwrap());
static FACING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(wall|facade|fa\x{00e7}ade|front)\b").unwrap());

/// A texture as a DiT model draws it best (measured on Ming-Image).
///
/// Without a view the model draws a scene. "Seamlessly tiling" draws a grid
/// of tiles, so it is taken out; the seam is the backend's job. Ground is
/// seen from directly above, a wall straight on. Not for SD checkpoints:
/// CLIP reads 77 tokens, and this costs about 35.
pub fn texture_scaffold(subject: &str, style: &str) -> String {
    let surface = SEAMLESS_LEAD.replace(subject, "");
    let surface = TRAILING_STOP.replace(&surface, "");
    let view = if FACING.is_match(&surface) {
        "straight on"
    } else {
        "from directly above"
    };
    let lead = TRAILING_STOP.replace(style.trim(), "");
    let lead = if lead.is_empty() {
        String::new()
    } else {
        format!("{lead}. ")
    };
    format!(
        "{lead}A flat game texture of {surface}, seen {view}. \
         One continuous surface filling the whole frame edge to edge: \
         no perspective, no horizon, no grid lines, no border, no frame."
    )
}

/// Above this seam ratio a tiled texture has a seam you can see. Measured on
/// fifty textures at 64 px: good ones scored at most 1.8, visible seams 4.3
/// or more.
pub const TEXTURE_SEAM_MAX: f32 = 3.0;

/// The profile a texture is checked against: with the seam check when it
/// was made to tile.
pub fn check_profile(profile: &NormalizeProfile, request: &ImageRequest) -> NormalizeProfile {
    let mut out = profile.clone();
    if request.seamless {
        out.checks.seam_max = Some(TEXTURE_SEAM_MAX);
    }
    out
}

/// The edge to generate at, from the effective profile. An entry may
/// override `target_size`; the upscale and the clamp still apply.
pub fn entry_edge(entry: &AssetEntry, profile: &NormalizeProfile, max_edge: u32) -> u32 {
    let target = entry.size.unwrap_or(profile.target_size as f64);
    (target * profile.upscale as f64).min(max_edge as f64) as u32
}

/// A coherence layer an entry had to do without, in the report's words.
pub type Degradation = String;

/// A texture that was asked to tile and does not.
pub const NOT_SEAMLESS: &str = "not seamless";

#[derive(Clone, Debug, PartialEq)]
pub struct BuiltRequest {
    pub request: ImageRequest,
    pub degraded: Vec<Degradation>,
}

/// Build the request, degrading against what the backend offers.
///
/// Degradation is recorded, never silent: the report has to say which layers
/// a weaker backend did without. `seed` wins over the entry's own.
pub fn build_entry_request(
    entry: &AssetEntry,
    spec: &AssetSpec,
    profile: &NormalizeProfile,
    caps: &ImageCapabilities,
    max_edge: u32,
    seed: Option<u64>,
) -> BuiltRequest {
    let mut degraded: Vec<Degradation> = Vec::new();
    let edge = entry_edge(entry, profile, max_edge);

    let seamless = entry.seamless.unwrap_or(entry.kind == AssetKind::Texture);
    if seamless && !caps.seamless_tiling {
        // Drawn anyway: a visible seam beats a missing texture.
        degraded.push(NOT_SEAMLESS.into());
    }

    let wanted: &[LoraRef] = spec.style.loras.as_deref().unwrap_or(&[]);
    let mut loras: Vec<LoraRef> = wanted.to_vec();
    if !wanted.is_empty() {
        let max = caps.max_loras as usize;
        if !caps.loras || max == 0 {
            loras.clear();
            degraded.push(format!("no LoRA support — {} dropped", wanted.len()));
        } else if wanted.len() > max {
            loras.truncate(max);
            degraded.push(format!(
                "{} of {} LoRAs dropped",
                wanted.len() - max,
                wanted.len()
            ));
        }
    }

    // A backend with alpha is a DiT model, which reads a whole sentence.
    let prompt = if entry.kind == AssetKind::Texture && caps.transparency {
        texture_scaffold(&entry.prompt, &spec.style.prompt)
    } else {
        entry_prompt(entry, spec, profile)
    };

    BuiltRequest {
        request: ImageRequest {
            prompt,
            negative_prompt: entry_negative_prompt(entry, spec),
            width: edge,
            height: edge,
            seed: seed.or(entry.seed),
            model: spec.style.model.clone().unwrap_or_default(),
            loras,
            seamless: seamless && caps.seamless_tiling,
            ..ImageRequest::default()
        },
        degraded,
    }
}

#[cfg(test)]
mod tests {
    use super::super::spec::fixtures::{entry as make_entry, profile, spec};
    use super::super::spec::AssetStyle;
    use super::*;

    fn entry() -> AssetEntry {
        AssetEntry {
            prompt: "a sword".into(),
            out: "a/e.png".into(),
            ..make_entry("e")
        }
    }

    fn kind(kind: AssetKind) -> AssetEntry {
        AssetEntry { kind, ..entry() }
    }

    fn style(prompt: &str) -> AssetStyle {
        AssetStyle {
            prompt: prompt.into(),
            ..AssetStyle::default()
        }
    }

    fn spec_with(style: AssetStyle) -> AssetSpec {
        AssetSpec { style, ..spec() }
    }

    const FULL: ImageCapabilities = ImageCapabilities {
        transparency: true,
        seamless_tiling: true,
        loras: true,
        max_loras: 2,
        edit: false,
        max_edit_images: 0,
    };

    fn build(e: &AssetEntry, s: &AssetSpec, caps: &ImageCapabilities) -> BuiltRequest {
        build_entry_request(e, s, &profile(), caps, 1024, None)
    }

    #[test]
    fn the_scaffold_wraps_a_sprite_and_an_icon() {
        for k in [AssetKind::Sprite, AssetKind::Icon] {
            assert!(wants_isolation(k));
            let p = entry_prompt(&kind(k), &spec(), &profile());
            assert!(p.contains("one object only"));
            assert!(p.contains("lots of empty"));
        }
    }

    #[test]
    fn the_scaffold_names_the_key_colour_exactly_once() {
        let p = entry_prompt(&entry(), &spec(), &profile());
        assert_eq!(p.split("magenta").count(), 2);
    }

    #[test]
    fn the_scaffold_is_absent_from_a_texture() {
        assert!(!wants_isolation(AssetKind::Texture));
        let e = AssetEntry {
            prompt: "cobblestone".into(),
            ..kind(AssetKind::Texture)
        };
        let p = entry_prompt(&e, &spec(), &profile());
        assert!(!p.contains("one object only"));
        assert!(!p.contains("empty"));
        assert!(p.contains("cobblestone"));
    }

    #[test]
    fn names_the_background_in_a_word_never_in_hex() {
        let p = entry_prompt(&entry(), &spec(), &profile());
        assert!(p.contains("magenta"));
        assert!(!p.contains('#'));
    }

    #[test]
    fn names_the_colour_the_profile_will_key_against() {
        let mut green = profile();
        green.background.color = 0x00ff00ff;
        let p = entry_prompt(&entry(), &spec(), &green);
        assert!(p.contains("bright green"));
        assert!(!p.contains("magenta"));
    }

    #[test]
    fn trims_a_long_style_so_the_subject_and_scaffold_survive() {
        let long = concat!(
            "16-bit era top-down pixel art for a roguelike, 32x32 pixel scale, crisp chunky ",
            "pixels with hard pixel edges, strictly no anti-aliasing; near-orthogonal top-down ",
            "view with a slight 3/4 tilt; desaturated post-apocalyptic palette of ash grey, rust ",
            "orange-brown, faded olive drab, dusty beige and oxidised teal; bold near-black 1px ",
            "outline on every silhouette; flat limited shading of two or three tones per ",
            "surface; overhead daylight"
        );
        let p = entry_prompt(&entry(), &spec_with(style(long)), &profile());
        assert!(p.contains("a sword"));
        assert!(p.contains("one object only"));
        assert!(!p.contains("overhead daylight"));
    }

    #[test]
    fn leaves_the_style_prompt_with_the_last_word() {
        let p = entry_prompt(&entry(), &spec(), &profile());
        assert!(p.find("flat pixel art").unwrap() > p.find("one object only").unwrap());
    }

    #[test]
    fn adds_its_negative_for_a_sprite_and_not_for_a_texture() {
        assert!(entry_negative_prompt(&entry(), &spec()).contains(ISOLATION_NEGATIVE));
        assert!(
            !entry_negative_prompt(&kind(AssetKind::Texture), &spec()).contains("multiple objects")
        );
    }

    #[test]
    fn keeps_the_entry_negative_ahead_of_the_scaffold_and_the_style() {
        let e = AssetEntry {
            negative_prompt: Some("no rust".into()),
            ..entry()
        };
        let s = spec_with(AssetStyle {
            negative_prompt: Some("no gore".into()),
            ..style("x")
        });
        let n = entry_negative_prompt(&e, &s);
        assert!(n.find("no rust").unwrap() < n.find("multiple objects").unwrap());
        assert!(n.find("multiple objects").unwrap() < n.find("no gore").unwrap());
    }

    #[test]
    fn the_edge_is_the_target_size_at_generation_resolution() {
        let p = NormalizeProfile {
            target_size: 32,
            upscale: 8,
            ..profile()
        };
        assert_eq!(entry_edge(&entry(), &p, 4096), 256);
    }

    #[test]
    fn one_entry_may_override_the_target_size() {
        let p = NormalizeProfile {
            upscale: 8,
            ..profile()
        };
        let e = AssetEntry {
            size: Some(64.0),
            ..entry()
        };
        assert_eq!(entry_edge(&e, &p, 4096), 512);
    }

    #[test]
    fn an_oversized_entry_is_clamped() {
        let p = NormalizeProfile {
            upscale: 16,
            ..profile()
        };
        let e = AssetEntry {
            size: Some(512.0),
            ..entry()
        };
        assert_eq!(entry_edge(&e, &p, 1024), 1024);
    }

    #[test]
    fn a_fully_capable_backend_records_nothing() {
        assert!(build(&entry(), &spec(), &FULL).degraded.is_empty());
    }

    #[test]
    fn asks_for_seamless_on_a_texture_and_not_on_a_sprite() {
        assert!(
            build(&kind(AssetKind::Texture), &spec(), &FULL)
                .request
                .seamless
        );
        assert!(!build(&entry(), &spec(), &FULL).request.seamless);
    }

    #[test]
    fn honours_an_explicit_seamless_flag_against_the_kind_default() {
        let flat = AssetEntry {
            seamless: Some(false),
            ..kind(AssetKind::Texture)
        };
        assert!(!build(&flat, &spec(), &FULL).request.seamless);
        let tiled = AssetEntry {
            seamless: Some(true),
            ..entry()
        };
        assert!(build(&tiled, &spec(), &FULL).request.seamless);
    }

    #[test]
    fn carries_the_pinned_model_and_the_entry_seed() {
        let e = AssetEntry {
            seed: Some(7),
            ..entry()
        };
        let s = spec_with(AssetStyle {
            model: Some("pinned.safetensors".into()),
            ..style("x")
        });
        let r = build(&e, &s, &FULL).request;
        assert_eq!(r.model, "pinned.safetensors");
        assert_eq!(r.seed, Some(7));
    }

    #[test]
    fn sends_no_seed_when_the_entry_pins_none() {
        assert_eq!(build(&entry(), &spec(), &FULL).request.seed, None);
    }

    #[test]
    fn a_seed_from_the_caller_wins_over_the_entry() {
        let e = AssetEntry {
            seed: Some(7),
            ..entry()
        };
        let r = build_entry_request(&e, &spec(), &profile(), &FULL, 1024, Some(9));
        assert_eq!(r.request.seed, Some(9));
    }

    #[test]
    fn a_texture_is_drawn_anyway_when_the_backend_cannot_tile() {
        let caps = ImageCapabilities {
            seamless_tiling: false,
            ..FULL
        };
        let b = build(&kind(AssetKind::Texture), &spec(), &caps);
        assert!(!b.request.seamless);
        assert!(b.degraded.contains(&"not seamless".to_string()));
    }

    #[test]
    fn a_sprite_is_not_degraded_by_a_backend_that_cannot_tile() {
        let caps = ImageCapabilities {
            seamless_tiling: false,
            ..FULL
        };
        assert!(build(&entry(), &spec(), &caps).degraded.is_empty());
    }

    fn lora(name: &str) -> LoraRef {
        LoraRef {
            name: name.into(),
            strength: 1.0,
        }
    }

    #[test]
    fn drops_the_excess_loras_and_names_the_count() {
        let caps = ImageCapabilities {
            max_loras: 1,
            ..FULL
        };
        let s = spec_with(AssetStyle {
            loras: Some(vec![lora("a"), lora("b")]),
            ..style("x")
        });
        let b = build(&entry(), &s, &caps);
        assert_eq!(b.request.loras, vec![lora("a")]);
        assert_eq!(b.degraded, vec!["1 of 2 LoRAs dropped"]);
    }

    #[test]
    fn drops_all_loras_when_the_backend_has_no_lora_support() {
        let caps = ImageCapabilities {
            loras: false,
            max_loras: 0,
            ..FULL
        };
        let s = spec_with(AssetStyle {
            loras: Some(vec![lora("a")]),
            ..style("x")
        });
        let b = build(&entry(), &s, &caps);
        assert!(b.request.loras.is_empty());
        assert_eq!(b.degraded, vec!["no LoRA support — 1 dropped"]);
    }

    #[test]
    fn records_nothing_when_no_loras_were_asked_for() {
        let caps = ImageCapabilities {
            loras: false,
            max_loras: 0,
            ..FULL
        };
        assert!(build(&entry(), &spec(), &caps).degraded.is_empty());
    }

    fn texture(prompt: &str) -> AssetEntry {
        AssetEntry {
            prompt: prompt.into(),
            ..kind(AssetKind::Texture)
        }
    }

    #[test]
    fn a_dit_texture_is_seen_from_directly_above_with_the_style_leading() {
        let p = build(&texture("cracked asphalt"), &spec(), &FULL)
            .request
            .prompt;
        assert!(p.starts_with("flat pixel art. A flat game texture of cracked asphalt"));
        assert!(p.contains("seen from directly above"));
        assert!(p.contains("no perspective, no horizon, no grid lines"));
    }

    #[test]
    fn a_dit_texture_drops_seamlessly_tiling() {
        let p = texture_scaffold("seamlessly tiling green weeds over pavement", "pixel art");
        assert!(p.contains("texture of green weeds over pavement,"));
        assert!(!p.contains("seamless") && !p.contains("tiling"));
    }

    #[test]
    fn a_dit_texture_sees_a_wall_straight_on() {
        assert!(texture_scaffold("dirty red brick wall", "pixel art").contains("seen straight on"));
    }

    #[test]
    fn an_sd_texture_keeps_the_short_prompt() {
        let caps = ImageCapabilities {
            transparency: false,
            ..FULL
        };
        let p = build(&texture("cobblestone"), &spec(), &caps)
            .request
            .prompt;
        assert_eq!(p, "cobblestone, flat pixel art");
    }

    #[test]
    fn checks_the_seam_only_of_a_texture_asked_to_tile() {
        let tiled = build(&kind(AssetKind::Texture), &spec(), &FULL);
        assert_eq!(
            check_profile(&profile(), &tiled.request).checks.seam_max,
            Some(TEXTURE_SEAM_MAX)
        );
        let caps = ImageCapabilities {
            seamless_tiling: false,
            ..FULL
        };
        let plain = build(&kind(AssetKind::Texture), &spec(), &caps);
        assert_eq!(
            check_profile(&profile(), &plain.request).checks.seam_max,
            None
        );
    }

    #[test]
    fn colour_words_pick_the_nearest() {
        assert_eq!(colour_word(0xff00ffff), "magenta");
        assert_eq!(colour_word(0x10f010ff), "bright green");
        assert_eq!(colour_word(0x808080ff), "grey");
    }
}
