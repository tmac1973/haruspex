//! How a model writes a texture recipe: the format, every layer, the rules
//! and worked examples. The asset job's recipe stage and `draw_texture` both
//! say it.

/// Four worked examples, as `JSON.stringify` writes them. None has a painted
/// line: a fill tile is laid edge to edge, so a line would stripe every tile.
const RECIPE_EXAMPLES: &[&str] = &[
    r##"- cracked grey asphalt: {"base":{"ramp":["#2a2a2d","#34343a","#3e3e44"],"cells":4},"layers":[{"type":"speckle","color":"#4c4c52","amount":0.05},{"type":"cracks","color":"#1d1d20","cells":3,"coverage":0.55}]}"##,
    r##"- white subway wall tiles, grimy: {"base":{"ramp":["#c9c4b4","#d6d1c1"],"cells":4},"layers":[{"type":"bricks","w":8,"h":4,"gap":1,"offset":true,"colors":["#c2bcaa","#d1ccbc","#b8b2a0"],"mortar":"#6e6a60","relief":0.5},{"type":"blotches","color":"#8a8270","cells":4,"threshold":0.85}]}"##,
    r##"- oak plank floor: {"base":{"ramp":["#5a3a22","#6b4529","#7a5030"],"cells":6},"layers":[{"type":"planks","axis":"x","w":6,"len":24,"gap":1,"colors":["#8a5a34","#7c5030","#946238"],"seam":"#3a2414","grain":0.6,"relief":0.4,"jitter":0.5}]}"##,
    r##"- cobbles with moss between: {"base":{"ramp":["#3a3a38","#444441"],"cells":6},"layers":[{"type":"stones","cells":5,"gap":1,"colors":["#7d7d78","#8a8a84","#71716d"],"mortar":"#3b4030","relief":0.6,"jitter":0.4},{"type":"speckle","color":"#4e6a34","amount":0.5,"mask":{"in":"gaps","of":0}}]}"##,
];

/// How to write a recipe: the format, every layer, the rules and worked
/// examples.
pub fn recipe_guide() -> Vec<String> {
    let mut lines: Vec<String> = [
        "A recipe is JSON: { \"base\": {...}, \"layers\": [...], \"wall_face\": {...} }.",
        "Sizes and positions are in pixels of a 32-pixel tile.",
        "- base: { ramp: 2–8 colours \"#rrggbb\", darkest first, close in value;",
        "  cells: 1–16, noise cells across the tile (2 broad, 8 fine), default 4;",
        "  octaves: 1–4, default 3; dither: true/false, default true;",
        "  noise?: \"soft\" (clouds), \"ridged\" (rock), \"billow\" (clumps: turf, mud, snow)",
        "  or \"cellular\" (lumps); stretch?: { axis: \"x\" or \"y\", by: 1–8 }, drawn out along",
        "  it: sand ripples; even?: 0–1, takes out broad light and dark spots that would",
        "  show in every copy. Use 0.8 for natural ground. }",
        "Layers, in drawing order, at most 8:",
        "- { type: \"speckle\", color, amount: 0–0.5 } — scattered single pixels: grit.",
        "- { type: \"cracks\", color, cells: 1–12, coverage: 0–1, width?: 0.2–4, relief?: 0–1 }",
        "  — thin cracks along irregular cells. coverage is how much of it stays whole: 0 is",
        "  cracked all over, and the usual choice; 0.5 leaves a few bits of crack, which",
        "  repeat. width is 0.8 when left out; 2 with over 4 cells fills the tile. A crack is",
        "  never under a pixel wide: for more rock and less crack, use 2 or 3 cells.",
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
        "- { type: \"blades\", colors: 2–4 from root to tip, density: 0–1, height: 2–8,",
        "  lean?: -1–1 } — a full, even cover of grass. Best for a lawn or a meadow.",
        "- { type: \"pebbles\", cells: 3–12, size: 1–6, amount: 0–1, colors: 1–6, relief?,",
        "  jitter? } — separate stones with bare ground between; cells is places across.",
        "- { type: \"scatter\", shape: \"leaf\", \"petal\", \"twig\" or \"chip\", colors: 1–6,",
        "  amount: 0–1, size: 1–6 } — small shapes at every angle; amount 1 hides",
        "  the ground; a leaf reads as one from size 4.",
        "Mixing: any layer may also have",
        "- opacity: 0–1; blend: \"normal\", \"multiply\" (stains), \"screen\" (frost, dust),",
        "  \"overlay\" or \"add\"; warp: 0–1, bends its lines out of true;",
        "- mask, which keeps it to part of the tile: { in: \"gaps\", of: N }, the mortar or",
        "  cracks of layer N, an earlier one, counting from 0; { in: \"cells\", of: N,",
        "  share?: 0–1 }, its stones or bricks, or some of them; { in: \"edges\", of: N,",
        "  width?: 1–6 }, their rims; { in: \"noise\", cells: 4–16, above: 0–1, soft?: 0–1 },",
        "  patches. invert: true for the rest of the tile.",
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
