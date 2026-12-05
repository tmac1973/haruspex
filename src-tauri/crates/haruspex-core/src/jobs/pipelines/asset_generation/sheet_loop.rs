//! One sheet, from request to written files. Ports
//! `src/lib/agent/jobs/types/asset-generation/sheetLoop.ts`.
//!
//! Generate, cut, match each piece to its subject, check each, and generate
//! again with only the subjects that failed. The failed cells go round again
//! TOGETHER, as a smaller sheet, not one at a time: the subjects that came
//! out well carry the sheet's look, and a retry sheet stays closer to it than
//! singles would. A sheet of one is a single centred sprite (`sheet_prompt`).
//! Each entry keeps its own attempt budget, exactly as on the single-image
//! path in `generate`, which owns the bookkeeping this module reports into.

use std::collections::HashMap;
use std::time::Instant;

use crate::image_ops::checks::CheckReport;
use crate::image_ops::ops::{image_check, SheetPiece};
use crate::image_ops::profile::NormalizeProfile;
use crate::job_images::ImageResult;

use super::deps::TurnError;
use super::gate::{better_report, judge_unavailable, maybe_judge, rejection_reason, JudgeOutcome};
use super::generate::{escapes_reason, outcome, GenerateDeps, Record};
use super::guards::{escapes_workdir, is_cancellation, is_transient};
use super::sheets::{
    assign_cells, padding, sheet_request, CellResult, CellStatus, SheetPlan, PAD_TO, SHEET_EDGE,
};
use super::spec::{AssetEntry, AssetSpec};
use super::types::{EntryOutcome, EntryStatus, SheetOutcome};

/// What one sheet runs with.
pub struct SheetLoopContext<'a> {
    pub spec: &'a AssetSpec,
    pub deps: &'a GenerateDeps<'a>,
    /// The resolved profile for the sheet's kind.
    pub profile: NormalizeProfile,
    /// True on the end-of-run pass for a sheet the backend dropped once.
    pub retry: bool,
    /// Report one entry's result to the run's bookkeeping.
    pub record: Record<'a>,
    /// Hand a sheet back to be tried once more at the end of the run.
    pub requeue: &'a (dyn Fn(SheetPlan) + Send + Sync),
}

/// Per-entry state across a sheet's rounds, by index into the spec.
#[derive(Default)]
struct Tally {
    attempts: HashMap<usize, u32>,
    best: HashMap<usize, CheckReport>,
    /// The piece behind each `best`, written if every round is rejected.
    best_bytes: HashMap<usize, Vec<u8>>,
}

/// The entries of a plan that need generating, by index into the spec. The
/// rest are recorded here: an output path that escapes the working directory
/// fails, and one already on disk is skipped. Deleting ten files and
/// re-running regenerates those ten.
async fn admit(plan: &SheetPlan, ctx: &SheetLoopContext<'_>, started: Instant) -> Vec<usize> {
    let mut pending = Vec::new();
    for e in &plan.entries {
        let Some(index) = ctx.spec.entries.iter().position(|x| x == e) else {
            continue;
        };
        if escapes_workdir(&e.out) {
            let reason = escapes_reason(&e.out);
            let o = outcome(EntryStatus::Failed, 0, None, vec![], Some(reason));
            (ctx.record)(index, started, o, None);
        } else if !ctx.retry && ctx.deps.exists(&e.out).await {
            let o = outcome(EntryStatus::Skipped, 0, None, vec![], None);
            (ctx.record)(index, started, o, None);
        } else {
            pending.push(index);
        }
    }
    pending
}

/// What one cell came to: written, or a reason to try again.
enum CellVerdict {
    Done {
        report: CheckReport,
        degraded: Vec<String>,
    },
    Again {
        reason: String,
        report: Option<CheckReport>,
        rejected: bool,
        /// The normalized piece, when there was one to judge.
        bytes: Option<Vec<u8>>,
    },
}

/// The degradation for a piece that looks joined to a neighbour nobody
/// judged.
pub const MAY_BE_JOINED: &str = "may be joined to a neighbour";

/// The judge's extra sentence for a piece that looks joined to a neighbour.
pub fn joined_hint(subject: &str) -> String {
    format!(
        "This cut may include a second object drawn touching the subject — fail it if \
         anything besides {subject} is attached."
    )
}

