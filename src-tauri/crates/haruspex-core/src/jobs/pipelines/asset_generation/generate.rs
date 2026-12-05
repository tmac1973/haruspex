//! The generation loop: walk the spec, make each asset, write it out. Ports
//! `src/lib/agent/jobs/types/asset-generation/generate.ts`.
//!
//! Every entry is independent. One missing model or one prompt the backend
//! refuses must not cost the other ninety-nine. So a failure is recorded
//! against that entry and the loop carries on, and the run ends with a
//! report rather than an error. Only the user stops the loop.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use futures_util::stream::{self, TryStreamExt};

use crate::image_ops::checks::CheckReport;
use crate::image_ops::ops::{image_check, image_effective_profile};
use crate::image_ops::profile::{AssetKind, NormalizeProfile};
use crate::inference::CancellationToken;
use crate::job_images::{ImageCapabilities, ImageRequest, ImageResult, JobImageHost};
use crate::sync_util::LockExt;

use super::code_texture::{run_code_texture, CodeTextureContext, CodeTextureDeps};
use super::deps::{AssetImaging, TurnError};
use super::gate::{
    amend_for_retry, better_report, judge_unavailable, maybe_judge, rejection_reason, retry_seed,
    JudgeDeps, JudgeOutcome,
};
use super::guards::{escapes_workdir, is_cancellation, is_transient, keep_best, write_in_workdir};
use super::request::{build_entry_request, check_profile, BuiltRequest, NOT_SEAMLESS};
use super::sheet_loop::{run_sheet, SheetLoopContext};
use super::sheets::{plan_sheets, SheetPlan, SHEET_SIZE};
use super::spec::AssetSpec;
use super::types::{EntryOutcome, EntryStatus, SheetOutcome};

/// What the generation loop draws with, checks with and writes to.
pub struct GenerateDeps<'a> {
    /// The image models (`ctx.core.job_images()`).
    pub images: &'a dyn JobImageHost,
    /// The image pipeline. [`super::deps::OpsImaging`] outside tests.
    pub imaging: &'a dyn AssetImaging,
    pub caps: ImageCapabilities,
    pub concurrency: usize,
    pub max_edge: u32,
    /// Generations allowed per entry before it is recorded unresolved.
    pub max_attempts: u32,
    pub judge: JudgeDeps<'a>,
    pub cancel: CancellationToken,
    /// The working folder every `out` path is relative to.
    pub workdir: &'a Path,
    /// `n/total — <id>`, for the stage's streaming line.
    pub progress: &'a (dyn Fn(usize, usize, &str) + Send + Sync),
    /// Every generation of a sheet, as it happens, for the report.
    pub on_sheet: Option<&'a (dyn Fn(SheetOutcome) + Send + Sync)>,
    /// Sheets already generated, by sheet id: the style anchor, which IS the
    /// first sheet. Used as that sheet's first round instead of a new
    /// request, so the assets cut from it are the ones the user approved.
    pub pregenerated: HashMap<String, ImageResult>,
    /// Textures drawn by code from their recipe. `None`: textures go to the
    /// image model like everything else.
    pub code_textures: Option<CodeTextureDeps<'a>>,
}

