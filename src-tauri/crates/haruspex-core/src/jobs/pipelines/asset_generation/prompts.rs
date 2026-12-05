//! The asset job's prompts. Ports
//! `src/lib/agent/jobs/types/asset-generation/prompts.ts`; every string is
//! the TypeScript's, byte for byte.

use std::collections::HashMap;

use serde_json::Value;

use crate::image_ops::ground::SpriteTone;
use crate::image_ops::profile::AssetKind;
use crate::image_ops::texture::transition::TransitionView;

/// What a texture is, and when to list transition sets: guided planning's
/// spec prompt says them the same way.
pub use crate::jobs::specs::assets::{KIND_RULE, TRANSITION_RULE};

/// The spec-derivation turn. It reads the project before it lists anything.
pub fn spec_derivation_prompt(description: &str, spec_path: &str) -> String {
    let mut lines: Vec<String> = vec![
        "You are listing the images a project needs, so they can be generated.".into(),
        String::new(),
        format!("What the user asked for: {description}"),
        String::new(),
    ];
    lines.extend(
        [
            "Process:",
            "1. Look at the working directory first. If there is content on disk —",
            "   data files, a content tree, source that names sprites or tiles — read it,",
            "   and let it decide the list. A list invented from the description alone",
            "   names things the code never asks for and misses things it does.",
            "2. Decide ONE shared style, and keep it SHORT — one line, at most about",
            "   25 words. It is prepended to the style anchor and appended to every",
            "   asset prompt, and the image model reads only the first 77 tokens of",
            "   anything it is given: a long style pushes the actual subject out of",
            "   that window and the model renders the style with nothing in it.",
            "   Describe the medium, the line weight and how saturated the colours are.",
            "   Do NOT name colours or a colour scheme: the style is added to every",
            "   prompt, and \"rust and concrete\" turns the grass brown. Each entry's own",
            "   colours belong in its prompt. Do NOT describe the subject, the camera",
            "   angle, the genre or the lighting either.",
            "   Good: \"16-bit pixel art, flat shading, bold dark outline, muted colours\".",
            "   Too long: anything with semicolons, or a list of six clauses.",
            "3. List every image the project needs, and nothing it does not. Each entry:",
        ]
        .map(String::from),
    );
    lines.extend(KIND_RULE.iter().map(|s| s.to_string()));
    lines.extend(TRANSITION_RULE.iter().map(|s| s.to_string()));
    lines.extend(
        [
            "   - `prompt`: the SUBJECT only, with its own colours (\"green weeds\",",
            "     \"rusty red barrel\"). The shared style is added automatically, so",
            "     repeating it here just dilutes both. For a texture, name the surface,",
            "     not \"seamless\" or \"tiling\" — those words draw a grid of tiles.",
            "   - `sheet` (sprites and icons): a short group name. Entries with the same",
            "     name are drawn together, up to nine at a time, at ONE scale and from ONE",
            "     view — so group things that belong side by side: items with items,",
            "     characters with characters, vehicles with vehicles. A coin beside a",
            "     building comes out as a giant coin or a toy building.",
            "   - `anchorSheet`: name ONE of your sheets whose subjects together show the",
            "     look of the whole set — a spread, not four of one thing. It is generated",
            "     first, for you to approve before the rest.",
            "4. Call `submit_asset_spec` exactly once with the result.",
            "",
            "You do not choose ids or file paths — those are assigned from your titles,",
            "so that the names the project references cannot drift.",
        ]
        .map(String::from),
    );
    lines.push(format!(
        "The result is written to {spec_path}; you do not write it yourself."
    ));
    lines.extend(
        [
            "",
            "Nobody is available to answer questions. There is no tool to ask with.",
            "Decide from the project and the description, and submit.",
        ]
        .map(String::from),
    );
    lines.join("\n")
}