/// Normalize, check and (maybe) judge one cut piece, and write it if it
/// passes.
///
/// `Err(Failed)` is a write that failed; `Err(Cancelled)` a stopped run.
async fn process_cell(
    entry: &AssetEntry,
    cell: &CellResult,
    pieces: &[SheetPiece],
    ctx: &SheetLoopContext<'_>,
) -> Result<CellVerdict, TurnError> {
    let piece = match (cell.status, cell.piece.and_then(|p| pieces.get(p))) {
        (CellStatus::Ok, Some(piece)) => piece,
        (status, _) => {
            let reason = if status == CellStatus::Missing {
                "Missing from its sheet — the model drew nothing in its place."
            } else {
                "Drawn touching a neighbour on its sheet, so it could not be cut out."
            };
            return Ok(CellVerdict::Again {
                reason: reason.into(),
                report: None,
                rejected: false,
                bytes: None,
            });
        }
    };
    let normalized = ctx
        .deps
        .imaging
        .normalize(piece.bytes.clone(), ctx.profile.clone(), entry.kind)
        .await;
    let (bytes, report) = match normalized {
        Ok(n) => {
            let report = image_check(n.stats, ctx.profile.clone(), entry.kind);
            (n.bytes, report)
        }
        Err(e) => {
            return Ok(CellVerdict::Again {
                reason: e,
                report: None,
                rejected: true,
                bytes: None,
            })
        }
    };
    // A suspect piece (found by position alone because the layout did not
    // come out as asked, or sharing its cell) is shown to the judge whenever
    // the model can see, whatever the judge setting: position alone cannot
    // tell a sword drawn where the potion should be from the potion.
    let hint = cell.why.map(|_| joined_hint(&entry.id));
    let judged = if report.passed {
        maybe_judge(
            entry,
            &bytes,
            &ctx.deps.judge,
            cell.suspect,
            hint.as_deref(),
        )
        .await?
    } else {
        JudgeOutcome {
            verdict: None,
            unavailable: None,
        }
    };
    let verdict = judged.verdict.as_ref();
    if !report.passed || verdict.is_some_and(|v| !v.ok) {
        return Ok(CellVerdict::Again {
            reason: rejection_reason(&report, verdict),
            report: Some(report),
            rejected: true,
            bytes: Some(bytes),
        });
    }
    let mut degraded: Vec<String> = judged
        .unavailable
        .as_deref()
        .map(judge_unavailable)
        .into_iter()
        .collect();
    // Nobody looked, and it looks joined: written, but the report says so
    // and the review dialog has it to hand.
    if cell.why.is_some() && judged.verdict.is_none() {
        degraded.push(MAY_BE_JOINED.into());
    }
    ctx.deps
        .write_bytes(&entry.out, &bytes)
        .await
        .map_err(TurnError::Failed)?;
    Ok(CellVerdict::Done { report, degraded })
}

/// Generate one round; `None` when it failed or was handed back.
async fn generate_round(
    plan: &SheetPlan,
    pending: &[usize],
    pads: Vec<AssetEntry>,
    round: u32,
    ctx: &SheetLoopContext<'_>,
    tally: &Tally,
    started: Instant,
) -> Result<Option<ImageResult>, TurnError> {
    let asked: Vec<AssetEntry> = pending
        .iter()
        .map(|&i| ctx.spec.entries[i].clone())
        .collect();
    // The anchor sheet was generated (and approved) in the Anchor stage; its
    // first round is that image, as long as every one of its subjects is
    // still wanted. Otherwise the cut would not line up with what is asked.
    let pre = if round == 1 {
        ctx.deps.pregenerated.get(&plan.id)
    } else {
        None
    };
    if let Some(pre) = pre {
        if asked.len() == plan.entries.len() {
            return Ok(Some(pre.clone()));
        }
    }
    let drawn: Vec<AssetEntry> = asked.iter().cloned().chain(pads).collect();
    let request = sheet_request(&drawn, ctx.spec);
    match ctx.deps.images.generate(&request, &ctx.deps.cancel).await {
        Ok(result) => Ok(Some(result)),
        Err(e) => {
            if is_cancellation(&e) {
                return Err(TurnError::Cancelled);
            }
            if !ctx.retry && round == 1 && is_transient(&e) {
                // Tried once more at the end of the run, like a single image.
                (ctx.requeue)(SheetPlan {
                    entries: asked,
                    ..plan.clone()
                });
                return Ok(None);
            }
            for &i in pending {
                let attempts = tally.attempts.get(&i).copied().unwrap_or(0) + 1;
                let o = outcome(
                    EntryStatus::Failed,
                    attempts,
                    None,
                    vec![],
                    Some(e.message.clone()),
                );
                (ctx.record)(i, started, o, tally.best.get(&i).cloned());
            }
            Ok(None)
        }
    }
}

/// One round's shared state, for [`settle_cell`].
struct Round<'r, 'a> {
    ctx: &'r SheetLoopContext<'a>,
    pieces: &'r [SheetPiece],
    seed: u64,
    started: Instant,
}