impl GenerateDeps<'_> {
    /// `Err(Cancelled)` once the run is stopped.
    pub(crate) fn check_cancel(&self) -> Result<(), TurnError> {
        if self.cancel.is_cancelled() {
            Err(TurnError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Whether `rel` is on disk. A path that cannot be read counts as absent.
    pub(crate) async fn exists(&self, rel: &str) -> bool {
        tokio::fs::try_exists(self.workdir.join(rel))
            .await
            .unwrap_or(false)
    }

    pub(crate) async fn write_bytes(&self, rel: &str, bytes: &[u8]) -> Result<(), String> {
        write_in_workdir(self.workdir, rel, bytes).await
    }

    pub(crate) async fn keep_best(&self, out: &str, bytes: Option<&[u8]>) -> bool {
        keep_best(self.workdir, out, bytes).await
    }
}

/// What one entry produced, plus the gate's verdict on it.
#[derive(Clone, Debug)]
pub struct EntryResult {
    pub outcome: EntryOutcome,
    /// The best report seen across attempts. `None` when nothing was
    /// generated.
    pub report: Option<CheckReport>,
}

/// Report one entry's result to the run's bookkeeping. The outcome's `id`
/// and `duration_ms` are filled in there, from the index and `started`.
pub type Record<'a> = &'a (dyn Fn(usize, Instant, EntryOutcome, Option<CheckReport>) + Send + Sync);

/// An outcome for [`Record`] to finish.
pub(crate) fn outcome(
    status: EntryStatus,
    attempts: u32,
    seed: Option<u64>,
    degraded: Vec<String>,
    reason: Option<String>,
) -> EntryOutcome {
    EntryOutcome {
        attempts,
        seed,
        degraded,
        reason,
        ..EntryOutcome::new("", status)
    }
}

/// The reason for an entry whose `out` leaves the working folder.
pub(crate) fn escapes_reason(out: &str) -> String {
    format!("The output path {out} escapes the working directory.")
}

/// Resolve each kind's profile once, through the same code that will
/// normalize the result.
///
/// The per-kind branch (a texture is not cropped, not outlined, and keeps
/// its own background) must be decided in exactly one place. Otherwise the
/// request and the normalization come to disagree about what a texture is.
fn profiles_by_kind(
    spec: &AssetSpec,
    base: &NormalizeProfile,
) -> BTreeMap<AssetKind, NormalizeProfile> {
    let mut out = BTreeMap::new();
    for e in &spec.entries {
        out.entry(e.kind)
            .or_insert_with(|| image_effective_profile(base.clone(), e.kind));
    }
    out
}

/// Run `worker` over `items` with at most `limit` in flight, in index order.
///
/// Results are applied by index by the caller, so completion order never
/// reaches the report: two runs of the same spec produce the same document.
/// The first error stops the pool.
async fn pool<T, F, Fut>(items: Vec<T>, limit: usize, worker: F) -> Result<(), TurnError>
where
    F: Fn(T) -> Fut,
    Fut: Future<Output = Result<(), TurnError>>,
{
    stream::iter(items.into_iter().map(Ok))
        .try_for_each_concurrent(Some(limit.max(1)), worker)
        .await
}

/// One run of the loop: its spec, its profiles and its bookkeeping.
struct Run<'r> {
    spec: &'r AssetSpec,
    deps: &'r GenerateDeps<'r>,
    profiles: BTreeMap<AssetKind, NormalizeProfile>,
    results: Mutex<Vec<Option<EntryResult>>>,
    done: AtomicUsize,
    transient: Mutex<Vec<usize>>,
    transient_sheets: Mutex<Vec<SheetPlan>>,
}

impl Run<'_> {
    fn profile(&self, kind: AssetKind) -> &NormalizeProfile {
        self.profiles.get(&kind).unwrap_or(&self.spec.normalize)
    }

    fn record(
        &self,
        index: usize,
        started: Instant,
        mut outcome: EntryOutcome,
        report: Option<CheckReport>,
    ) {
        let entry = &self.spec.entries[index];
        outcome.id = entry.id.clone();
        outcome.duration_ms = started.elapsed().as_millis() as u64;
        self.results.lock_or_recover()[index] = Some(EntryResult { outcome, report });
        let done = self.done.fetch_add(1, Ordering::SeqCst) + 1;
        (self.deps.progress)(done, self.spec.entries.len(), &entry.id);
    }

    async fn run_one(&self, index: usize, retry: bool) -> Result<(), TurnError> {
        let (spec, deps) = (self.spec, self.deps);
        deps.check_cancel()?;
        let entry = &spec.entries[index];
        let started = Instant::now();
        let finish =
            |o: EntryOutcome, report: Option<CheckReport>| self.record(index, started, o, report);

        // Checked again at write time rather than trusted from validation:
        // the spec may have been edited, or derived and rewritten, since.
        if escapes_workdir(&entry.out) {
            let reason = escapes_reason(&entry.out);
            finish(
                outcome(EntryStatus::Failed, 0, None, vec![], Some(reason)),
                None,
            );
            return Ok(());
        }

        // Deleting ten files and re-running regenerates exactly those ten.
        if !retry && deps.exists(&entry.out).await {
            finish(outcome(EntryStatus::Skipped, 0, None, vec![], None), None);
            return Ok(());
        }

        let resolved = self.profile(entry.kind);
        let BuiltRequest {
            request,
            mut degraded,
        } = build_entry_request(entry, spec, resolved, &deps.caps, deps.max_edge, None);
        let profile = check_profile(resolved, &request);
        let normalize_only = resolved;

        let mut prompt = request.prompt.clone();
        let mut negative_prompt = request.negative_prompt.clone();
        let mut seed = request.seed;
        let mut best: Option<CheckReport> = None;
        // The image behind `best`, written if every attempt is rejected.
        let mut best_bytes: Option<Vec<u8>> = None;
        let mut last_seed: Option<u64> = None;

        let mut attempt: u32 = 1;
        loop {
            deps.check_cancel()?;
            let req = ImageRequest {
                prompt: prompt.clone(),
                negative_prompt: negative_prompt.clone(),
                seed,
                ..request.clone()
            };
            let result = match deps.images.generate(&req, &deps.cancel).await {
                Ok(result) => result,
                Err(e) => {
                    if is_cancellation(&e) {
                        return Err(TurnError::Cancelled);
                    }
                    if !retry && attempt == 1 && is_transient(&e) {
                        // Re-queued once at the end of the run, in case the
                        // backend came back. Not counted as done: it has not
                        // finished.
                        self.transient.lock_or_recover().push(index);
                        return Ok(());
                    }
                    let o = outcome(
                        EntryStatus::Failed,
                        attempt,
                        last_seed,
                        degraded,
                        Some(e.message),
                    );
                    finish(o, best);
                    return Ok(());
                }
            };
            last_seed = Some(result.seed);
            // The backend drew the texture but could not make it tile. Judged
            // without the seam gate (retrying would hit the same wall and
            // lose the texture) and reported as not seamless.
            let untiled =
                request.seamless && result.seam_failed.as_deref().is_some_and(|s| !s.is_empty());
            if untiled && !degraded.iter().any(|d| d == NOT_SEAMLESS) {
                degraded.push(NOT_SEAMLESS.into());
            }
            let attempt_profile = if untiled { normalize_only } else { &profile };

            let normalized = deps
                .imaging
                .normalize(result.bytes, attempt_profile.clone(), entry.kind)
                .await;
            let (bytes, report) = match normalized {
                Ok(n) => {
                    let report = image_check(n.stats, attempt_profile.clone(), entry.kind);
                    (n.bytes, report)
                }
                Err(failure) => {
                    // Normalization refuses an image with nothing left in it,
                    // which is a rejection like any other: retried, not fatal.
                    if attempt >= deps.max_attempts {
                        let kept = deps.keep_best(&entry.out, best_bytes.as_deref()).await;
                        let mut o = outcome(
                            EntryStatus::Unresolved,
                            attempt,
                            last_seed,
                            degraded,
                            Some(failure),
                        );
                        o.kept = kept.then_some(true);
                        finish(o, best);
                        return Ok(());
                    }
                    seed = Some(retry_seed());
                    attempt += 1;
                    continue;
                }
            };

            // The judge costs a turn, so it only sees images that already
            // passed the free checks: there is nothing to ask about a blank.
            let judged = if report.passed {
                maybe_judge(entry, &bytes, &deps.judge, false, None).await?
            } else {
                JudgeOutcome {
                    verdict: None,
                    unavailable: None,
                }
            };
            if let Some(why) = &judged.unavailable {
                degraded.push(judge_unavailable(why));
            }
            let verdict = judged.verdict;
            if report.passed && verdict.as_ref().is_none_or(|v| v.ok) {
                let o = match deps.write_bytes(&entry.out, &bytes).await {
                    Ok(()) => outcome(EntryStatus::Done, attempt, last_seed, degraded, None),
                    Err(e) => outcome(EntryStatus::Failed, attempt, last_seed, degraded, Some(e)),
                };
                finish(o, Some(report));
                return Ok(());
            }

            if std::ptr::eq(better_report(best.as_ref(), &report), &report) {
                best_bytes = Some(bytes);
                best = Some(report.clone());
            }
            let rejection = rejection_reason(&report, verdict.as_ref());
            if attempt >= deps.max_attempts {
                // The best attempt is written, so the code has a file to
                // load, and the spec marks it rejected: a re-run skips a file
                // on disk, so it is Review assets that sends it back, not the
                // next run.
                let kept = deps.keep_best(&entry.out, best_bytes.as_deref()).await;
                let mut o = outcome(
                    EntryStatus::Unresolved,
                    attempt,
                    last_seed,
                    degraded,
                    Some(rejection),
                );
                o.kept = kept.then_some(true);
                finish(o, best);
                return Ok(());
            }

            // Amended from the ORIGINAL request each time, not from the last
            // amendment: three rounds of compounding suffixes produce a
            // prompt that is mostly corrections.
            let amended = amend_for_retry(
                &request.prompt,
                &request.negative_prompt,
                &report.failed,
                &spec.style.prompt,
            );
            prompt = amended.prompt;
            negative_prompt = amended.negative_prompt;
            // A new seed even for an entry that pinned one: a pinned seed
            // that fails every check retries identically until the budget
            // runs out.
            seed = Some(retry_seed());
            attempt += 1;
        }
    }

    async fn run_sheet(&self, plan: &SheetPlan, retry: bool) -> Result<(), TurnError> {
        self.deps.check_cancel()?;
        let record =
            |i: usize, s: Instant, o: EntryOutcome, r: Option<CheckReport>| self.record(i, s, o, r);
        let requeue = |p: SheetPlan| self.transient_sheets.lock_or_recover().push(p);
        let ctx = SheetLoopContext {
            spec: self.spec,
            deps: self.deps,
            profile: self.profile(plan.kind).clone(),
            retry,
            record: &record,
            requeue: &requeue,
        };
        run_sheet(plan, &ctx).await
    }

    async fn run_code_texture(
        &self,
        index: usize,
        code: &CodeTextureDeps<'_>,
    ) -> Result<(), TurnError> {
        let record =
            |i: usize, s: Instant, o: EntryOutcome, r: Option<CheckReport>| self.record(i, s, o, r);
        let ctx = CodeTextureContext {
            spec: self.spec,
            deps: self.deps,
            code,
            record: &record,
        };
        run_code_texture(index, &ctx).await
    }
}