/// Sent back when a derived spec failed validation, so the retry is pointed.
pub fn spec_retry_prompt(problems: &[String]) -> String {
    let mut lines: Vec<String> = vec!["That spec has problems:".into(), String::new()];
    lines.extend(problems.iter().map(|p| format!("- {p}")));
    lines.extend(
        [
            "",
            "Call `submit_asset_spec` again with the whole list corrected. Do not explain;",
            "submit.",
        ]
        .map(String::from),
    );
    lines.join("\n")
}

/// The vision judge. It asks only what a mechanical check cannot answer:
/// the right subject, and the same set. It is told not to grade craft.
pub fn judge_prompt(
    subject: &str,
    style_prompt: &str,
    kind: Option<AssetKind>,
    hint: Option<&str>,
) -> String {
    let texture = kind == Some(AssetKind::Texture);
    let mut lines: Vec<String> = vec![
        "The first image is the style reference for a set of game assets.".into(),
        "The second is one generated asset from that set.".into(),
        String::new(),
        format!("The asset is supposed to be: {subject}"),
        format!("The shared style is: {style_prompt}"),
    ];
    if let Some(hint) = hint.filter(|h| !h.is_empty()) {
        lines.push(String::new());
        lines.push(hint.to_string());
    }
    lines.push(String::new());
    lines.push(
        if texture {
            "Answer three questions, and only these three:"
        } else {
            "Answer two questions, and only these two:"
        }
        .into(),
    );
    lines.push("1. Is the subject recognisably what it was supposed to be?".into());
    lines.push("2. Does it belong to the same set as the reference — same medium, same".into());
    lines.push("   level of detail? Its colours may differ: every subject has its own.".into());
    if texture {
        lines.extend(
            [
                "3. Is it a flat surface that fills the frame, seen from above or straight",
                "   on? Reject a scene with perspective or a horizon, a border, or a grid",
                "   of separate tiles.",
            ]
            .map(String::from),
        );
    }
    lines.push(String::new());
    lines.push("Do NOT judge craft, resolution or polish. These are small pixel-art".into());
    lines.push("images and they are meant to look like it. Reject only if the subject is".into());
    lines.push(
        if texture {
            "wrong or absent, the style plainly does not match, or the view is wrong."
        } else {
            "wrong or absent, or the style plainly does not match."
        }
        .into(),
    );
    lines.push(String::new());
    lines.push("Call submit_asset_judgement exactly once with your answer.".into());
    lines.join("\n")
}

/// Three worked examples, as `JSON.stringify` writes them. None has a painted
/// line: a fill tile is laid edge to edge, so a line would stripe every tile.
const RECIPE_EXAMPLES: &[&str] = &[
    r##"- cracked grey asphalt: {"base":{"ramp":["#2a2a2d","#34343a","#3e3e44"],"cells":4},"layers":[{"type":"speckle","color":"#4c4c52","amount":0.05},{"type":"cracks","color":"#1d1d20","cells":3,"coverage":0.55}]}"##,
    r##"- white subway wall tiles, grimy: {"base":{"ramp":["#c9c4b4","#d6d1c1"],"cells":4},"layers":[{"type":"bricks","w":8,"h":4,"gap":1,"offset":true,"colors":["#c2bcaa","#d1ccbc","#b8b2a0"],"mortar":"#6e6a60","relief":0.5},{"type":"blotches","color":"#8a8270","cells":4,"threshold":0.85}]}"##,
    r##"- oak plank floor: {"base":{"ramp":["#5a3a22","#6b4529","#7a5030"],"cells":6},"layers":[{"type":"planks","axis":"x","w":6,"len":24,"gap":1,"colors":["#8a5a34","#7c5030","#946238"],"seam":"#3a2414","grain":0.6,"relief":0.4,"jitter":0.5}]}"##,
];

/// `#rrggbb` for a packed `0xRRGGBBAA`.
pub fn hex_of(packed: u32) -> String {
    format!("#{:06x}", (packed >> 8) & 0xff_ff_ff)
}