/// Process one cell and record what came of it. `Ok(true)` when the entry
/// should go round again on the next, smaller sheet.
async fn settle_cell(
    i: usize,
    cell: &CellResult,
    round: &Round<'_, '_>,
    tally: &mut Tally,
    sheet: &mut SheetOutcome,
) -> Result<bool, TurnError> {
    let Round {
        ctx,
        pieces,
        seed,
        started,
    } = *round;
    let attempts = tally.attempts.get(&i).copied().unwrap_or(0);
    let record = |o: EntryOutcome, report: Option<CheckReport>| (ctx.record)(i, started, o, report);
    let verdict = match process_cell(&ctx.spec.entries[i], cell, pieces, ctx).await {
        Ok(verdict) => verdict,
        Err(TurnError::Cancelled) => return Err(TurnError::Cancelled),
        Err(TurnError::Failed(e)) => {
            // The write failed. Not retried: the next attempt would fail the
            // same way.
            let o = outcome(EntryStatus::Failed, attempts, Some(seed), vec![], Some(e));
            record(o, None);
            return Ok(false);
        }
    };
    let reason = match verdict {
        CellVerdict::Done { report, degraded } => {
            let o = outcome(EntryStatus::Done, attempts, Some(seed), degraded, None);
            record(o, Some(report));
            return Ok(false);
        }
        CellVerdict::Again {
            reason,
            report,
            rejected,
            bytes,
        } => {
            if rejected {
                sheet.rejected += 1;
            }
            if let Some(report) = report {
                let best = tally.best.get(&i);
                if std::ptr::eq(better_report(best, &report), &report) {
                    if let Some(bytes) = bytes {
                        tally.best_bytes.insert(i, bytes);
                    }
                    tally.best.insert(i, report);
                }
            }
            reason
        }
    };
    if attempts < ctx.deps.max_attempts {
        return Ok(true);
    }
    let entry = &ctx.spec.entries[i];
    let kept = ctx
        .deps
        .keep_best(&entry.out, tally.best_bytes.get(&i).map(Vec::as_slice))
        .await;
    let mut o = outcome(
        EntryStatus::Unresolved,
        attempts,
        Some(seed),
        vec![],
        Some(reason),
    );
    o.kept = kept.then_some(true);
    record(o, tally.best.get(&i).cloned());
    Ok(false)
}

/// Run one sheet to the end: every entry on it done, skipped, failed or
/// unresolved, or the sheet handed back through `requeue`.
///
/// `Err(Failed)` when a sheet could not be cut at all; the TypeScript lets
/// that throw and end the run.
pub async fn run_sheet(plan: &SheetPlan, ctx: &SheetLoopContext<'_>) -> Result<(), TurnError> {
    let started = Instant::now();
    let mut tally = Tally::default();
    let mut pending = admit(plan, ctx, started).await;

    let mut round: u32 = 1;
    while !pending.is_empty() {
        ctx.deps.check_cancel()?;
        // The anchor sheet's first round is already drawn, unpadded.
        let pre = round == 1
            && ctx.deps.pregenerated.contains_key(&plan.id)
            && pending.len() == plan.entries.len();
        let pads = if pre {
            Vec::new()
        } else {
            let asked: Vec<AssetEntry> = pending
                .iter()
                .map(|&i| ctx.spec.entries[i].clone())
                .collect();
            padding(&asked, &ctx.spec.entries, PAD_TO)
        };
        let drawn = pending.len() + pads.len();
        let Some(result) =
            generate_round(plan, &pending, pads, round, ctx, &tally, started).await?
        else {
            return Ok(());
        };
        for &i in &pending {
            *tally.attempts.entry(i).or_insert(0) += 1;
        }
        let seed = result.seed;

        let split = ctx
            .deps
            .imaging
            .split_sheet(
                result.bytes,
                ctx.profile.alpha_threshold,
                Some(ctx.profile.background.clone()),
                Some(ctx.profile.palette_size),
            )
            .await
            .map_err(TurnError::Failed)?;
        // Each sheet is reduced to ITS OWN palette. Subjects drawn together
        // already share a look, and separate sheets measured as close to each
        // other as one sheet is to itself at another seed (phase 17). Forcing
        // every sheet into the anchor's colours is what failed: an anchor of a
        // sword and a potion has no gold, and a gold coin was rejected three
        // times for being gold.
        let round_ctx = SheetLoopContext {
            profile: NormalizeProfile {
                palette: split.palette.clone(),
                ..ctx.profile.clone()
            },
            ..*ctx
        };
        // Every subject drawn is placed, so the layout is judged as drawn;
        // the padding's cells are then dropped unread.
        let mut cells = assign_cells(&split.pieces, drawn, SHEET_EDGE as f64);
        cells.truncate(pending.len());
        let mut sheet = SheetOutcome {
            id: plan.id.clone(),
            round,
            subjects: pending
                .iter()
                .map(|&i| ctx.spec.entries[i].id.clone())
                .collect(),
            // The layout came out as asked. A neighbour stuck to a sprite is
            // flagged per cell (`why`), not by calling the sheet inexact.
            exact: cells
                .iter()
                .all(|c| c.status == CellStatus::Ok && !(c.suspect && c.why.is_none())),
            keyed: split.keyed,
            missing: cells
                .iter()
                .filter(|c| c.status == CellStatus::Missing)
                .count() as u32,
            merged: cells
                .iter()
                .filter(|c| c.status == CellStatus::Merge)
                .count() as u32,
            rejected: 0,
            seed: Some(seed),
        };

        let this_round = Round {
            ctx: &round_ctx,
            pieces: &split.pieces,
            seed,
            started,
        };
        let mut next = Vec::new();
        for (k, &i) in pending.iter().enumerate() {
            if settle_cell(i, &cells[k], &this_round, &mut tally, &mut sheet).await? {
                next.push(i);
            }
        }

        if let Some(on_sheet) = ctx.deps.on_sheet {
            on_sheet(sheet);
        }
        pending = next;
        round += 1;
    }
    Ok(())
}