/// Make every entry of `spec`, in entry order.
///
/// `Err(Cancelled)` when the run was stopped. `Err(Failed)` only for a step
/// outside any one entry: a sheet that could not be cut, as the TypeScript
/// lets that throw.
pub async fn generate_entries(
    spec: &AssetSpec,
    deps: &GenerateDeps<'_>,
) -> Result<Vec<EntryResult>, TurnError> {
    // On a backend that gives alpha, nothing is forced into the anchor's
    // colours: each sheet takes its own palette (`sheet_loop`), and an image
    // made alone (a texture) takes its own, extracted by normalization. A
    // shared palette is only imposed on the older one-image-per-entry path,
    // where it is what holds a set of separately drawn images together.
    let mut base = spec.normalize.clone();
    if deps.caps.transparency {
        base.palette.clear();
    }
    let mut profiles = profiles_by_kind(spec, &base);
    // Never the ground, though. The palette is the sprites', and ground drawn
    // in their colours is ground they cannot be seen on.
    if let Some(texture) = profiles.get_mut(&AssetKind::Texture) {
        texture.palette.clear();
    }
    let run = Run {
        spec,
        deps,
        profiles,
        results: Mutex::new((0..spec.entries.len()).map(|_| None).collect()),
        done: AtomicUsize::new(0),
        transient: Mutex::new(Vec::new()),
        transient_sheets: Mutex::new(Vec::new()),
    };
    let run = &run;

    let sheets = if deps.caps.transparency {
        plan_sheets(&spec.entries, SHEET_SIZE)
    } else {
        Vec::new()
    };
    let singles: Vec<usize> = (0..spec.entries.len())
        .filter(|&i| !sheets.iter().any(|p| p.entries.contains(&spec.entries[i])))
        .collect();
    let code = deps.code_textures.as_ref();
    pool(singles, deps.concurrency, |i| async move {
        match code {
            Some(code) if spec.entries[i].kind == AssetKind::Texture => {
                run.run_code_texture(i, code).await
            }
            _ => run.run_one(i, false).await,
        }
    })
    .await?;
    pool(sheets.iter().collect(), deps.concurrency, |plan| {
        run.run_sheet(plan, false)
    })
    .await?;

    let queued = std::mem::take(&mut *run.transient.lock_or_recover());
    let queued_sheets = std::mem::take(&mut *run.transient_sheets.lock_or_recover());
    if !queued.is_empty() || !queued_sheets.is_empty() {
        deps.check_cancel()?;
        pool(queued, deps.concurrency, |i| run.run_one(i, true)).await?;
        pool(queued_sheets.iter().collect(), deps.concurrency, |plan| {
            run.run_sheet(plan, true)
        })
        .await?;
    }

    let results = std::mem::take(&mut *run.results.lock_or_recover());
    Ok(results
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            // Only reachable if the backend was dropped twice in a way the
            // re-queue missed: recorded rather than dropped, so the report's
            // counts add up.
            r.unwrap_or_else(|| {
                let mut o = outcome(
                    EntryStatus::Failed,
                    1,
                    None,
                    vec![],
                    Some("The backend never returned an image for this entry.".into()),
                );
                o.id = spec.entries[i].id.clone();
                EntryResult {
                    outcome: o,
                    report: None,
                }
            })
        })
        .collect())
}

/// A run of the loop on fakes, for this module's tests and the sheet and
/// code-texture tests.
#[cfg(test)]
pub(crate) mod harness {
    use std::sync::Arc;

    use tempfile::TempDir;

    use super::super::deps::fake::FakeTurns;
    use super::super::deps::fake_images::{FakeImages, FakeImaging};
    use super::super::gate::VisionJudge;
    use super::super::spec::fixtures;
    use super::super::spec::AssetEntry;
    use super::*;

    /// The style anchor the judge is shown.
    pub const ANCHOR: &[u8] = &[0xA];

    /// Everything but transparency: the one-image-per-entry path.
    pub fn full() -> ImageCapabilities {
        ImageCapabilities {
            transparency: false,
            seamless_tiling: true,
            loras: true,
            max_loras: 2,
            edit: false,
            max_edit_images: 0,
        }
    }

    /// A backend with alpha: sprites go on sheets.
    pub fn with_alpha() -> ImageCapabilities {
        ImageCapabilities {
            transparency: true,
            ..full()
        }
    }

    /// Entry `i`: a sprite, `thing i`, at `out/e<i>.png`.
    pub fn entry(i: usize) -> AssetEntry {
        AssetEntry {
            prompt: format!("thing {i}"),
            ..fixtures::entry(&format!("e{i}"))
        }
    }

    pub fn spec_of(entries: Vec<AssetEntry>) -> AssetSpec {
        AssetSpec {
            entries,
            ..fixtures::spec()
        }
    }

    /// `n` plain sprites.
    pub fn sprites(n: usize) -> AssetSpec {
        spec_of((0..n).map(entry).collect())
    }

    type Progress = Arc<Mutex<Vec<(usize, usize, String)>>>;
    type ProgressFn = Box<dyn Fn(usize, usize, &str) + Send + Sync>;

    pub struct Harness {
        pub dir: TempDir,
        pub images: FakeImages,
        pub imaging: FakeImaging,
        pub turns: FakeTurns,
        /// The job's `vision_judge`.
        pub judge_enabled: bool,
        pub concurrency: usize,
        pub max_edge: u32,
        pub max_attempts: u32,
        pub cancel: CancellationToken,
        pub pregenerated: HashMap<String, ImageResult>,
        present: Vec<String>,
        progress: Progress,
        progress_fn: ProgressFn,
        sheets: Arc<Mutex<Vec<SheetOutcome>>>,
        sheet_fn: Box<dyn Fn(SheetOutcome) + Send + Sync>,
    }

    impl Harness {
        pub fn new(caps: ImageCapabilities) -> Self {
            let progress: Progress = Arc::default();
            let sheets: Arc<Mutex<Vec<SheetOutcome>>> = Arc::default();
            let (p, s) = (progress.clone(), sheets.clone());
            Self {
                dir: tempfile::tempdir().unwrap(),
                images: FakeImages::new(caps),
                imaging: FakeImaging::default(),
                turns: FakeTurns::new(false),
                judge_enabled: false,
                concurrency: 1,
                max_edge: 1024,
                max_attempts: 1,
                cancel: CancellationToken::new(),
                pregenerated: HashMap::new(),
                present: Vec::new(),
                progress,
                progress_fn: Box::new(move |n, total, id| {
                    p.lock_or_recover().push((n, total, id.to_string()))
                }),
                sheets,
                sheet_fn: Box::new(move |o| s.lock_or_recover().push(o)),
            }
        }

        /// A judge on a model that can see, with this choice of `enabled`.
        pub fn seeing(mut self, turns: FakeTurns, enabled: bool) -> Self {
            assert!(turns.vision);
            self.turns = turns;
            self.judge_enabled = enabled;
            self
        }

        pub fn deps<'a>(&'a self, code: Option<CodeTextureDeps<'a>>) -> GenerateDeps<'a> {
            GenerateDeps {
                images: &self.images,
                imaging: &self.imaging,
                caps: self.images.caps.clone(),
                concurrency: self.concurrency,
                max_edge: self.max_edge,
                max_attempts: self.max_attempts,
                judge: JudgeDeps {
                    enabled: self.judge_enabled,
                    judge: VisionJudge {
                        turns: &self.turns,
                        style_prompt: "flat pixel art",
                        anchor: ANCHOR,
                    },
                },
                cancel: self.cancel.clone(),
                workdir: self.dir.path(),
                progress: &*self.progress_fn,
                on_sheet: Some(&*self.sheet_fn),
                pregenerated: self.pregenerated.clone(),
                code_textures: code,
            }
        }

        pub async fn run(&self, spec: &AssetSpec) -> Vec<EntryResult> {
            generate_entries(spec, &self.deps(None)).await.unwrap()
        }

        /// Put a file at `rel` before the run, as a user's earlier run did.
        pub fn present(&mut self, rel: &str) {
            let path = self.dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"present").unwrap();
            self.present.push(rel.to_string());
        }