/// How to write a recipe: the format, every layer, the rules and worked
/// examples. The recipe stage and `make_asset` both say it.
pub fn recipe_guide() -> Vec<String> {
    let mut lines: Vec<String> = [
        "A recipe is JSON: { \"base\": {...}, \"layers\": [...], \"wall_face\": {...} }.",
        "Sizes and positions are in pixels of a 32-pixel tile.",
        "- base: { ramp: 2–8 colours \"#rrggbb\", darkest first, close in value;",
        "  cells: 1–16, noise cells across the tile (2 broad, 8 fine), default 4;",
        "  octaves: 1–4, default 3; dither: true/false, default true }",
        "Layers, in drawing order, at most 8:",
        "- { type: \"speckle\", color, amount: 0–0.5 } — scattered single pixels: grit.",
        "- { type: \"cracks\", color, cells: 1–12, coverage: 0–1, width?: 0.2–4, relief?: 0–1 }",
        "  — thin cracks along irregular cells; higher coverage, fewer cracks.",
        "- { type: \"blotches\", color, cells: 4–16, threshold: 0–1, relief?: 0–1 } —",
        "  stains, moss, puddles; higher threshold, fewer and smaller.",
        "- { type: \"bricks\", w, h, gap: 0–4, offset: true/false, colors: 1–6, mortar,",
        "  relief?: 0–1, jitter?: 0–1 } — bricks, blocks or tiles in rows; offset",
        "  staggers alternate rows; jitter makes each brick a little lighter or darker.",
        "- { type: \"stripes\", axis: \"x\" or \"y\", pos, width, dash?: [on, off], color,",
        "  wear?: 0–0.9 } — a line through every copy of the tile: \"x\" runs left to",
        "  right at row pos. Only for a surface lined all over, like plank seams.",
        "- { type: \"waves\", color, freq: 1–16, threshold: -1–1 } — water ripples.",
        "- { type: \"grid\", step, width?: 1–4, color } — seams: floor tiles, panels.",
        "- { type: \"bevel\", step: 4–32, light, dark } — raised plates or tiles.",
        "- { type: \"planks\", axis: \"x\" or \"y\", w: 2–16, len: 4–32, gap: 0–2, colors: 1–6,",
        "  seam, grain?: 0–1, relief?, jitter? } — boards with staggered ends: wood floors.",
        "- { type: \"stones\", cells: 2–12, gap: 0–3, colors: 1–6, mortar, relief?, jitter? }",
        "  — irregular rounded stones: cobbles, pebbles, dry-stone walls.",
        "- { type: \"hex\", size: 4–32, gap: 0–2, colors: 1–6, mortar, relief?, jitter? } —",
        "  hexagonal paving.",
        "- { type: \"herringbone\", w: 2–8, gap: 0–2, colors: 1–6, mortar, relief?, jitter? }",
        "  — 2:1 bricks at right angles: paths, parquet.",
        "- { type: \"tufts\", color, light?, density: 0.01–0.3, height: 1–6 } — clumps of",
        "  grass blades, reeds or weeds; light tips each blade.",
        "- wall_face: { height: 1–16, shade: 0–1 } — ONLY for a wall drawn with a",
        "  front face; darkens a band at the bottom. Omit it for anything flat.",
        "relief lights each brick, stone, board or patch from the top left so it looks raised, and",
        "makes cracks look cut in. Use it on built or lumpy surfaces; leave it off",
        "flat ones like water or painted floors.",
        "",
        "Keep each recipe simple: a base and one to three layers reads best at 32",
        "pixels. Do not draw objects: no doors, signs, furniture or vehicles.",
        "The tile is laid edge to edge across the map, so whatever is in it is in",
        "every copy. A painted line, a kerb or a border would repeat every 32",
        "pixels: leave road markings and edges out of a ground or floor texture.",
        "A description may name things no layer can draw (graffiti, a sign, a",
        "window). Leave those out and draw the material under them.",
        "",
        "Examples:",
    ]
    .map(String::from)
    .to_vec();
    lines.extend(RECIPE_EXAMPLES.iter().map(|s| s.to_string()));
    lines
}

/// JavaScript's `toFixed(2)` for the lightness line.
fn to_fixed_2(n: f32) -> String {
    format!("{:.2}", n as f64)
}

