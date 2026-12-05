//! Sprites and icons, several to an image. Ports
//! `src/lib/agent/jobs/types/asset-generation/sheets.ts`.
//!
//! Subjects drawn in one image share a style by construction, and a sheet of
//! nine costs about as much as two SDXL singles. A sheet can come back laid
//! out wrong, so every cut is checked against what was asked for, cell by
//! cell. Measured in phase 17: nine per sheet at 1024, with each position
//! spelled out, cut right 8 times of 8. 2048 is worse, so a sheet is 1024.

use super::spec::{join_negative_prompts, kind_name, AssetEntry, AssetSpec};
use crate::image_ops::ops::SheetPiece;
use crate::image_ops::profile::AssetKind;
use crate::job_images::ImageRequest;

/// Subjects per sheet.
pub const SHEET_SIZE: usize = 9;

/// Every sheet is generated at this edge.
pub const SHEET_EDGE: u32 = 1024;

/// One sheet's entries, in the order they are asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetPlan {
    pub id: String,
    pub kind: AssetKind,
    pub entries: Vec<AssetEntry>,
}

/// Sprites and icons go on sheets; a texture fills its own frame.
pub fn sheetable(kind: AssetKind) -> bool {
    matches!(kind, AssetKind::Sprite | AssetKind::Icon)
}

/// The group an entry is sorted into: its sheet name, or its kind.
fn group_of(e: &AssetEntry) -> String {
    e.sheet
        .clone()
        .unwrap_or_else(|| format!("{}s", kind_name(e.kind)))
}

/// Group sprites and icons into sheets.
///
/// A named sheet keeps its members together, in spec order, in the order the
/// names first appear. Unnamed entries are grouped by kind. A group larger
/// than `size` becomes several numbered sheets.
pub fn plan_sheets(entries: &[AssetEntry], size: usize) -> Vec<SheetPlan> {
    let size = size.max(1);
    let mut groups: Vec<(String, AssetKind, Vec<AssetEntry>)> = Vec::new();
    for e in entries.iter().filter(|e| sheetable(e.kind)) {
        let name = group_of(e);
        match groups.iter_mut().find(|(n, _, _)| *n == name) {
            Some((_, _, members)) => members.push(e.clone()),
            None => groups.push((name, e.kind, vec![e.clone()])),
        }
    }
    let mut plans = Vec::new();
    for (name, kind, members) in groups {
        let chunks = members.len().div_ceil(size);
        for (i, chunk) in members.chunks(size).enumerate() {
            plans.push(SheetPlan {
                id: if chunks == 1 {
                    name.clone()
                } else {
                    format!("{name}_{}", i + 1)
                },
                kind,
                entries: chunk.to_vec(),
            });
        }
    }
    plans
}

/// A small sheet is filled up to this many subjects with finished members of
/// its group.
pub const PAD_TO: usize = 4;

/// Finished members of the asked-for subjects' group, to draw beside them and
/// throw away after the cut.
///
/// A subject drawn alone picks its own scale, angle and finish; drawing
/// together fixes that. Only for a sheet of `to - 1` or fewer, and only from
/// the same group. An entry counts as asked for when it equals one of `asked`.
pub fn padding(asked: &[AssetEntry], all: &[AssetEntry], to: usize) -> Vec<AssetEntry> {
    if asked.is_empty() || asked.len() >= to {
        return Vec::new();
    }
    let group = group_of(&asked[0]);
    all.iter()
        .filter(|e| sheetable(e.kind) && group_of(e) == group && !asked.contains(e))
        .take(to - asked.len())
        .cloned()
        .collect()
}

/// Columns and rows for a number of subjects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
}

/// As square as possible, rows filled first.
pub fn grid_for(n: usize) -> Grid {
    let cols = ((n as f64).sqrt().ceil() as usize).max(1);
    Grid {
        cols,
        rows: n.div_ceil(cols).max(1),
    }
}

const NUMBER_WORDS: &[&str] = &[
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
];

fn word(n: usize) -> String {
    NUMBER_WORDS
        .get(n)
        .map(|w| w.to_string())
        .unwrap_or_else(|| n.to_string())
}

/// `[.\s]+$` taken off the end.
fn strip_trailing_stops(s: &str) -> &str {
    s.trim_end_matches(|c: char| c == '.' || c.is_whitespace())
}

