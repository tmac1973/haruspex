//! How a model writes a texture recipe: the format, every layer, the rules
//! and worked examples. The asset job's recipe stage, `make_asset` and
//! `draw_texture` all say it (`recipeGuide` in the window's
//! `asset-generation/prompts.ts`); every string is the TypeScript's.

/// Three worked examples, as `JSON.stringify` writes them. None has a painted
/// line: a fill tile is laid edge to edge, so a line would stripe every tile.
const RECIPE_EXAMPLES: &[&str] = &[
    r##"- cracked grey asphalt: {"base":{"ramp":["#2a2a2d","#34343a","#3e3e44"],"cells":4},"layers":[{"type":"speckle","color":"#4c4c52","amount":0.05},{"type":"cracks","color":"#1d1d20","cells":3,"coverage":0.55}]}"##,
    r##"- white subway wall tiles, grimy: {"base":{"ramp":["#c9c4b4","#d6d1c1"],"cells":4},"layers":[{"type":"bricks","w":8,"h":4,"gap":1,"offset":true,"colors":["#c2bcaa","#d1ccbc","#b8b2a0"],"mortar":"#6e6a60","relief":0.5},{"type":"blotches","color":"#8a8270","cells":4,"threshold":0.85}]}"##,
    r##"- oak plank floor: {"base":{"ramp":["#5a3a22","#6b4529","#7a5030"],"cells":6},"layers":[{"type":"planks","axis":"x","w":6,"len":24,"gap":1,"colors":["#8a5a34","#7c5030","#946238"],"seam":"#3a2414","grain":0.6,"relief":0.4,"jitter":0.5}]}"##,
];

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