        /// Every file the run wrote, sorted. Files put there by
        /// [`Harness::present`] are left out.
        pub fn written(&self) -> Vec<String> {
            fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
                for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let path = e.path();
                    if path.is_dir() {
                        walk(&path, root, out);
                    } else if let Ok(rel) = path.strip_prefix(root) {
                        out.push(rel.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
            let mut out = Vec::new();
            walk(self.dir.path(), self.dir.path(), &mut out);
            out.retain(|f| !self.present.contains(f));
            out.sort();
            out
        }

        pub fn read(&self, rel: &str) -> Option<Vec<u8>> {
            std::fs::read(self.dir.path().join(rel)).ok()
        }

        /// Each progress call: done, total, id.
        pub fn progress(&self) -> Vec<(usize, usize, String)> {
            self.progress.lock_or_recover().clone()
        }

        pub fn sheets(&self) -> Vec<SheetOutcome> {
            self.sheets.lock_or_recover().clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use async_trait::async_trait;
    use serde_json::json;
    use tokio::sync::Notify;

    use super::super::deps::fake::FakeTurns;
    use super::super::deps::fake_images::{
        drawn, piece, png, stats, FakeImages, FakeImaging, PASS,
    };
    use super::super::deps::OpsImaging;
    use super::super::sheet_loop::{joined_hint, MAY_BE_JOINED};
    use super::super::spec::AssetEntry;
    use super::harness::*;
    use super::*;
    use crate::image_ops::checks::CheckName;
    use crate::image_ops::ops::{NormalizeResult, SplitResult};
    use crate::image_ops::profile::KindOverride;
    use crate::image_ops::stats::ImageStats;
    use crate::job_images::{ImageError, ImageErrorKind};

    fn statuses(results: &[EntryResult]) -> Vec<EntryStatus> {
        results.iter().map(|r| r.outcome.status).collect()
    }

    fn kind(kind: AssetKind, i: usize) -> AssetEntry {
        AssetEntry { kind, ..entry(i) }
    }

    fn err(kind: ImageErrorKind, message: &str) -> ImageError {
        ImageError::new(kind, message)
    }

    const ALPHA_LOW: ImageStats = stats(0.01, 3.0, 0.01);
    const FLAT: ImageStats = stats(0.5, 0.5, 0.01);
    const OFF_PALETTE: ImageStats = stats(0.5, 3.0, 0.5);

    #[test]
    fn escapes_workdir_catches_the_shapes_validation_catches() {
        assert!(escapes_workdir("../evil.png"));
        assert!(escapes_workdir("/etc/passwd"));
        assert!(escapes_workdir("C:\\evil.png"));
        assert!(escapes_workdir("a/../../evil.png"));
        assert!(!escapes_workdir("out/fine.png"));
        // A directory whose NAME contains dots is not an escape.
        assert!(!escapes_workdir("out/..hidden/f.png"));
    }

    #[test]
    fn the_run_can_be_sent_to_another_thread() {
        fn send<T: Send>(_: &T) {}
        let h = Harness::new(full());
        let spec = sprites(1);
        let deps = h.deps(None);
        let run = generate_entries(&spec, &deps);
        send(&run);
    }

    // Skipping what already exists.

    #[tokio::test]
    async fn regenerates_exactly_the_files_that_are_missing() {
        // Delete ten of a hundred, re-run, get exactly those ten back.
        let mut h = Harness::new(full());
        h.present("out/e1.png");
        h.present("out/e3.png");
        let results = h.run(&sprites(5)).await;
        assert_eq!(h.images.requests().len(), 3);
        assert_eq!(h.written(), ["out/e0.png", "out/e2.png", "out/e4.png"]);
        use EntryStatus::*;
        assert_eq!(statuses(&results), [Done, Skipped, Done, Skipped, Done]);
    }

    #[tokio::test]
    async fn records_no_attempts_and_no_seed_for_a_skipped_entry() {
        let mut h = Harness::new(full());
        h.present("out/e0.png");
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.outcome.attempts, 0);
        assert_eq!(r.outcome.seed, None);
        assert!(r.report.is_none());
    }

    // A texture the backend could not tile.

    fn seamy() -> FakeImaging {
        FakeImaging::default().measuring(vec![ImageStats {
            seam: Some(5.0),
            ..PASS
        }])
    }

    fn texture() -> AssetSpec {
        spec_of(vec![AssetEntry {
            seamless: Some(true),
            ..kind(AssetKind::Texture, 0)
        }])
    }

    #[tokio::test]
    async fn an_untiled_texture_is_kept_judged_without_the_seam_gate_and_reported() {
        // The run that lost all nine of its textures to a failed seam pass.
        let mut h = Harness::new(full());
        h.images = FakeImages::new(full()).replying(|_, _| {
            Ok(ImageResult {
                seam_failed: Some("vae encode compute failed".into()),
                ..drawn(42)
            })
        });
        h.imaging = seamy();
        let r = &h.run(&texture()).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Done);
        assert_eq!(h.written(), ["out/e0.png"]);
        assert_eq!(r.outcome.degraded, ["not seamless"]);
    }

    #[tokio::test]
    async fn still_gates_the_seam_on_a_texture_that_did_tile() {
        let mut h = Harness::new(full());
        h.imaging = seamy();
        let r = &h.run(&texture()).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Unresolved);
        assert_eq!(r.report.as_ref().unwrap().failed, [CheckName::Seam]);
    }

    // Per-kind profiles.

    #[tokio::test]
    async fn normalizes_with_the_entry_kind_and_its_resolved_profile() {
        // The branch that disables cropping for a texture must be decided in
        // exactly one place.
        let mut spec = spec_of(vec![
            kind(AssetKind::Sprite, 0),
            kind(AssetKind::Texture, 1),
        ]);
        spec.normalize.by_kind.insert(
            AssetKind::Texture,
            KindOverride {
                crop_enabled: Some(false),
                ..KindOverride::default()
            },
        );
        let h = Harness::new(full());
        h.run(&spec).await;
        let seen = h.imaging.normalized();
        assert_eq!(seen[0].1, AssetKind::Sprite);
        assert!(seen[0].0.crop.enabled);
        assert_eq!(seen[1].1, AssetKind::Texture);
        assert!(!seen[1].0.crop.enabled);
        assert!(seen[1].0.by_kind.is_empty());
    }

    #[tokio::test]
    async fn builds_the_request_from_the_resolved_profile_not_the_base() {
        // The request and the normalization have to agree about how big an
        // image is; they only do if both come from the same resolver. The
        // resolver clamps an upscale of 64 at 32 px to 1024.
        let mut spec = sprites(1);
        spec.normalize.upscale = 64;
        let mut h = Harness::new(full());
        h.max_edge = 4096;
        h.run(&spec).await;
        assert_eq!(h.images.requests()[0].width, 1024);
        assert_eq!(h.imaging.normalized()[0].0.upscale, 32);
    }

    // Concurrency.

    #[tokio::test]
    async fn keeps_at_most_concurrency_generations_in_flight() {
        let mut h = Harness::new(full());
        h.images.delay = Duration::from_millis(1);
        h.concurrency = 4;
        h.run(&sprites(8)).await;
        assert_eq!(h.images.peak(), 4);
    }

    /// The first drawing finishes only once the second has.
    struct Gated {
        calls: Mutex<u64>,
        second_done: Notify,
        finished: Mutex<Vec<u64>>,
    }

    #[async_trait]
    impl JobImageHost for Gated {
        fn drawing_model(&self) -> Option<crate::job_images::DrawingModel> {
            None
        }
        async fn capabilities(&self) -> ImageCapabilities {
            full()
        }
        async fn generate(
            &self,
            _: &ImageRequest,
            _: &CancellationToken,
        ) -> Result<ImageResult, ImageError> {
            let mine = {
                let mut c = self.calls.lock_or_recover();
                *c += 1;
                *c - 1
            };
            if mine == 0 {
                self.second_done.notified().await;
            }
            self.finished.lock_or_recover().push(mine);
            if mine == 1 {
                self.second_done.notify_one();
            }
            Ok(drawn(mine))
        }
    }