/// An entry's subject: its prompt without a trailing full stop.
fn subject(e: &AssetEntry) -> &str {
    strip_trailing_stops(e.prompt.trim())
}

/// The prompt for one sheet.
///
/// Positions are spelled out row by row, and the style leads. One subject is
/// asked for as a single centred sprite, which is how a failed cell is tried
/// again alone.
pub fn sheet_prompt(entries: &[AssetEntry], style: &str) -> String {
    let lead = strip_trailing_stops(style.trim());
    if entries.len() == 1 {
        return format!(
            "{lead}. A single game sprite of {}. \
             One subject only, centred, fully visible. No text, no labels, no frame.",
            subject(&entries[0])
        );
    }
    let Grid { cols, rows } = grid_for(entries.len());
    let lines: Vec<String> = entries
        .chunks(cols)
        .take(rows)
        .enumerate()
        .map(|(r, row)| {
            let names: Vec<&str> = row.iter().map(subject).collect();
            format!("Row {}, left to right: {}.", r + 1, names.join("; "))
        })
        .collect();
    // One row is said as one row: "a two by one grid" was drawn two by two.
    let layout = if rows == 1 {
        "side by side in a single row".to_string()
    } else {
        format!("in a {} by {} grid", word(cols), word(rows))
    };
    format!(
        "{lead}. A sprite sheet of {} separate game sprites {layout} \
         with wide empty gaps between them, all drawn at the same scale and in the same style. \
         {} No text, no labels, no frames.",
        word(entries.len()),
        lines.join(" ")
    )
}

/// The request for one sheet. The subjects share one seed, so no entry's pin
/// applies; the backend picks one and reports it.
pub fn sheet_request(entries: &[AssetEntry], spec: &AssetSpec) -> ImageRequest {
    ImageRequest {
        prompt: sheet_prompt(entries, &spec.style.prompt),
        negative_prompt: join_negative_prompts(None, spec.style.negative_prompt.as_deref()),
        width: SHEET_EDGE,
        height: SHEET_EDGE,
        seed: None,
        model: spec.style.model.clone().unwrap_or_default(),
        transparent: true,
        ..ImageRequest::default()
    }
}

/// What one cell of a sheet held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellStatus {
    Ok,
    Missing,
    Merge,
}

/// Why a piece looks joined to a neighbour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinedWhy {
    /// It opens into two or more parts.
    Lobes,
    /// It is much wider or taller than the rest of its row.
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellResult {
    pub status: CellStatus,
    /// The cell's piece, as an index into the pieces given.
    pub piece: Option<usize>,
    /// The piece was not where the layout put it, or shared its cell:
    /// assigned, but worth a second look by the judge.
    pub suspect: bool,
    /// Set when the piece looks joined to a neighbour. The layout can be
    /// exact and this still set.
    pub why: Option<JoinedWhy>,
}

impl CellResult {
    fn new(status: CellStatus, piece: Option<usize>, suspect: bool) -> Self {
        Self {
            status,
            piece,
            suspect,
            why: None,
        }
    }
}

/// A piece this much wider or taller than its row's median is suspect.
const SIZE_OUTLIER: f64 = 1.6;

/// The upper median, as `xs.sort()[floor(n / 2)]`.
fn median(mut xs: Vec<f64>) -> f64 {
    xs.sort_by(f64::total_cmp);
    xs[xs.len() / 2]
}

/// Why a piece looks joined to a neighbour, if it does.
fn joined_neighbour(piece: usize, row: &[usize], pieces: &[SheetPiece]) -> Option<JoinedWhy> {
    let p = &pieces[piece];
    if p.lobes >= 2 {
        return Some(JoinedWhy::Lobes);
    }
    let others: Vec<&SheetPiece> = row
        .iter()
        .filter(|&&i| i != piece)
        .map(|&i| &pieces[i])
        .collect();
    if others.is_empty() {
        return None;
    }
    let w = median(others.iter().map(|o| o.width as f64).collect());
    let h = median(others.iter().map(|o| o.height as f64).collect());
    if p.width as f64 > w * SIZE_OUTLIER || p.height as f64 > h * SIZE_OUTLIER {
        return Some(JoinedWhy::Size);
    }
    None
}