/// `run_sheet` on its own. Each piece's bytes are `[quality, distance, tag]`:
/// the fake normalization measures quality 1 as passing, 0 as flat (fails
/// `entropy`), 2 as blank and flat (fails `entropy` and `alpha_low`), and a
/// palette distance of `distance / 1000`. The tag shows which piece was
/// written.
#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::super::deps::fake::FakeTurns;
    use super::super::deps::fake_images::{drawn, piece, stats, FakeImages, FakeImaging};
    use super::super::generate::harness::{entry, spec_of, with_alpha, Harness};
    use super::super::sheets::expected_centre;
    use super::super::spec::fixtures;
    use super::*;
    use crate::image_ops::checks::CheckName;
    use crate::image_ops::ops::{NormalizeResult, SplitResult};
    use crate::image_ops::profile::AssetKind;
    use crate::job_images::{ImageError, ImageErrorKind};
    use crate::sync_util::LockExt;

    fn measured(bytes: &[u8]) -> NormalizeResult {
        let distance = bytes[1] as f32 / 1000.0;
        let s = match bytes[0] {
            1 => stats(0.5, 3.0, distance),
            0 => stats(0.5, 0.5, distance),
            _ => stats(0.01, 0.5, distance),
        };
        NormalizeResult {
            bytes: bytes.to_vec(),
            stats: s,
        }
    }

    /// One piece in a cut.
    #[derive(Clone, Copy)]
    struct P {
        cx: f32,
        cy: f32,
        w: u32,
        h: u32,
        lobes: u32,
        quality: u8,
        distance: u8,
        tag: u8,
    }

    /// A passing piece where subject `i` of `n` belongs.
    fn ok(i: usize, n: usize, tag: u8) -> P {
        bad(i, n, tag, 1, 10)
    }

    fn bad(i: usize, n: usize, tag: u8, quality: u8, distance: u8) -> P {
        let c = expected_centre(i, n, SHEET_EDGE as f64);
        P {
            cx: c.x as f32,
            cy: c.y as f32,
            w: 200,
            h: 200,
            lobes: 1,
            quality,
            distance,
            tag,
        }
    }

    /// Each cut is the next of `rounds`; past them, nothing.
    fn cutting(rounds: Vec<Vec<P>>) -> FakeImaging {
        FakeImaging::default()
            .normalizing(|_, bytes| Ok(measured(bytes)))
            .splitting(move |n| {
                let pieces = rounds.get(n - 1).cloned().unwrap_or_default();
                Ok(SplitResult {
                    pieces: pieces
                        .iter()
                        .map(|p| {
                            let bytes = vec![p.quality, p.distance, p.tag];
                            piece(p.cx, p.cy, p.w, p.h, p.lobes, bytes)
                        })
                        .collect(),
                    keyed: false,
                    palette: vec![0x1122_33ff],
                })
            })
    }

    /// Drawings get seed 100 + n, as the TypeScript harness gives them.
    fn harness(rounds: Vec<Vec<P>>) -> Harness {
        let mut h = Harness::new(with_alpha());
        h.images = FakeImages::new(with_alpha()).replying(|n, _| Ok(drawn(100 + n as u64)));
        h.imaging = cutting(rounds);
        h.turns = FakeTurns::new(true);
        h.max_attempts = 3;
        h
    }

    fn plan_of(spec: &AssetSpec) -> SheetPlan {
        SheetPlan {
            id: "sheet-1".into(),
            kind: AssetKind::Sprite,
            entries: spec.entries.clone(),
        }
    }

    type Recorded = (usize, EntryOutcome, Option<CheckReport>);

    struct Ran {
        result: Result<(), TurnError>,
        recorded: Vec<Recorded>,
        requeued: Vec<SheetPlan>,
    }

    impl Ran {
        /// The one record for entry `index`.
        fn of(&self, index: usize) -> &Recorded {
            let r: Vec<&Recorded> = self.recorded.iter().filter(|r| r.0 == index).collect();
            assert_eq!(r.len(), 1, "{:?}", self.recorded);
            r[0]
        }

        fn outcome(&self, index: usize) -> &EntryOutcome {
            &self.of(index).1
        }
    }

    async fn run(h: &Harness, spec: &AssetSpec, retry: bool) -> Ran {
        let recorded: Mutex<Vec<Recorded>> = Mutex::default();
        let requeued: Mutex<Vec<SheetPlan>> = Mutex::default();
        let record = |i: usize, _: Instant, o: EntryOutcome, r: Option<CheckReport>| {
            recorded.lock_or_recover().push((i, o, r))
        };
        let requeue = |p: SheetPlan| requeued.lock_or_recover().push(p);
        let deps = h.deps(None);
        let ctx = SheetLoopContext {
            spec,
            deps: &deps,
            profile: fixtures::profile(),
            retry,
            record: &record,
            requeue: &requeue,
        };
        let result = run_sheet(&plan_of(spec), &ctx).await;
        Ran {
            result,
            recorded: recorded.into_inner().unwrap(),
            requeued: requeued.into_inner().unwrap(),
        }
    }

    fn sprites(n: usize) -> AssetSpec {
        spec_of((0..n).map(entry).collect())
    }

    fn prompts(h: &Harness) -> usize {
        h.images.requests().len()
    }

    fn done(attempts: u32, seed: u64) -> EntryOutcome {
        outcome(EntryStatus::Done, attempts, Some(seed), vec![], None)
    }

    #[test]
    fn the_joined_hint_reads_as_the_typescript_wrote_it() {
        assert_eq!(
            joined_hint("e1"),
            "This cut may include a second object drawn touching the subject — fail it if \
             anything besides e1 is attached."
        );
    }

    #[tokio::test]
    async fn writes_every_subject_a_clean_sheet_delivers_from_one_generation() {
        let h = harness(vec![vec![ok(0, 2, 1), ok(1, 2, 2)]]);
        let ran = run(&h, &sprites(2), false).await;
        assert_eq!(prompts(&h), 1);
        assert_eq!(h.read("out/e0.png").unwrap(), [1, 10, 1]);
        assert_eq!(h.read("out/e1.png").unwrap(), [1, 10, 2]);
        for i in [0, 1] {
            assert_eq!(*ran.outcome(i), done(1, 101));
            assert!(ran.of(i).2.as_ref().unwrap().passed);
        }
        assert_eq!(
            h.sheets(),
            [SheetOutcome {
                id: "sheet-1".into(),
                round: 1,
                subjects: vec!["e0".into(), "e1".into()],
                exact: true,
                keyed: false,
                missing: 0,
                merged: 0,
                rejected: 0,
                seed: Some(101),
            }]
        );
    }

    #[tokio::test]
    async fn normalizes_each_piece_against_the_sheets_own_palette() {
        let h = harness(vec![vec![ok(0, 1, 1)]]);
        run(&h, &sprites(1), false).await;
        assert_eq!(h.imaging.normalized()[0].0.palette, [0x1122_33ff]);
        // The profile's own threshold, unresolved: the splitter has the default.
        assert_eq!(h.imaging.splits()[0].alpha_threshold, None);
    }

    #[tokio::test]
    async fn skips_an_entry_already_on_disk_and_fails_one_whose_path_escapes_the_folder() {
        let spec = spec_of(vec![
            entry(0),
            AssetEntry {
                out: "../outside.png".into(),
                ..entry(1)
            },
            entry(2),
        ]);
        // e2 is drawn beside e0 and e1 as padding: three subjects.
        let mut h = harness(vec![vec![ok(0, 3, 9)]]);
        h.present("out/e0.png");
        let ran = run(&h, &spec, false).await;
        assert_eq!(ran.outcome(0).status, EntryStatus::Skipped);
        let escaped = ran.outcome(1);
        assert_eq!((escaped.status, escaped.attempts), (EntryStatus::Failed, 0));
        assert!(escaped
            .reason
            .as_deref()
            .unwrap()
            .contains("escapes the working directory"));
        assert_eq!(ran.outcome(2).status, EntryStatus::Done);
        assert_eq!(h.written(), ["out/e2.png"]);
        assert_eq!(h.sheets()[0].subjects, ["e2"]);
    }

    #[tokio::test]
    async fn regenerates_an_existing_file_on_the_retry_pass() {
        let mut h = harness(vec![vec![ok(0, 1, 4)]]);
        h.present("out/e0.png");
        let ran = run(&h, &sprites(1), true).await;
        assert_eq!(ran.outcome(0).status, EntryStatus::Done);
    }

    #[tokio::test]
    async fn does_nothing_when_every_entry_is_already_on_disk() {
        let mut h = harness(vec![]);
        h.present("out/e0.png");
        h.present("out/e1.png");
        run(&h, &sprites(2), false).await;
        assert_eq!(prompts(&h), 0);
        assert!(h.sheets().is_empty());
    }

    #[tokio::test]
    async fn sends_only_the_failed_subjects_round_again_padded_with_finished_ones() {
        // Round 2 asks for e1 and pads with e0; the pad's cell is dropped
        // unread.
        let h = harness(vec![vec![ok(0, 2, 1)], vec![ok(0, 2, 3), ok(1, 2, 99)]]);
        let ran = run(&h, &sprites(2), false).await;
        let sheets: Vec<(u32, Vec<String>, u32, bool)> = h
            .sheets()
            .into_iter()
            .map(|s| (s.round, s.subjects, s.missing, s.exact))
            .collect();
        assert_eq!(
            sheets,
            [
                (1, vec!["e0".into(), "e1".into()], 1, false),
                (2, vec!["e1".into()], 0, true)
            ]
        );
        assert_eq!(*ran.outcome(0), done(1, 101));
        assert_eq!(*ran.outcome(1), done(2, 102));
        // e0 kept its first cut; the pad drawn in round 2 was not written
        // over it.
        assert_eq!(h.read("out/e0.png").unwrap(), [1, 10, 1]);
        assert_eq!(h.read("out/e1.png").unwrap(), [1, 10, 3]);
    }

    #[tokio::test]
    async fn records_a_subject_never_delivered_as_unresolved_with_nothing_kept() {
        let mut h = harness(vec![]);
        h.max_attempts = 2;
        let ran = run(&h, &sprites(1), false).await;
        let o = ran.outcome(0);
        assert_eq!(
            (o.status, o.attempts, o.seed),
            (EntryStatus::Unresolved, 2, Some(102))
        );
        assert!(o
            .reason
            .as_deref()
            .unwrap()
            .contains("Missing from its sheet"));
        assert_eq!(o.kept, None);
        assert!(h.written().is_empty());
        let counts: Vec<(u32, u32, u32)> = h
            .sheets()
            .iter()
            .map(|s| (s.missing, s.merged, s.rejected))
            .collect();
        assert_eq!(counts, [(1, 0, 0), (1, 0, 0)]);
    }

    #[tokio::test]
    async fn records_two_subjects_drawn_as_one_as_unresolved() {
        // One wide piece across both cells: a merge, and both fail.
        let wide = P {
            cx: 512.0,
            cy: 512.0,
            w: 900,
            h: 300,
            ..ok(0, 2, 1)
        };
        let mut h = harness(vec![vec![wide]]);
        h.max_attempts = 1;
        let ran = run(&h, &sprites(2), false).await;
        for i in [0, 1] {
            let o = ran.outcome(i);
            assert_eq!(o.status, EntryStatus::Unresolved);
            assert!(o
                .reason
                .as_deref()
                .unwrap()
                .contains("touching a neighbour"));
        }
        assert_eq!(h.sheets()[0].merged, 2);
        assert!(h.written().is_empty());
    }

    #[tokio::test]
    async fn keeps_the_best_rejected_cut_when_the_budget_runs_out() {
        let h = harness(vec![
            vec![bad(0, 1, 1, 2, 10)],
            vec![bad(0, 1, 2, 0, 30)],
            vec![bad(0, 1, 3, 0, 50)],
        ]);
        let ran = run(&h, &sprites(1), false).await;
        let (_, o, report) = ran.of(0);
        assert_eq!(
            (o.status, o.attempts, o.kept),
            (EntryStatus::Unresolved, 3, Some(true))
        );
        assert!(o.reason.as_deref().unwrap().contains("too little detail"));
        // Fewest failures, then lowest palette distance: round 2.
        let report = report.as_ref().unwrap();
        assert_eq!(report.failed, [CheckName::Entropy]);
        assert!((report.stats.palette_distance - 0.03).abs() < 1e-6);
        assert_eq!(h.read("out/e0.png").unwrap(), [0, 30, 2]);
        let rejected: Vec<u32> = h.sheets().iter().map(|s| s.rejected).collect();
        assert_eq!(rejected, [1, 1, 1]);
    }

    /// A file where the `out` folder should be, so no write succeeds.
    fn unwritable(h: &Harness) {
        std::fs::write(h.dir.path().join("out"), b"x").unwrap();
    }

    #[tokio::test]
    async fn records_unresolved_without_kept_when_writing_the_best_cut_fails() {
        let mut h = harness(vec![vec![bad(0, 1, 1, 0, 10)]]);
        h.max_attempts = 1;
        unwritable(&h);
        let ran = run(&h, &sprites(1), false).await;
        let o = ran.outcome(0);
        assert_eq!((o.status, o.attempts), (EntryStatus::Unresolved, 1));
        assert_eq!(o.kept, None);
    }

    #[tokio::test]
    async fn fails_an_entry_whose_passing_piece_cannot_be_written_without_retrying_it() {
        let h = harness(vec![vec![ok(0, 1, 1)]]);
        unwritable(&h);
        let ran = run(&h, &sprites(1), false).await;
        let o = ran.outcome(0);
        assert_eq!(
            (o.status, o.attempts, o.seed),
            (EntryStatus::Failed, 1, Some(101))
        );
        assert!(o
            .reason
            .as_deref()
            .unwrap()
            .starts_with("Could not write out/e0.png"));
        assert_eq!(prompts(&h), 1);
    }

    #[tokio::test]
    async fn counts_a_piece_normalization_rejects_and_tries_it_again() {
        let mut h = harness(vec![vec![ok(0, 1, 1)], vec![ok(0, 1, 2)]]);
        let split = std::mem::take(&mut h.imaging);
        h.imaging = split.normalizing(|n, bytes| {
            if n == 1 {
                Err("not a PNG".into())
            } else {
                Ok(measured(bytes))
            }
        });
        let ran = run(&h, &sprites(1), false).await;
        let rejected: Vec<u32> = h.sheets().iter().map(|s| s.rejected).collect();
        assert_eq!(rejected, [1, 0]);
        let o = ran.outcome(0);
        assert_eq!((o.status, o.attempts), (EntryStatus::Done, 2));
    }

    fn verdict(ok: bool, reason: &str) -> serde_json::Value {
        json!({ "ok": ok, "reason": reason })
    }

    #[tokio::test]
    async fn retries_a_cut_the_judge_turns_down_and_reports_the_judges_reason() {
        let mut h = harness(vec![vec![ok(0, 1, 1)], vec![ok(0, 1, 2)]]);
        h.max_attempts = 2;
        h.judge_enabled = true;
        h.turns = FakeTurns::new(true)
            .call(verdict(false, "that is a sword"))
            .call(verdict(false, "that is a sword"));
        let ran = run(&h, &sprites(1), false).await;
        assert_eq!(h.turns.seen().len(), 2);
        let o = ran.outcome(0);
        assert_eq!(o.status, EntryStatus::Unresolved);
        assert_eq!(o.reason.as_deref(), Some("that is a sword"));
        assert_eq!(o.kept, Some(true));
    }

    #[tokio::test]
    async fn shows_a_suspect_piece_to_the_judge_even_with_the_judge_off() {
        // A stray second piece in another row makes the layout inexact, so
        // the subject was found by position alone.
        let stray = P {
            cy: 900.0,
            w: 100,
            h: 100,
            ..ok(0, 1, 2)
        };
        let h = harness(vec![vec![ok(0, 1, 1), stray]]);
        let ran = run(&h, &sprites(1), false).await;
        let seen = h.turns.seen();
        assert_eq!(seen.len(), 1);
        assert!(seen[0]
            .prompt
            .contains("The asset is supposed to be: thing 0"));
        assert!(!seen[0].prompt.contains(&joined_hint("e0")));
        assert!(ran.outcome(0).degraded.is_empty());
    }

    #[tokio::test]
    async fn flags_a_joined_looking_piece_nobody_judged_and_hints_the_judge_when_it_looks() {
        let joined = P {
            lobes: 2,
            ..ok(0, 1, 1)
        };
        // Nobody can look: written, and flagged.
        let mut off = harness(vec![vec![joined]]);
        off.turns = FakeTurns::new(false);
        let ran = run(&off, &sprites(1), false).await;
        assert!(off.turns.seen().is_empty());
        let o = ran.outcome(0);
        assert_eq!(o.status, EntryStatus::Done);
        assert_eq!(o.degraded, [MAY_BE_JOINED]);

        // The judge looks, told what to look for, and says yes.
        let mut on = harness(vec![vec![joined]]);
        on.judge_enabled = true;
        on.turns = FakeTurns::new(true).call(verdict(true, ""));
        let ran = run(&on, &sprites(1), false).await;
        let seen = on.turns.seen();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].prompt.contains(&joined_hint("e0")));
        assert!(ran.outcome(0).degraded.is_empty());
    }

    #[tokio::test]
    async fn writes_a_piece_the_judge_could_not_look_at_and_says_so() {
        let mut h = harness(vec![vec![ok(0, 1, 1)]]);
        h.judge_enabled = true;
        h.turns = FakeTurns::new(true).reply(Err(TurnError::Failed("model unloaded.".into())));
        let ran = run(&h, &sprites(1), false).await;
        let o = ran.outcome(0);
        assert_eq!(o.status, EntryStatus::Done);
        assert_eq!(o.degraded, ["not checked by the judge — model unloaded"]);
    }

    fn down(h: &mut Harness, message: &'static str) {
        h.images = FakeImages::new(with_alpha())
            .replying(move |_, _| Err(ImageError::new(ImageErrorKind::Unreachable, message)));
    }

    #[tokio::test]
    async fn hands_the_sheet_back_once_when_the_backend_is_briefly_unreachable() {
        let mut h = harness(vec![]);
        down(&mut h, "down");
        let spec = sprites(2);
        let ran = run(&h, &spec, false).await;
        assert!(ran.recorded.is_empty());
        assert_eq!(ran.requeued, [plan_of(&spec)]);
    }

    #[tokio::test]
    async fn fails_every_pending_entry_on_the_retry_pass_instead_of_handing_it_back_again() {
        let mut h = harness(vec![]);
        down(&mut h, "still down");
        let ran = run(&h, &sprites(2), true).await;
        assert!(ran.requeued.is_empty());
        for i in [0, 1] {
            assert_eq!(
                *ran.outcome(i),
                outcome(
                    EntryStatus::Failed,
                    1,
                    None,
                    vec![],
                    Some("still down".into())
                )
            );
        }
    }

    #[tokio::test]
    async fn fails_a_later_round_without_requeueing_carrying_the_best_report_so_far() {
        let mut h = harness(vec![vec![bad(0, 1, 1, 0, 10)]]);
        h.images = FakeImages::new(with_alpha()).replying(|n, _| {
            if n == 1 {
                Ok(drawn(7))
            } else {
                Err(ImageError::new(ImageErrorKind::Unreachable, "gone"))
            }
        });
        let ran = run(&h, &sprites(1), false).await;
        assert!(ran.requeued.is_empty());
        let (_, o, report) = ran.of(0);
        assert_eq!((o.status, o.attempts), (EntryStatus::Failed, 2));
        assert_eq!(o.reason.as_deref(), Some("gone"));
        assert_eq!(report.as_ref().unwrap().failed, [CheckName::Entropy]);
    }

    #[tokio::test]
    async fn passes_on_a_cancellation_from_the_backend() {
        let mut h = harness(vec![]);
        h.images = FakeImages::new(with_alpha())
            .replying(|_, _| Err(ImageError::new(ImageErrorKind::Cancelled, "stopped")));
        let ran = run(&h, &sprites(2), false).await;
        assert_eq!(ran.result, Err(TurnError::Cancelled));
        assert!(ran.recorded.is_empty());
    }

    #[tokio::test]
    async fn stops_before_generating_when_the_run_is_already_cancelled() {
        let h = harness(vec![]);
        h.cancel.cancel();
        let ran = run(&h, &sprites(2), false).await;
        assert_eq!(ran.result, Err(TurnError::Cancelled));
        assert_eq!(prompts(&h), 0);
    }

    #[tokio::test]
    async fn uses_the_pregenerated_anchor_sheet_as_round_one_unpadded() {
        let mut h = harness(vec![vec![ok(0, 2, 1), ok(1, 2, 2)]]);
        h.pregenerated.insert("sheet-1".into(), drawn(55));
        let ran = run(&h, &sprites(2), false).await;
        assert_eq!(prompts(&h), 0);
        assert_eq!(ran.outcome(0).seed, Some(55));
        assert!(h.sheets()[0].exact);
    }

    #[tokio::test]
    async fn generates_afresh_when_part_of_the_anchor_sheet_is_already_on_disk() {
        // e1 is asked for, padded with e0: two subjects.
        let mut h = harness(vec![vec![ok(0, 2, 1), ok(1, 2, 99)]]);
        h.present("out/e0.png");
        h.pregenerated.insert("sheet-1".into(), drawn(55));
        let ran = run(&h, &sprites(2), false).await;
        assert_eq!(prompts(&h), 1);
        assert_eq!(ran.outcome(1).seed, Some(101));
    }
}