    #[tokio::test]
    async fn returns_results_in_entry_order_despite_out_of_order_completion() {
        // Two runs of the same spec must produce the same report.
        let gated = Gated {
            calls: Mutex::new(0),
            second_done: Notify::new(),
            finished: Mutex::new(Vec::new()),
        };
        let mut h = Harness::new(full());
        h.concurrency = 2;
        let spec = spec_of(vec![
            AssetEntry {
                id: "slow".into(),
                ..entry(0)
            },
            AssetEntry {
                id: "fast".into(),
                ..entry(1)
            },
        ]);
        let deps = GenerateDeps {
            images: &gated,
            ..h.deps(None)
        };
        let results = generate_entries(&spec, &deps).await.unwrap();
        assert_eq!(*gated.finished.lock_or_recover(), [1, 0]);
        let ids: Vec<&str> = results.iter().map(|r| r.outcome.id.as_str()).collect();
        assert_eq!(ids, ["slow", "fast"]);
        let seeds: Vec<Option<u64>> = results.iter().map(|r| r.outcome.seed).collect();
        assert_eq!(seeds, [Some(0), Some(1)]);
    }

    // Failures.

    #[tokio::test]
    async fn fails_one_entry_and_carries_on_with_the_rest() {
        // One missing model must not cost the other ninety-nine.
        let mut h = Harness::new(full());
        h.images = FakeImages::new(full()).replying(|n, _| {
            if n == 2 {
                Err(err(ImageErrorKind::Rejected, "no such checkpoint"))
            } else {
                Ok(drawn(1))
            }
        });
        let results = h.run(&sprites(3)).await;
        use EntryStatus::*;
        assert_eq!(statuses(&results), [Done, Failed, Done]);
        assert!(results[1]
            .outcome
            .reason
            .as_deref()
            .unwrap()
            .contains("no such checkpoint"));
        assert_eq!(h.written(), ["out/e0.png", "out/e2.png"]);
    }

    #[tokio::test]
    async fn does_not_retry_a_rejection() {
        let mut h = Harness::new(full());
        h.max_attempts = 3;
        h.images =
            FakeImages::new(full()).replying(|_, _| Err(err(ImageErrorKind::Rejected, "nope")));
        h.run(&sprites(1)).await;
        assert_eq!(h.images.requests().len(), 1);
    }

    #[tokio::test]
    async fn re_queues_a_backend_that_vanished_once_at_the_end_of_the_run() {
        // The remaining entries still run and the run finishes with a report.
        let mut h = Harness::new(full());
        h.images = FakeImages::new(full()).replying(|n, _| {
            if n == 2 {
                Err(err(ImageErrorKind::Unreachable, "connection refused"))
            } else {
                Ok(drawn(1))
            }
        });
        let results = h.run(&sprites(3)).await;
        assert!(results
            .iter()
            .all(|r| r.outcome.status == EntryStatus::Done));
        // Three entries, four calls: the second was tried twice, last.
        assert_eq!(h.images.requests().len(), 4);
        let order: Vec<String> = h.progress().into_iter().map(|p| p.2).collect();
        assert_eq!(order, ["e0", "e2", "e1"]);
    }

    #[tokio::test]
    async fn gives_up_on_a_re_queued_entry_that_fails_twice_without_a_third_try() {
        let mut h = Harness::new(full());
        h.images = FakeImages::new(full())
            .replying(|_, _| Err(err(ImageErrorKind::Timeout, "took too long")));
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(h.images.requests().len(), 2);
        assert_eq!(r.outcome.status, EntryStatus::Failed);
        assert!(r
            .outcome
            .reason
            .as_deref()
            .unwrap()
            .contains("took too long"));
    }

    #[tokio::test]
    async fn fails_an_entry_whose_output_path_escapes_and_writes_nothing() {
        // Re-checked here even though validation would also have caught it:
        // the spec may have been derived and rewritten since.
        let spec = spec_of(vec![
            AssetEntry {
                out: "../evil.png".into(),
                ..entry(0)
            },
            entry(1),
        ]);
        let h = Harness::new(full());
        let results = h.run(&spec).await;
        assert_eq!(results[0].outcome.status, EntryStatus::Failed);
        assert!(results[0]
            .outcome
            .reason
            .as_deref()
            .unwrap()
            .contains("escapes"));
        assert_eq!(h.images.requests().len(), 1);
        assert_eq!(h.written(), ["out/e1.png"]);
    }