/// Add `why`, and `suspect` with it, to every cell whose piece looks joined.
fn flag_joined(cells: Vec<CellResult>, pieces: &[SheetPiece]) -> Vec<CellResult> {
    let rows = rows_of(pieces);
    cells
        .into_iter()
        .map(|c| {
            let Some(piece) = c.piece.filter(|_| c.status == CellStatus::Ok) else {
                return c;
            };
            let alone = [piece];
            let row = rows
                .iter()
                .find(|r| r.contains(&piece))
                .map(Vec::as_slice)
                .unwrap_or(&alone);
            match joined_neighbour(piece, row, pieces) {
                Some(why) => CellResult {
                    suspect: true,
                    why: Some(why),
                    ..c
                },
                None => c,
            }
        })
        .collect()
}

/// Group pieces into rows the way a reader would: by centre, with slack.
/// Each row is a list of indices into `pieces`, left to right.
fn rows_of(pieces: &[SheetPiece]) -> Vec<Vec<usize>> {
    if pieces.is_empty() {
        return Vec::new();
    }
    let tolerance = median(pieces.iter().map(|p| p.height as f64).collect()) / 2.0;
    let mut sorted: Vec<usize> = (0..pieces.len()).collect();
    sorted.sort_by(|&a, &b| pieces[a].cy.total_cmp(&pieces[b].cy));
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut start = f64::NEG_INFINITY;
    for i in sorted {
        let cy = pieces[i].cy as f64;
        if cy - start > tolerance {
            rows.push(Vec::new());
            start = cy;
        }
        if let Some(row) = rows.last_mut() {
            row.push(i);
        }
    }
    for row in &mut rows {
        row.sort_by(|&a, &b| pieces[a].cx.total_cmp(&pieces[b].cx));
    }
    rows
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Where subject `i` of `n` should be, by the layout `sheet_prompt` asked for:
/// rows filled left to right, and a short last row centred, as the model
/// draws one.
pub fn expected_centre(i: usize, n: usize, edge: f64) -> Point {
    let Grid { cols, rows } = grid_for(n);
    let r = i / cols;
    let in_row = cols.min(n.saturating_sub(r * cols));
    let j = i - r * cols;
    let (cols, rows) = (cols as f64, rows as f64);
    Point {
        x: (edge * (j as f64 + 0.5 + (cols - in_row as f64) / 2.0)) / cols,
        y: (edge * (r as f64 + 0.5)) / rows,
    }
}

/// Match the pieces of a sheet to the `n` subjects it asked for.
///
/// When the pieces form exactly the rows asked for, they are assigned in
/// reading order. Otherwise each piece goes to the subject whose expected
/// position is nearest, and per subject:
/// - one piece: its candidate, suspect, since the layout did not come out;
/// - none: missing;
/// - several: the largest, suspect;
/// - a piece whose body covers another subject's position: a merge, and
///   both fail. Two subjects drawn touching are not two sprites.
pub fn assign_cells(pieces: &[SheetPiece], n: usize, edge: f64) -> Vec<CellResult> {
    let Grid { cols, rows } = grid_for(n);

    let found = rows_of(pieces);
    let exact = found.len() == rows
        && found
            .iter()
            .enumerate()
            .all(|(r, row)| row.len() == cols.min(n.saturating_sub(r * cols)));
    if exact {
        let cells = found
            .iter()
            .flatten()
            .map(|&i| CellResult::new(CellStatus::Ok, Some(i), false))
            .collect();
        return flag_joined(cells, pieces);
    }

    let centres: Vec<Point> = (0..n).map(|i| expected_centre(i, n, edge)).collect();
    let mut by_cell: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut merged = vec![false; n];
    for (pi, p) in pieces.iter().enumerate() {
        let (cx, cy) = (p.cx as f64, p.cy as f64);
        let mut home = 0;
        let mut best = f64::INFINITY;
        for (i, c) in centres.iter().enumerate() {
            let d = (c.x - cx).powi(2) + (c.y - cy).powi(2);
            if d < best {
                best = d;
                home = i;
            }
        }
        if let Some(cell) = by_cell.get_mut(home) {
            cell.push(pi);
        }
        // The piece's body, not its box: a sprite's box corners are often
        // empty, so a margin is shaved off first.
        let (x, y, w, h) = (p.x as f64, p.y as f64, p.width as f64, p.height as f64);
        let (mx, my) = (w * 0.15, h * 0.15);
        for (i, c) in centres.iter().enumerate() {
            let covers = c.x > x + mx && c.x < x + w - mx && c.y > y + my && c.y < y + h - my;
            if i != home && covers {
                merged[i] = true;
                merged[home] = true;
            }
        }
    }

    let cells = (0..n)
        .map(|i| {
            if merged[i] {
                return CellResult::new(CellStatus::Merge, None, true);
            }
            let here = &by_cell[i];
            let Some(&first) = here.first() else {
                return CellResult::new(CellStatus::Missing, None, true);
            };
            let largest = here.iter().skip(1).fold(first, |a, &b| {
                if pieces[b].area > pieces[a].area {
                    b
                } else {
                    a
                }
            });
            CellResult::new(CellStatus::Ok, Some(largest), true)
        })
        .collect();
    flag_joined(cells, pieces)
}

#[cfg(test)]
mod tests {
    use super::super::spec::fixtures::{entry, spec as make_spec};
    use super::super::spec::AssetStyle;
    use super::*;

    const EDGE: f64 = SHEET_EDGE as f64;

    fn named(id: &str, sheet: &str) -> AssetEntry {
        AssetEntry {
            sheet: Some(sheet.into()),
            ..entry(id)
        }
    }

    fn of_kind(id: &str, kind: AssetKind) -> AssetEntry {
        AssetEntry { kind, ..entry(id) }
    }

    /// JavaScript's `Math.round`.
    fn js_round(n: f64) -> f64 {
        (n + 0.5).floor()
    }

    /// A piece centred at (cx, cy), `side` px square.
    fn piece(cx: f64, cy: f64, side: u32) -> SheetPiece {
        let half = side as f64 / 2.0;
        SheetPiece {
            bytes: vec![1],
            x: js_round(cx - half) as u32,
            y: js_round(cy - half) as u32,
            width: side,
            height: side,
            cx: cx as f32,
            cy: cy as f32,
            area: side * side,
            lobes: 1,
        }
    }

    fn copy(p: &SheetPiece) -> SheetPiece {
        SheetPiece {
            bytes: p.bytes.clone(),
            ..*p
        }
    }

    /// A clean 3×3 layout on a 1024 sheet.
    fn grid9() -> Vec<SheetPiece> {
        let c = EDGE / 6.0;
        (0..9)
            .map(|i| {
                piece(
                    c * (1 + 2 * (i % 3)) as f64,
                    c * (1 + 2 * (i / 3)) as f64,
                    200,
                )
            })
            .collect()
    }

    fn ids(entries: &[AssetEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.id.as_str()).collect()
    }

    #[test]
    fn keeps_named_sheets_together_in_first_seen_order() {
        let plans = plan_sheets(
            &[
                named("sword", "items"),
                named("ghoul", "characters"),
                named("potion", "items"),
            ],
            SHEET_SIZE,
        );
        let got: Vec<(&str, Vec<&str>)> = plans
            .iter()
            .map(|p| (p.id.as_str(), ids(&p.entries)))
            .collect();
        assert_eq!(
            got,
            vec![
                ("items", vec!["sword", "potion"]),
                ("characters", vec!["ghoul"])
            ]
        );
    }

    #[test]
    fn groups_unnamed_entries_by_kind_in_spec_order() {
        let plans = plan_sheets(
            &[
                entry("sword"),
                of_kind("heart", AssetKind::Icon),
                entry("potion"),
            ],
            SHEET_SIZE,
        );
        let got: Vec<(&str, AssetKind, Vec<&str>)> = plans
            .iter()
            .map(|p| (p.id.as_str(), p.kind, ids(&p.entries)))
            .collect();
        assert_eq!(
            got,
            vec![
                ("sprites", AssetKind::Sprite, vec!["sword", "potion"]),
                ("icons", AssetKind::Icon, vec!["heart"])
            ]
        );
    }

    #[test]
    fn leaves_textures_off_every_sheet() {
        assert!(plan_sheets(&[of_kind("grass", AssetKind::Texture)], SHEET_SIZE).is_empty());
    }

    #[test]
    fn splits_a_large_group_into_numbered_sheets() {
        let entries: Vec<AssetEntry> = (0..11).map(|i| entry(&format!("e{i}"))).collect();
        let got: Vec<(String, usize)> = plan_sheets(&entries, SHEET_SIZE)
            .into_iter()
            .map(|p| (p.id, p.entries.len()))
            .collect();
        assert_eq!(
            got,
            vec![("sprites_1".to_string(), 9), ("sprites_2".to_string(), 2)]
        );
    }

    #[test]
    fn the_grid_is_as_square_as_possible() {
        let g = |cols, rows| Grid { cols, rows };
        assert_eq!(grid_for(1), g(1, 1));
        assert_eq!(grid_for(2), g(2, 1));
        assert_eq!(grid_for(4), g(2, 2));
        assert_eq!(grid_for(5), g(3, 2));
        assert_eq!(grid_for(9), g(3, 3));
    }

    #[test]
    fn spells_out_every_position_row_by_row_after_the_style() {
        let entries: Vec<AssetEntry> = ["sword", "potion", "coin", "wrench"]
            .iter()
            .map(|id| entry(id))
            .collect();
        let p = sheet_prompt(&entries, "16-bit pixel art.");
        assert!(p.starts_with(
            "16-bit pixel art. A sprite sheet of four separate game sprites in a two by two grid"
        ));
        assert!(p.contains("Row 1, left to right: a sword; a potion."));
        assert!(p.contains("Row 2, left to right: a coin; a wrench."));
    }

    #[test]
    fn says_one_row_as_one_row() {
        let p = sheet_prompt(&[entry("sword"), entry("potion")], "pixel art");
        assert!(p.contains("two separate game sprites side by side in a single row"));
        assert!(!p.contains("grid"));
    }

    #[test]
    fn asks_for_one_subject_as_a_single_sprite() {
        let p = sheet_prompt(&[entry("sword")], "pixel art");
        assert!(p.contains("A single game sprite of a sword."));
        assert!(!p.contains("sheet") && !p.contains("grid"));
    }

    #[test]
    fn a_sheet_request_asks_for_transparency_with_no_seed() {
        let spec = AssetSpec {
            style: AssetStyle {
                prompt: "x".into(),
                model: Some("ming.safetensors".into()),
                ..AssetStyle::default()
            },
            ..make_spec()
        };
        let r = sheet_request(&[entry("sword"), entry("potion")], &spec);
        assert!(r.transparent);
        assert_eq!((r.width, r.height), (SHEET_EDGE, SHEET_EDGE));
        assert_eq!(r.seed, None);
        assert_eq!(r.model, "ming.safetensors");
    }

    #[test]
    fn assigns_an_exact_layout_in_reading_order() {
        let mut reversed = grid9();
        reversed.reverse();
        let cells = assign_cells(&reversed, 9, EDGE);
        assert!(cells
            .iter()
            .all(|c| c.status == CellStatus::Ok && !c.suspect));
        // Reading order is the reverse of the order given.
        let got: Vec<Option<usize>> = cells.iter().map(|c| c.piece).collect();
        let want: Vec<Option<usize>> = (0..9).rev().map(Some).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn assigns_a_centred_short_last_row_in_order() {
        let c = EDGE / 6.0;
        let mut pieces: Vec<SheetPiece> = grid9().into_iter().take(6).collect();
        pieces.push(piece(3.0 * c, 5.0 * c, 200));
        let cells = assign_cells(&pieces, 7, EDGE);
        assert!(cells
            .iter()
            .all(|x| x.status == CellStatus::Ok && !x.suspect));
        assert_eq!(cells[6].piece, Some(6));
    }

    #[test]
    fn reports_a_missing_subject_in_its_own_cell() {
        let pieces: Vec<SheetPiece> = grid9()
            .into_iter()
            .enumerate()
            .filter(|(i, _)| *i != 4)
            .map(|(_, p)| p)
            .collect();
        let cells = assign_cells(&pieces, 9, EDGE);
        assert_eq!(cells[4].status, CellStatus::Missing);
        assert_eq!(
            cells.iter().filter(|x| x.status == CellStatus::Ok).count(),
            8
        );
        assert!(cells[0].suspect);
    }

    #[test]
    fn fails_every_cell_a_merged_piece_reaches() {
        let c = EDGE / 6.0;
        let base = piece(2.0 * c, c, 200);
        let merged = SheetPiece {
            x: 40,
            width: (2.0 * c * 2.0 - 80.0) as u32,
            area: 80_000,
            ..base
        };
        let mut pieces = vec![merged];
        pieces.extend(grid9().into_iter().skip(2));
        let cells = assign_cells(&pieces, 9, EDGE);
        assert_eq!(cells[0].status, CellStatus::Merge);
        assert_eq!(cells[1].status, CellStatus::Merge);
        assert_eq!(cells[2].status, CellStatus::Ok);
    }

    #[test]
    fn takes_the_largest_of_two_pieces_in_one_cell() {
        let mut pieces = grid9();
        let extra = piece(pieces[3].cx as f64 + 40.0, pieces[3].cy as f64 + 40.0, 50);
        pieces.push(extra);
        let cells = assign_cells(&pieces, 9, EDGE);
        assert_eq!(cells[3].piece, Some(3));
        assert!(cells[3].suspect);
    }

    #[test]
    fn reports_every_cell_missing_on_an_empty_sheet() {
        let got: Vec<CellStatus> = assign_cells(&[], 4, EDGE)
            .iter()
            .map(|c| c.status)
            .collect();
        assert_eq!(got, vec![CellStatus::Missing; 4]);
    }

    #[test]
    fn centres_a_short_last_row() {
        assert_eq!(expected_centre(6, 7, 900.0), Point { x: 450.0, y: 750.0 });
        assert_eq!(expected_centre(0, 7, 900.0), Point { x: 150.0, y: 150.0 });
    }

    #[test]
    fn places_a_centred_last_subject_by_position_when_the_layout_is_off() {
        let c = EDGE / 6.0;
        let mut pieces: Vec<SheetPiece> = grid9()
            .into_iter()
            .take(6)
            .enumerate()
            .filter(|(i, _)| *i != 4)
            .map(|(_, p)| p)
            .collect();
        pieces.push(piece(3.0 * c, 5.0 * c, 200));
        let cells = assign_cells(&pieces, 7, EDGE);
        assert_eq!(cells[4].status, CellStatus::Missing);
        assert_eq!(cells[6].status, CellStatus::Ok);
        assert_eq!(cells[6].piece, Some(5));
    }

    fn weapons() -> Vec<AssetEntry> {
        vec![
            named("pistol", "weapons"),
            named("shotgun", "weapons"),
            named("rifle", "weapons"),
            named("knife", "weapons"),
            named("crowbar", "weapons"),
            named("coin", "items"),
            of_kind("grass", AssetKind::Texture),
        ]
    }

    #[test]
    fn pads_a_lone_subject_up_to_four_from_its_group() {
        let all = weapons();
        let pad = padding(std::slice::from_ref(&all[1]), &all, PAD_TO);
        assert_eq!(ids(&pad), vec!["pistol", "rifle", "knife"]);
    }

    #[test]
    fn leaves_a_sheet_of_four_or_more_alone() {
        let all = weapons();
        assert!(padding(&all[..4], &all, PAD_TO).is_empty());
    }

    #[test]
    fn never_pads_from_another_group() {
        let all = weapons();
        assert!(padding(std::slice::from_ref(&all[5]), &all, PAD_TO).is_empty());
    }

    #[test]
    fn flags_a_piece_that_opens_into_two_lobes() {
        let mut pieces = grid9();
        pieces[4] = SheetPiece {
            lobes: 2,
            ..copy(&pieces[4])
        };
        let cells = assign_cells(&pieces, 9, EDGE);
        assert_eq!(cells[4].status, CellStatus::Ok);
        assert!(cells[4].suspect);
        assert_eq!(cells[4].why, Some(JoinedWhy::Lobes));
        assert_eq!(cells.iter().filter(|c| c.why.is_some()).count(), 1);
    }

    #[test]
    fn flags_a_piece_much_wider_than_its_row() {
        let mut pieces = grid9();
        pieces[1] = SheetPiece {
            width: 400,
            ..copy(&pieces[1])
        };
        let cell = assign_cells(&pieces, 9, EDGE)[1];
        assert!(cell.suspect);
        assert_eq!(cell.why, Some(JoinedWhy::Size));
    }

    #[test]
    fn flags_nothing_on_a_uniform_sheet() {
        assert!(!assign_cells(&grid9(), 9, EDGE)
            .iter()
            .any(|c| c.why.is_some() || c.suspect));
    }
}