/// What the ground must do for the sprites that stand on it. Empty when the
/// set has no sprites to measure.
fn ground_lines(palette: &[u32], tone: Option<&SpriteTone>) -> Vec<String> {
    if palette.is_empty() && tone.is_none() {
        return Vec::new();
    }
    let mut lines = vec![
        String::new(),
        "The set's sprites stand on these tiles and must show up against them.".to_string(),
    ];
    if !palette.is_empty() {
        let hexes: Vec<String> = palette.iter().map(|&p| hex_of(p)).collect();
        lines.push(format!("The sprites' colours: {}.", hexes.join(" ")));
        lines.push("Do not build the ground from these: use the material's own colours,".into());
        lines.push("less saturated than the sprites.".into());
    }
    lines.push(match tone {
        Some(tone) => {
            let (seen, way) = if tone.target > tone.lightness {
                ("mostly dark", "lighter")
            } else {
                ("mostly light", "darker")
            };
            format!(
                "The sprites are {seen} (lightness {}, 0 black to 1 white), so make every \
                 texture clearly {way}: its base ramp around {} in value, in the material's \
                 own hue.",
                to_fixed_2(tone.lightness),
                hex_of(tone.target_grey)
            )
        }
        None => "Make the ground clearly lighter or darker than most of them.".into(),
    });
    lines
}

/// One texture the recipe stage asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecipeTexture {
    pub id: String,
    pub prompt: String,
    /// A side set this texture caps, drawn as a band on its upper faces.
    pub cap_of: Option<String>,
}

/// A transition set as the recipe stage lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransitionLine {
    pub id: String,
    pub view: TransitionView,
    pub a: String,
    pub b: Option<String>,
    pub cap: Option<String>,
    /// What the person asked for when they sent it back from Review assets.
    pub notes: Option<String>,
}

/// The recipe stage: one recipe per texture, from a fixed vocabulary of
/// layers that all wrap at the tile edge.
///
/// The palette is the sprites', named so the ground stays clear of it.
/// `tone` says which way to go: lighter than dark sprites, darker than light
/// ones. `feedback` is keyed by texture or set id.
pub fn recipe_prompt(
    textures: &[RecipeTexture],
    palette: &[u32],
    style_prompt: &str,
    feedback: Option<&HashMap<String, String>>,
    image_shown: bool,
    transitions: &[TransitionLine],
    tone: Option<&SpriteTone>,
) -> String {
    let fix_for = |id: &str| {
        feedback
            .and_then(|f| f.get(id))
            .filter(|s| !s.is_empty())
            .cloned()
    };
    let mut lines: Vec<String> = [
        "You are designing tileable ground and wall textures for a top-down 2D game.",
        "Each texture is drawn by code from a recipe you write: a base material,",
        "then layers over it. Every layer wraps at the tile edge, so the tile always",
        "tiles; your job is to make it read as the right material from above.",
        "",
    ]
    .map(String::from)
    .to_vec();
    lines.push(format!("The set's style: {style_prompt}"));
    lines.extend(ground_lines(palette, tone));
    lines.push(String::new());
    lines.extend(recipe_guide());
    lines.push(String::new());
    lines.extend(
        [
            "With each recipe, give `drawn`: one line saying what the recipe actually",
            "shows, from the layers you used (\"white brick wall with a rusted pipe\").",
            "The tile is checked against that line, so name only what is there.",
            "",
        ]
        .map(String::from),
    );
    if !textures.is_empty() {
        lines.push("The textures:".into());
        for t in textures {
            let seen = if image_shown {
                ". The image shows your last recipe laid 3×3, as a map lays it."
            } else {
                ":"
            };
            // A cap is laid as a band along the top of platform ground, so it
            // must be the surface itself.
            let cap = match t.cap_of.as_deref().filter(|c| !c.is_empty()) {
                Some(of) => format!(
                    "\n  It is also the top surface of {of} in a side view, drawn as a band on \
                     its upper faces: make it the surface itself filling the tile (solid turf, \
                     snow, moss), not tufts over soil."
                ),
                None => String::new(),
            };
            let fix = match fix_for(&t.id) {
                Some(fix) => format!("\n  Your last recipe for this needs changing{seen} {fix}"),
                None => String::new(),
            };
            lines.push(format!("- {}: {}{cap}{fix}", t.id, t.prompt));
        }
        lines.push(String::new());
    }
    lines.extend(transition_lines(transitions, feedback));
    lines.push(if !textures.is_empty() {
        format!(
            "Call `submit_texture_recipes` once, with a recipe and its `drawn` line for every \
             texture above{}",
            if transitions.is_empty() {
                "."
            } else {
                ", and an edge for every set."
            }
        )
    } else {
        "Call `submit_texture_recipes` once, with `recipes` empty and an edge for every set \
         above."
            .into()
    });
    lines.join("\n")
}