    #[tokio::test]
    async fn fails_the_entry_not_the_run_when_writing_the_file_fails() {
        let h = Harness::new(full());
        // A file where the folder should be.
        std::fs::write(h.dir.path().join("out"), b"x").unwrap();
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Failed);
        assert!(r
            .outcome
            .reason
            .as_deref()
            .unwrap()
            .starts_with("Could not write out/e0.png"));
    }

    // Cancellation.

    #[tokio::test]
    async fn cancelling_stops_the_loop_and_writes_no_further_files() {
        let mut h = Harness::new(full());
        let cancel = h.cancel.clone();
        h.images = FakeImages::new(full()).replying(move |n, _| {
            if n >= 2 {
                cancel.cancel();
            }
            Ok(drawn(1))
        });
        let res = generate_entries(&sprites(4), &h.deps(None)).await;
        assert_eq!(res.unwrap_err(), TurnError::Cancelled);
        assert_eq!(h.images.requests().len(), 2);
        assert!(h.written().len() < 4);
    }

    #[tokio::test]
    async fn passes_on_a_backend_cancellation_rather_than_recording_a_failed_entry() {
        let mut h = Harness::new(full());
        h.images =
            FakeImages::new(full()).replying(|_, _| Err(err(ImageErrorKind::Cancelled, "stopped")));
        let res = generate_entries(&sprites(1), &h.deps(None)).await;
        assert_eq!(res.unwrap_err(), TurnError::Cancelled);
    }

    // Progress.

    #[tokio::test]
    async fn progress_counts_every_finished_entry_skipped_and_failed_included() {
        let spec = spec_of(vec![
            entry(0),
            entry(1),
            AssetEntry {
                out: "../evil.png".into(),
                ..entry(2)
            },
        ]);
        let mut h = Harness::new(full());
        h.present("out/e1.png");
        h.run(&spec).await;
        let seen = h.progress();
        assert_eq!(seen.iter().map(|p| p.0).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(seen.iter().all(|p| p.1 == 3));
    }

    // The quality gate.

    fn gated(max_attempts: u32, measured: Vec<ImageStats>) -> Harness {
        let mut h = Harness::new(full());
        h.max_attempts = max_attempts;
        h.imaging = FakeImaging::default().measuring(measured);
        h
    }

    #[tokio::test]
    async fn accepts_an_asset_that_passes_on_the_first_attempt_writing_it_once() {
        let h = gated(3, vec![PASS]);
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Done);
        assert_eq!(r.outcome.attempts, 1);
        assert_eq!(h.written(), ["out/e0.png"]);
    }

    #[tokio::test]
    async fn retries_a_failed_check_with_a_new_seed_and_an_amended_negative_prompt() {
        let h = gated(3, vec![FLAT, PASS]);
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Done);
        assert_eq!(r.outcome.attempts, 2);
        let reqs = h.images.requests();
        assert_eq!(reqs.len(), 2);
        assert_ne!(reqs[0].seed, reqs[1].seed);
        assert!(reqs[1].negative_prompt.contains("featureless"));
        assert!(!reqs[0].negative_prompt.contains("featureless"));
        assert_eq!(h.written(), ["out/e0.png"]);
    }

    #[tokio::test]
    async fn re_says_the_style_in_the_prompt_when_the_result_was_off_palette() {
        let h = gated(2, vec![OFF_PALETTE, PASS]);
        h.run(&sprites(1)).await;
        let prompt = &h.images.requests()[1].prompt;
        assert_eq!(prompt.matches("flat pixel art").count(), 2);
    }

    #[tokio::test]
    async fn keeps_the_best_attempt_of_an_entry_that_never_passes_and_says_so() {
        // The code built on the set needs a file to load; the spec marks it
        // rejected so Review assets can send it back.
        let h = gated(3, vec![ALPHA_LOW]);
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Unresolved);
        assert_eq!(r.outcome.attempts, 3);
        assert_eq!(r.outcome.kept, Some(true));
        assert_eq!(h.written(), ["out/e0.png"]);
        assert_eq!(h.images.requests().len(), 3);
    }

    fn worst_best_worse() -> Vec<ImageStats> {
        vec![
            stats(0.01, 0.5, 0.01),
            stats(0.5, 0.5, 0.01),
            stats(0.01, 0.5, 0.5),
        ]
    }

    #[tokio::test]
    async fn writes_the_best_attempt_not_the_last() {
        let h = gated(3, worst_best_worse());
        h.run(&sprites(1)).await;
        // The fake normalization returns `[n]` for its n-th call.
        assert_eq!(h.read("out/e0.png").unwrap(), [2]);
    }

    #[tokio::test]
    async fn keeps_the_best_report_across_attempts_not_the_last() {
        let h = gated(3, worst_best_worse());
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.report.as_ref().unwrap().failed, [CheckName::Entropy]);
    }

    #[tokio::test]
    async fn varies_the_seed_even_for_an_entry_that_pinned_one() {
        // A pinned seed that fails every check retries identically until the
        // budget runs out.
        let h = gated(3, vec![FLAT]);
        let spec = spec_of(vec![AssetEntry {
            seed: Some(7),
            ..entry(0)
        }]);
        h.run(&spec).await;
        let seeds: Vec<Option<u64>> = h.images.requests().iter().map(|r| r.seed).collect();
        assert_eq!(seeds[0], Some(7));
        let distinct: std::collections::HashSet<_> = seeds.iter().collect();
        assert_eq!(distinct.len(), 3);
    }

    #[tokio::test]
    async fn retries_an_image_normalization_refuses_rather_than_failing_the_entry() {
        // "Nothing left after removing the background" is a rejection like
        // any other: a blank generation, caught one step earlier.
        let mut h = Harness::new(full());
        h.max_attempts = 3;
        h.imaging = FakeImaging::default().normalizing(|n, _| {
            if n == 1 {
                Err("Nothing left after removing the background".into())
            } else {
                Ok(NormalizeResult {
                    bytes: vec![1, 2, 3, 4],
                    stats: PASS,
                })
            }
        });
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Done);
        assert_eq!(r.outcome.attempts, 2);
    }

    #[tokio::test]
    async fn records_unresolved_with_the_refusal_when_normalization_never_succeeds() {
        let mut h = Harness::new(full());
        h.max_attempts = 2;
        h.imaging = FakeImaging::default().normalizing(|_, _| Err("the image is empty".into()));
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Unresolved);
        assert!(r
            .outcome
            .reason
            .as_deref()
            .unwrap()
            .contains("the image is empty"));
        assert!(h.written().is_empty());
    }

    // The vision judge.

    fn verdict(ok: bool, reason: &str) -> serde_json::Value {
        json!({ "ok": ok, "reason": reason })
    }

    fn judged(max_attempts: u32, turns: FakeTurns) -> Harness {
        let mut h = Harness::new(full()).seeing(turns, true);
        h.max_attempts = max_attempts;
        h
    }

    #[tokio::test]
    async fn the_judge_is_not_asked_about_an_image_that_already_failed_the_free_checks() {
        // There is nothing to ask about a blank.
        let mut h = judged(1, FakeTurns::new(true).call(verdict(true, "fine")));
        h.imaging = FakeImaging::default().measuring(vec![ALPHA_LOW]);
        h.run(&sprites(1)).await;
        assert!(h.turns.seen().is_empty());
    }

    #[tokio::test]
    async fn rejects_a_passing_image_and_retries_when_the_judge_says_no() {
        let turns = FakeTurns::new(true)
            .call(verdict(false, "that is a hammer"))
            .call(verdict(true, "fine"));
        let h = judged(3, turns);
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Done);
        assert_eq!(r.outcome.attempts, 2);
        assert_eq!(h.written(), ["out/e0.png"]);
    }

    #[tokio::test]
    async fn records_the_judges_own_words_when_it_exhausts_the_budget() {
        let turns = FakeTurns::new(true)
            .call(verdict(false, "that is a hammer"))
            .call(verdict(false, "that is a hammer"));
        let h = judged(2, turns);
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Unresolved);
        assert_eq!(r.outcome.reason.as_deref(), Some("that is a hammer"));
        assert_eq!(r.outcome.kept, Some(true));
        assert_eq!(h.written(), ["out/e0.png"]);
    }

    #[tokio::test]
    async fn the_judge_is_handed_the_normalized_bytes_not_the_raw_generation() {
        // It is judging the asset the project will ship, not an intermediate.
        let h = judged(1, FakeTurns::new(true).call(verdict(true, "fine")));
        h.run(&sprites(1)).await;
        let seen = h.turns.seen();
        assert_eq!(seen[0].images, [ANCHOR.to_vec(), vec![1]]);
    }

    #[tokio::test]
    async fn accepts_when_the_judge_has_no_opinion() {
        // A turn that produced no judgement must not read as a rejection.
        let h = judged(1, FakeTurns::new(true));
        let r = &h.run(&sprites(1)).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Done);
    }

    // Sheets.

    /// Centres of a 2×2 layout of three subjects on a 1024 sheet.
    const THREE: [(f32, f32); 3] = [(256.0, 256.0), (768.0, 256.0), (512.0, 768.0)];

    /// Pieces as (cx, cy, lobes), and whether the backdrop was keyed.
    type Cut = (Vec<(f32, f32, u32)>, bool);

    /// Each cut is the next of `rounds`, then the last again: pieces as
    /// (cx, cy, lobes), and whether the backdrop was keyed.
    fn cutting(rounds: Vec<Cut>) -> FakeImaging {
        FakeImaging::default().splitting(move |n| {
            let (pieces, keyed) = &rounds[(n - 1).min(rounds.len() - 1)];
            Ok(SplitResult {
                pieces: pieces
                    .iter()
                    .map(|&(cx, cy, lobes)| piece(cx, cy, 200, 200, lobes, vec![7]))
                    .collect(),
                keyed: *keyed,
                palette: vec![0x1234_56ff],
            })
        })
    }

    fn at(centres: &[(f32, f32)]) -> Cut {
        (centres.iter().map(|&(x, y)| (x, y, 1)).collect(), false)
    }

    fn sheet_harness(rounds: Vec<Cut>) -> Harness {
        let mut h = Harness::new(with_alpha());
        h.imaging = cutting(rounds);
        h
    }

    #[tokio::test]
    async fn makes_three_sprites_from_one_transparent_request() {
        let h = sheet_harness(vec![at(&THREE)]);
        let results = h.run(&sprites(3)).await;
        let reqs = h.images.requests();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].transparent);
        assert_eq!((reqs[0].width, reqs[0].height), (1024, 1024));
        assert_eq!(h.written(), ["out/e0.png", "out/e1.png", "out/e2.png"]);
        assert!(results
            .iter()
            .all(|r| r.outcome.status == EntryStatus::Done && r.outcome.seed == Some(42)));
        let sheets = h.sheets();
        assert_eq!(sheets.len(), 1);
        let s = &sheets[0];
        assert_eq!((s.id.as_str(), s.round, s.exact), ("sprites", 1, true));
        assert_eq!((s.missing, s.merged), (0, 0));
    }

    #[tokio::test]
    async fn regenerates_the_subject_the_sheet_left_out_drawn_beside_finished_ones() {
        // The retry is padded with the group's finished subjects so it is
        // drawn at their scale; only its own cell is kept.
        let mut h = sheet_harness(vec![at(&[THREE[0], THREE[2]]), at(&THREE)]);
        h.max_attempts = 2;
        let results = h.run(&sprites(3)).await;
        let reqs = h.images.requests();
        assert_eq!(reqs.len(), 2);
        assert!(reqs[1].prompt.contains("three separate game sprites"));
        assert_eq!(h.written(), ["out/e0.png", "out/e1.png", "out/e2.png"]);
        let order: Vec<String> = h.progress().into_iter().map(|p| p.2).collect();
        assert_eq!(order, ["e0", "e2", "e1"]);
        let got: Vec<(EntryStatus, u32)> = results
            .iter()
            .map(|r| (r.outcome.status, r.outcome.attempts))
            .collect();
        use EntryStatus::Done;
        assert_eq!(got, [(Done, 1), (Done, 2), (Done, 1)]);
        let sheets: Vec<(u32, Vec<String>, u32)> = h
            .sheets()
            .into_iter()
            .map(|s| (s.round, s.subjects, s.missing))
            .collect();
        assert_eq!(
            sheets,
            [
                (1, vec!["e0".into(), "e1".into(), "e2".into()], 1),
                (2, vec!["e1".into()], 0)
            ]
        );
    }

    #[tokio::test]
    async fn records_a_subject_the_sheet_never_delivered_within_budget_as_unresolved() {
        let h = sheet_harness(vec![at(&[THREE[0], THREE[2]])]);
        let results = h.run(&sprites(3)).await;
        let o = &results[1].outcome;
        assert_eq!((o.status, o.attempts), (EntryStatus::Unresolved, 1));
        assert!(o
            .reason
            .as_deref()
            .unwrap()
            .contains("Missing from its sheet"));
        // Nothing was drawn for it, so there is nothing to keep.
        assert_eq!(o.kept, None);
        assert!(!h.written().contains(&"out/e1.png".to_string()));
    }

    #[tokio::test]
    async fn keeps_the_best_cut_of_a_subject_every_sheet_rejected() {
        let turns = FakeTurns::new(true)
            .call(verdict(true, ""))
            .call(verdict(false, "that is a hammer"))
            .call(verdict(true, ""));
        let mut h = Harness::new(with_alpha()).seeing(turns, true);
        h.imaging = cutting(vec![at(&THREE)]);
        let results = h.run(&sprites(3)).await;
        let o = &results[1].outcome;
        assert_eq!(o.status, EntryStatus::Unresolved);
        assert_eq!(o.kept, Some(true));
        assert_eq!(o.reason.as_deref(), Some("that is a hammer"));
        assert!(h.written().contains(&"out/e1.png".to_string()));
    }

    #[tokio::test]
    async fn keeps_textures_on_their_own_path() {
        let h = sheet_harness(vec![at(&[(512.0, 512.0)])]);
        h.run(&spec_of(vec![kind(AssetKind::Texture, 0), entry(1)]))
            .await;
        let reqs = h.images.requests();
        assert_eq!(reqs.len(), 2);
        assert!(!reqs[0].transparent);
        assert!(reqs[1].transparent);
    }

    #[tokio::test]
    async fn regenerates_only_the_subjects_not_already_on_disk_never_overwriting_the_rest() {
        // e1 is on disk. It is drawn again as padding, beside e0 and e2, but
        // its file is not touched.
        let mut h = sheet_harness(vec![at(&THREE)]);
        h.present("out/e1.png");
        let results = h.run(&sprites(3)).await;
        assert_eq!(results[1].outcome.status, EntryStatus::Skipped);
        assert!(h.images.requests()[0]
            .prompt
            .contains("three separate game sprites"));
        assert_eq!(h.written(), ["out/e0.png", "out/e2.png"]);
        assert_eq!(h.read("out/e1.png").unwrap(), b"present");
    }

    #[tokio::test]
    async fn pads_a_small_sheet_only_from_its_own_group() {
        let h = sheet_harness(vec![at(&[(512.0, 512.0)])]);
        let spec = spec_of(vec![
            AssetEntry {
                sheet: Some("weapons".into()),
                ..entry(0)
            },
            AssetEntry {
                sheet: Some("items".into()),
                prompt: "a coin".into(),
                ..entry(1)
            },
        ]);
        h.run(&spec).await;
        // Two sheets of one, each with nothing else in its group to borrow.
        let single: Vec<bool> = h
            .images
            .requests()
            .iter()
            .map(|r| r.prompt.contains("single game sprite"))
            .collect();
        assert_eq!(single, [true, true]);
    }

    /// The subjects the judge was asked about, by prompt.
    fn judged_subjects(turns: &FakeTurns) -> Vec<String> {
        turns
            .seen()
            .iter()
            .map(|t| {
                let line = t
                    .prompt
                    .lines()
                    .find(|l| l.starts_with("The asset is supposed to be: "))
                    .unwrap();
                line.trim_start_matches("The asset is supposed to be: ")
                    .to_string()
            })
            .collect()
    }

    #[tokio::test]
    async fn shows_a_suspect_piece_to_the_judge_even_when_the_judge_is_off() {
        // One subject missing makes the layout inexact, so the pieces that
        // were found were found by position alone, and a sword drawn where
        // the potion should be would pass every mechanical check.
        let mut h = Harness::new(with_alpha()).seeing(FakeTurns::new(true), false);
        h.imaging = cutting(vec![at(&[THREE[0], THREE[2]])]);
        h.run(&sprites(3)).await;
        assert_eq!(judged_subjects(&h.turns), ["thing 0", "thing 2"]);
    }

    fn stuck() -> Vec<Cut> {
        let (x, y) = THREE[1];
        vec![(
            vec![
                (THREE[0].0, THREE[0].1, 1),
                (x, y, 2),
                (THREE[2].0, THREE[2].1, 1),
            ],
            false,
        )]
    }

    #[tokio::test]
    async fn shows_a_piece_with_a_neighbour_stuck_to_it_to_the_judge_saying_what_to_look_for() {
        // The p25 player came out with a coin on its side; the layout was
        // exact, so nothing looked at it.
        let mut h = Harness::new(with_alpha()).seeing(FakeTurns::new(true), false);
        h.imaging = cutting(stuck());
        h.run(&sprites(3)).await;
        assert_eq!(judged_subjects(&h.turns), ["thing 1"]);
        assert!(h.turns.seen()[0].prompt.contains(&joined_hint("e1")));
        // The layout still came out as asked.
        assert!(h.sheets()[0].exact);
    }

    #[tokio::test]
    async fn writes_it_anyway_when_nobody_can_look_and_says_it_may_be_joined() {
        let h = sheet_harness(stuck());
        let results = h.run(&sprites(3)).await;
        assert!(h.written().contains(&"out/e1.png".to_string()));
        let joined = MAY_BE_JOINED.to_string();
        assert!(results[1].outcome.degraded.contains(&joined));
        assert!(!results[0].outcome.degraded.contains(&joined));
    }

    #[tokio::test]
    async fn does_not_judge_an_exact_sheet_when_the_judge_is_off() {
        let mut h = Harness::new(with_alpha()).seeing(FakeTurns::new(true), false);
        h.imaging = cutting(vec![at(&THREE)]);
        h.run(&sprites(3)).await;
        assert!(h.turns.seen().is_empty());
    }

    #[tokio::test]
    async fn reports_a_sheet_keyed_from_an_opaque_backdrop() {
        let h = sheet_harness(vec![(at(&THREE).0, true)]);
        h.run(&sprites(3)).await;
        assert!(h.sheets()[0].keyed);
        // The background goes with the call, so an opaque sheet can be keyed.
        assert!(h.imaging.splits()[0].background.is_some());
    }

    #[tokio::test]
    async fn re_queues_a_sheet_once_when_the_backend_is_briefly_unreachable() {
        let mut h = sheet_harness(vec![at(&THREE)]);
        h.images = FakeImages::new(with_alpha()).replying(|n, _| {
            if n == 1 {
                Err(err(ImageErrorKind::Unreachable, "down"))
            } else {
                Ok(drawn(42))
            }
        });
        let results = h.run(&sprites(3)).await;
        assert_eq!(h.images.requests().len(), 2);
        assert!(results
            .iter()
            .all(|r| r.outcome.status == EntryStatus::Done));
    }

    #[tokio::test]
    async fn cuts_the_anchor_sheet_from_the_image_the_anchor_stage_already_made() {
        // The approved anchor IS the first sheet: its assets must come from
        // that image, not from a fresh one nobody saw.
        let mut h = sheet_harness(vec![at(&THREE)]);
        h.pregenerated.insert("sprites".into(), drawn(5));
        let results = h.run(&sprites(3)).await;
        assert!(h.images.requests().is_empty());
        assert!(results
            .iter()
            .all(|r| r.outcome.status == EntryStatus::Done && r.outcome.seed == Some(5)));
    }

    #[tokio::test]
    async fn does_not_reuse_the_anchor_sheet_when_some_of_its_assets_are_already_on_disk() {
        // The cut would no longer line up with what is asked for.
        let mut h = sheet_harness(vec![at(&THREE[..2])]);
        h.present("out/e1.png");
        h.pregenerated.insert("sprites".into(), drawn(5));
        h.run(&sprites(3)).await;
        assert_eq!(h.images.requests().len(), 1);
    }

    #[tokio::test]
    async fn keeps_a_cut_piece_when_the_judge_it_was_sent_to_cannot_run_and_says_so() {
        // The run that found this: an inexact anchor sheet made both sprites
        // suspect, the forced judge called a chat model that was not loaded,
        // and two sprites that had passed every check were recorded as
        // failed.
        let down = || {
            Err(TurnError::Failed(
                "Failed to connect to the AI model. Is it still loading?".into(),
            ))
        };
        let turns = FakeTurns::new(true).reply(down()).reply(down());
        let mut h = Harness::new(with_alpha()).seeing(turns, false);
        h.imaging = cutting(vec![at(&[THREE[0], THREE[2]])]);
        let results = h.run(&sprites(3)).await;
        assert_eq!(results[0].outcome.status, EntryStatus::Done);
        assert_eq!(
            results[0].outcome.degraded,
            ["not checked by the judge — Failed to connect to the AI model. Is it still loading?"]
        );
        assert!(h.written().contains(&"out/e0.png".to_string()));
    }

    #[tokio::test]
    async fn quantizes_a_sheets_pieces_to_that_sheets_own_palette_not_the_anchors() {
        // The run that found this: an anchor of a sword and a potion has no
        // gold, and a gold coin was rejected three times for being gold.
        let h = sheet_harness(vec![at(&THREE)]);
        let mut spec = sprites(3);
        spec.normalize.palette = vec![0xff00_00ff];
        h.run(&spec).await;
        assert_eq!(h.imaging.splits()[0].palette_size, Some(16));
        let normalized = h.imaging.normalized();
        assert_eq!(normalized.len(), 3);
        for (profile, _) in normalized {
            assert_eq!(profile.palette, [0x1234_56ff]);
        }
    }

    async fn palette_normalized_with(caps: ImageCapabilities, k: AssetKind) -> Vec<u32> {
        let h = Harness::new(caps);
        let mut spec = spec_of(vec![kind(k, 0)]);
        spec.normalize.palette = vec![0xff00_00ff];
        h.run(&spec).await;
        h.imaging.normalized()[0].0.palette.clone()
    }

    #[tokio::test]
    async fn lets_a_lone_image_take_its_own_palette_too_on_a_backend_with_alpha() {
        assert!(palette_normalized_with(with_alpha(), AssetKind::Texture)
            .await
            .is_empty());
    }

    #[tokio::test]
    async fn still_imposes_the_anchor_palette_on_the_one_image_per_entry_path() {
        assert_eq!(
            palette_normalized_with(full(), AssetKind::Sprite).await,
            [0xff00_00ff]
        );
    }

    #[tokio::test]
    async fn keeps_the_sprite_palette_off_textures_on_that_path() {
        // The palette is the sprites'; ground drawn in it is ground they
        // vanish into.
        assert!(palette_normalized_with(full(), AssetKind::Texture)
            .await
            .is_empty());
    }

    // The real image pipeline, end to end.

    /// A diamond in four greens centred on (`cx`, `cy`), radius `r`.
    fn diamond(x: u32, y: u32, cx: u32, cy: u32, r: u32) -> [u8; 4] {
        let d = x.abs_diff(cx) + y.abs_diff(cy);
        if d >= r {
            return [0, 0, 0, 0];
        }
        match (x / 16 + y / 16) % 4 {
            0 => [30, 120, 30, 255],
            1 => [50, 150, 50, 255],
            2 => [70, 180, 70, 255],
            _ => [90, 210, 90, 255],
        }
    }

    #[tokio::test]
    async fn a_drawn_sprite_goes_through_the_real_pipeline_to_a_small_png() {
        let sprite = png(512, 512, |x, y| diamond(x, y, 256, 256, 200));
        let mut h = Harness::new(full());
        h.images = FakeImages::new(full()).replying(move |_, _| {
            Ok(ImageResult {
                bytes: sprite.clone(),
                ..drawn(3)
            })
        });
        let deps = GenerateDeps {
            imaging: &OpsImaging,
            ..h.deps(None)
        };
        let results = generate_entries(&sprites(1), &deps).await.unwrap();
        let r = &results[0];
        assert_eq!(r.outcome.status, EntryStatus::Done, "{:?}", r.report);
        let out = image::load_from_memory(&h.read("out/e0.png").unwrap()).unwrap();
        assert!(out.width() <= 32 && out.height() <= 32);
    }

    #[tokio::test]
    async fn a_drawn_sheet_is_cut_by_the_real_splitter() {
        let sheet = png(1024, 1024, |x, y| {
            THREE
                .iter()
                .map(|&(cx, cy)| diamond(x, y, cx as u32, cy as u32, 150))
                .find(|p| p[3] > 0)
                .unwrap_or([0, 0, 0, 0])
        });
        let mut h = Harness::new(with_alpha());
        h.images = FakeImages::new(with_alpha()).replying(move |_, _| {
            Ok(ImageResult {
                bytes: sheet.clone(),
                ..drawn(3)
            })
        });
        let deps = GenerateDeps {
            imaging: &OpsImaging,
            ..h.deps(None)
        };
        let results = generate_entries(&sprites(3), &deps).await.unwrap();
        assert_eq!(h.images.requests().len(), 1);
        assert!(h.sheets()[0].exact);
        assert!(
            results
                .iter()
                .all(|r| r.outcome.status == EntryStatus::Done),
            "{results:?}"
        );
        assert_eq!(h.written(), ["out/e0.png", "out/e1.png", "out/e2.png"]);
    }
}