/// The recipe stage's lines for transition sets, or none.
fn transition_lines(
    sets: &[TransitionLine],
    feedback: Option<&HashMap<String, String>>,
) -> Vec<String> {
    if sets.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = [
        "Transition sets, drawn from the textures where they meet. For each, give an",
        "`edge`: wobble 0–0.25, how far the border wanders (0.1 for built edges, 0.2",
        "for natural ones); rim, a #rrggbb line along the border, usually a shade",
        "darker than the material it borders, or none; and for a side set, cap_height",
        "1–8, how deep its top surface is.",
    ]
    .map(String::from)
    .to_vec();
    for t in sets {
        let what = match t.view {
            TransitionView::Top => {
                format!(
                    "top, {} meets {}",
                    t.a,
                    t.b.as_deref().unwrap_or("undefined")
                )
            }
            TransitionView::Side => match t.cap.as_deref().filter(|c| !c.is_empty()) {
                Some(cap) => format!("side, {} with {cap} on top", t.a),
                None => format!("side, {} alone against air", t.a),
            },
        };
        lines.push(format!("- {}: {what}", t.id));
        if let Some(notes) = t.notes.as_deref().filter(|n| !n.is_empty()) {
            lines.push(format!("  The user asked for this set: {notes}"));
        }
        if let Some(fix) = feedback
            .and_then(|f| f.get(&t.id))
            .filter(|s| !s.is_empty())
        {
            lines.push(format!("  Your last edge for this needs changing: {fix}"));
        }
    }
    lines.push(String::new());
    lines
}

/// The judge's hint for a transition set, shown as a small map.
pub const TRANSITION_HINT: &str = "This is a set of edge tiles drawn by code, shown laid out as a \
     small map. Judge whether the two materials meet naturally — a border that wanders, not a \
     ruler line or a grid of squares — and whether any tile shows a seam against its \
     neighbours. Do not judge the materials themselves; they were approved already.";

/// The hint's extra sentence for a side set.
pub const SIDE_HINT: &str = " Empty air is shown as a checkerboard.";

/// Asking for one set's edge again, after the judge said no. Only the edge:
/// the materials were approved as textures.
///
/// `edge` is written as compact JSON. Its keys come out in `serde_json`'s
/// order (sorted), where `JSON.stringify` keeps the order they were written in.
pub fn edge_revision_prompt(
    t: &TransitionLine,
    reason: &str,
    edge: Option<&Value>,
    image_shown: bool,
) -> String {
    let edge = match edge {
        Some(e) if !e.is_null() => e.to_string(),
        _ => "{}".to_string(),
    };
    let mut lines = vec![format!(
        "You set the edge of a transition set, {}, drawn by code where two textures meet.",
        t.id
    )];
    if image_shown {
        lines.push("The image shows the set laid out as a small map.".into());
    }
    lines.push(format!("A reviewer said: {reason}"));
    lines.push(format!("The edge was: {edge}"));
    lines.extend(
        [
            "",
            "An edge is { wobble?: 0–0.25, how far the border wanders; rim?: \"#rrggbb\", a",
            "line along the border, or leave it out for none; cap_height?: 1–8, side sets",
            "only, how deep the top surface is }.",
            "",
        ]
        .map(String::from),
    );
    lines.push(format!(
        "Call `submit_texture_recipes` once, with `recipes` empty and a new edge for {}.",
        t.id
    ));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(id: &str, prompt: &str) -> RecipeTexture {
        RecipeTexture {
            id: id.into(),
            prompt: prompt.into(),
            cap_of: None,
        }
    }

    #[test]
    fn the_judge_does_not_hold_a_subject_to_the_reference_colours() {
        let p = judge_prompt("green weeds", "pixel art", None, None);
        assert!(!p.contains("same palette"));
        assert!(p.contains("Its colours may differ"));
    }

    #[test]
    fn the_judge_asks_a_texture_about_its_view_and_a_sprite_not() {
        let t = judge_prompt("asphalt", "pixel art", Some(AssetKind::Texture), None);
        assert!(t.contains("perspective or a horizon"));
        let s = judge_prompt("a sword", "pixel art", Some(AssetKind::Sprite), None);
        assert!(!s.contains("horizon"));
    }

    #[test]
    fn the_derivation_keeps_colour_schemes_out_of_the_shared_style() {
        let p = spec_derivation_prompt("a game", "assets/spec.json");
        assert!(p.contains("Do NOT name colours or a colour scheme"));
        let re = regex::Regex::new(r"rust and concrete\s+palette").unwrap();
        assert!(!re.is_match(&p));
    }

    #[test]
    fn the_derivation_asks_for_transition_sets() {
        let p = spec_derivation_prompt("a game", "assets/spec.json");
        assert!(p.contains(&TRANSITION_RULE.join("\n")));
    }

    #[test]
    fn both_spec_prompts_say_an_object_is_a_sprite() {
        let joined = KIND_RULE.join(" ");
        assert!(joined.contains("subway entrance"));
        assert!(joined.contains("Anything with an outline is a `sprite`"));
        assert!(spec_derivation_prompt("a game", "plan/assets.json").contains(KIND_RULE[0]));
    }

    #[test]
    fn the_recipe_prompt_offers_the_palette_and_quotes_the_last_problem() {
        let feedback = HashMap::from([("street".to_string(), "base.ramp: too few".to_string())]);
        let p = recipe_prompt(
            &[texture("street", "cracked asphalt")],
            &[0x2a2a2dff],
            "pixel art",
            Some(&feedback),
            false,
            &[],
            None,
        );
        assert!(p.contains("#2a2a2d"));
        assert!(p.contains("needs changing: base.ramp: too few"));
        assert!(p.contains("submit_texture_recipes"));
    }

    #[test]
    fn the_recipe_prompt_names_the_sprites_so_the_ground_stays_clear() {
        let p = recipe_prompt(
            &[texture("floor", "stone")],
            &[0x2a2a2dff],
            "pixel art",
            None,
            false,
            &[],
            None,
        );
        assert!(p.contains("The sprites' colours: #2a2a2d"));
        assert!(p.contains("Do not build the ground from these"));
        assert!(!p.contains("Prefer these"));
    }

    #[test]
    fn the_recipe_prompt_says_which_way_to_take_the_ground() {
        let dark = SpriteTone {
            lightness: 0.22,
            target: 0.47,
            target_grey: 0x5c5c5cff,
        };
        let p = recipe_prompt(
            &[texture("floor", "stone")],
            &[],
            "pixel art",
            None,
            false,
            &[],
            Some(&dark),
        );
        assert!(p.contains("mostly dark (lightness 0.22"));
        assert!(p.contains("clearly lighter: its base ramp around #5c5c5c"));
        let light = SpriteTone {
            lightness: 0.8,
            target: 0.55,
            target_grey: 0x777777ff,
        };
        let p = recipe_prompt(
            &[texture("f", "s")],
            &[],
            "x",
            None,
            false,
            &[],
            Some(&light),
        );
        assert!(p.contains("clearly darker"));
    }

    #[test]
    fn writes_a_packed_colour_as_hex() {
        assert_eq!(hex_of(0x2a2a2dff), "#2a2a2d");
        assert_eq!(hex_of(0x000000ff), "#000000");
    }
}
