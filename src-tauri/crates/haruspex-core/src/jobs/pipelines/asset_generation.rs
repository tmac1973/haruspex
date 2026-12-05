//! `asset_generation`: a set of images a project needs, made to match. Ports
//! `src/lib/agent/jobs/types/asset-generation/pipeline.ts`. Still a port in
//! progress (#1541): the desktop window runs this job type.
//!
//! Five stages, whose indices never move ([`stages::SPEC`] and on):
//! 1. Spec: read the spec someone wrote, or derive one from the description
//!    in a turn that may read the project but not change it.
//! 2. Style anchor: reuse the committed anchor, or draw one and, when someone
//!    is there, have them approve it.
//! 3. Generate: every asset, matched to the anchor; textures and transition
//!    sets drawn in code when the job says so.
//! 4. Report: `REPORT-assets.md` and a contact sheet beside the spec.
//! 5. Handoff: start the job this run was chained ahead of, or the coding
//!    run.
//!
//! The run stores no result, as in the window: the assets and the report are
//! the files.

pub mod anchor;
pub mod code_texture;
pub mod config;
pub mod deps;
pub mod derive;
pub mod draw;
pub mod gate;
pub mod generate;
pub mod ground;
pub mod guards;
pub mod native_edge;
pub mod prompt_budget;
pub mod prompts;
pub mod recipes;
pub mod report;
pub mod request;
pub mod review;
pub mod sheet_loop;
pub mod sheets;
pub mod spec;
pub mod stages;
pub mod tools;
pub mod transitions;
pub mod types;
pub mod validate;
pub mod write;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use serde_json::{json, Map};

use crate::agent::deferred::recall_result_definition;
use crate::db::StepStats;
use crate::image_ops::checks::CheckReport;
use crate::image_ops::ops::image_contact_sheet;
use crate::image_ops::profile::NormalizeProfile;
use crate::jobs::chain_coding::{
    handoff_skipped, handoff_to_coding, handoff_to_next_job, run_trigger, CodingHandoff,
};
use crate::jobs::pipelines::{
    add_step_stats, step_stats_from_turn, PipelineContext, PipelineOutcome, TurnSpec, TurnTools,
    PROJECT_READ_TOOLS,
};
use crate::sync_util::LockExt;
use crate::time_util::now_ms;
use crate::tools::native::fs::resolve_path;

use anchor::{establish_anchor, AnchorDeps, ContextAnchorUser};
use code_texture::CodeTextureDeps;
use config::{
    AssetGenerationConfig, AssetRunMode, DEFAULT_ANCHOR_ATTEMPTS, DEFAULT_CONCURRENCY,
    DEFAULT_MAX_ATTEMPTS, DEFAULT_TARGET_SIZE, DEFAULT_TEXTURE_VARIANTS, DEFAULT_VISION_JUDGE,
    MAX_GENERATION_EDGE,
};
use deps::{tool_call_args, AssetTurns, ContextTurns, OpsImaging};
use draw::OpsCodeTextureDraw;
use gate::{JudgeDeps, VisionJudge};
use generate::{generate_entries, GenerateDeps};
use ground::ground_of;
use native_edge::{apply_job_size, native_edge_for, CatalogueEntry};
use prompt_budget::{fit_style, STYLE_BUDGET_CHARS};
use prompts::spec_derivation_prompt;
use recipes::{apply_code_textures, write_recipes, RecipeDeps};
use report::{render_asset_report, ReportInput};
use review::mark_rejections;
use spec::AssetSpec;
use stages::{
    anchor_stage_line, contact_sheet_cell, contact_sheet_inputs, contact_sheet_path_for,
    derive_attempt, derive_failed, derive_profile, derive_user_message, derived_spec_line,
    existing_spec_line, generate_stage_line, handoff_description, handoff_missing_note,
    missing_for_handoff, nothing_to_derive_from, read_existing_spec, report_path_for,
    report_sizing, report_stage_line, resized_note, resolve_licensing, same_palette, spec_text,
    GenerateSummary, LicenceEntry, ANCHOR, GENERATE, HANDOFF, MAX_DERIVE_ATTEMPTS, NO_BACKEND,
    NO_WORKDIR, REPORT, SPEC,
};
use tools::{submit_asset_spec_tool, SUBMIT_ASSET_SPEC_TOOL};
use transitions::{apply_transitions, run_transition, TransitionDeps};
use types::EntryOutcome;

/// The stages' titles, in step order: the step rows a run starts with.
pub const STAGE_TITLES: [&str; 5] = ["Spec", "Style anchor", "Generate", "Report", "Handoff"];

/// Tool rounds the spec's derivation may take to read the project.
const DERIVE_ITERATIONS: u32 = 40;

/// The step rows a run starts with.
pub fn plan_step_prompts() -> Vec<String> {
    STAGE_TITLES.iter().map(|t| t.to_string()).collect()
}

fn start(ctx: &PipelineContext, stage: usize) {
    ctx.start_step(stage as i64, STAGE_TITLES[stage]);
    ctx.emit_progress(STAGE_TITLES[stage]);
}

fn finish(ctx: &PipelineContext, stage: usize, output: &str, stats: Option<&StepStats>) {
    ctx.finish_step(stage as i64, output, stats);
}

/// `rel` in the working folder as text, or `None` when it cannot be read.
async fn read_text(workdir: &Path, rel: &str) -> Option<String> {
    let path = resolve_path(rel, Some(workdir)).ok()?;
    tokio::fs::read_to_string(path).await.ok()
}

/// `rel` in the working folder as bytes, or `None` when it cannot be read.
async fn read_bytes(workdir: &Path, rel: &str) -> Option<Vec<u8>> {
    let path = resolve_path(rel, Some(workdir)).ok()?;
    tokio::fs::read(path).await.ok()
}

async fn write_text(workdir: &Path, rel: &str, text: &str) -> Result<(), String> {
    guards::write_in_workdir(workdir, rel, text.as_bytes()).await
}

async fn write_spec(workdir: &Path, rel: &str, spec: &AssetSpec) -> Result<(), String> {
    write_text(workdir, rel, &spec_text(spec)).await
}

/// What the host's catalogue says, in the two shapes the stages read.
struct Catalogue {
    edges: Vec<CatalogueEntry>,
    licences: Vec<LicenceEntry>,
}

impl Catalogue {
    fn of(models: Vec<crate::job_images::CatalogueModel>) -> Self {
        Self {
            edges: models
                .iter()
                .map(|m| CatalogueEntry {
                    id: m.id.clone(),
                    filename: m.filename.clone(),
                    native_edge: m.native_edge,
                })
                .collect(),
            licences: models
                .into_iter()
                .map(|m| LicenceEntry {
                    id: m.id,
                    filename: m.filename,
                    license: m.license,
                    description: m.description,
                })
                .collect(),
        }
    }
}

/// A spec from the description, in turns that may read the project but not
/// change it; one retry with the problems quoted. What the turns spent.
async fn derive(
    ctx: &PipelineContext,
    cfg: &AssetGenerationConfig,
    spec_path: &str,
    profile: &NormalizeProfile,
) -> Result<(AssetSpec, Option<StepStats>), String> {
    let description = cfg
        .description
        .as_deref()
        .ok_or_else(|| nothing_to_derive_from(spec_path))?;
    let system = spec_derivation_prompt(description, spec_path);
    let mut problems: Vec<String> = Vec::new();
    let mut stats: Option<StepStats> = None;
    for attempt in 0..MAX_DERIVE_ATTEMPTS {
        ctx.check_cancelled()?;
        let tag = format!("spec-derive-{attempt}");
        let mut turn = TurnSpec::new(
            &tag,
            system.clone(),
            derive_user_message(attempt, &problems),
        );
        turn.max_iterations = DERIVE_ITERATIONS;
        turn.tools = TurnTools::Only(PROJECT_READ_TOOLS);
        turn.extra_tools = vec![recall_result_definition(), submit_asset_spec_tool()];
        turn.force_final_tool = Some(SUBMIT_ASSET_SPEC_TOOL.into());
        let started = now_ms();
        let res = ctx.run(turn).await;
        ctx.check_cancelled()?;
        let res = res?;
        let spent = step_stats_from_turn(&res, now_ms() - started);
        stats = Some(match stats {
            Some(so_far) => add_step_stats(&so_far, &spent),
            None => spent,
        });
        // The last call wins, as the window's capture keeps the last.
        let calls = tool_call_args(&res, SUBMIT_ASSET_SPEC_TOOL);
        match derive_attempt(calls.last(), profile) {
            Ok(spec) => return Ok((spec, stats)),
            Err(p) => problems = p,
        }
    }
    Err(derive_failed(&problems))
}

/// Tile everything the run produced into one sheet beside the spec. A review
/// aid, not an asset, so failing to build it is never fatal.
async fn write_contact_sheet(
    workdir: &Path,
    spec: &AssetSpec,
    entries: &[EntryOutcome],
    spec_path: &str,
) -> Option<String> {
    let produced = contact_sheet_inputs(spec, entries);
    if produced.is_empty() {
        return None;
    }
    let mut images = Vec::new();
    for rel in &produced {
        if let Some(bytes) = read_bytes(workdir, rel).await.filter(|b| !b.is_empty()) {
            images.push(bytes);
        }
    }
    if images.is_empty() {
        return None;
    }
    let cell = contact_sheet_cell(spec);
    let sheet = tokio::task::spawn_blocking(move || image_contact_sheet(images, cell))
        .await
        .ok()?
        .ok()?;
    let rel = contact_sheet_path_for(spec_path);
    guards::write_in_workdir(workdir, &rel, &sheet).await.ok()?;
    Some(rel)
}

/// Start the job this run was chained ahead of, or say why not. Never fails.
///
/// A chain with a 3D run after this one names it in `chain_next_job_id`; that
/// run starts the coding run. When it cannot start, the coding run is started
/// from here, so the chain still ends in code.
fn handoff(
    ctx: &PipelineContext,
    trigger: &str,
    cfg: &AssetGenerationConfig,
    spec_path: &str,
    entries: &[EntryOutcome],
) -> String {
    // The coding run's preflight can see which art is missing, so it plans
    // around a gap instead of writing code that loads a file nobody made.
    let missing = missing_for_handoff(entries);
    let note = handoff_missing_note(&missing);
    let to_coding = || {
        let mut extra = Map::new();
        // Set here, not carried: this run knows where the spec ended up, and
        // the preflight checks the plan's asset ids against it.
        extra.insert("asset_spec_path".into(), json!(spec_path));
        // Still listed in the spec, but no file was written.
        extra.insert("missing_assets".into(), json!(missing));
        handoff_to_coding(
            ctx,
            trigger,
            CodingHandoff {
                coding_run: cfg.coding_run.as_ref(),
                hand_off: cfg.hand_off,
                base_name: cfg.chain_base_name.as_deref(),
                coding_model: cfg.chain_coding_model.as_ref(),
                extra_config: extra,
                description: handoff_description(ctx.run_id, spec_path),
                missing_note: note.clone(),
                spec_path,
            },
        )
    };
    let Some(next_id) = cfg.chain_next_job_id else {
        return to_coding();
    };
    if let Some(skipped) = handoff_skipped(trigger, cfg.coding_run.as_ref(), cfg.hand_off) {
        return skipped;
    }
    // That run starts the coding run, but only this one knows what is missing.
    let fields = (!missing.is_empty()).then(|| {
        let mut fields = Map::new();
        fields.insert("missing_assets".into(), json!(missing));
        fields
    });
    if let Some(started) = handoff_to_next_job(ctx, next_id, fields.as_ref()) {
        return started;
    }
    format!("Could not start job {next_id}. {}", to_coding())
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let started_at = now_ms();
    let cfg = AssetGenerationConfig::parse(&ctx.type_config());
    let spec_path = cfg.resolve_spec_path().to_string();
    let trigger = run_trigger(ctx);
    // A chained run is unattended, whatever the config says. This keys on
    // the TRIGGER, not the stored mode: a hand-edited config must not park an
    // overnight chain on the anchor approval until morning.
    let attended = trigger != "chained" && cfg.run_mode == AssetRunMode::Attended;
    let report_path = report_path_for(&spec_path);
    let target_size = cfg.target_size.unwrap_or(DEFAULT_TARGET_SIZE);

    let workdir = ctx.workdir.clone().ok_or(NO_WORKDIR)?;
    // The availability gate refuses to enqueue without a backend, so this
    // covers only a run that waited in the queue while the setting changed.
    let images = ctx.core.job_images().ok_or(NO_BACKEND)?;
    let drawing = images.drawing_model().ok_or(NO_BACKEND)?;
    let catalogue = Catalogue::of(images.catalogue());
    let family = images.toolchest_family().await;
    let native_edge = |model: Option<&str>| {
        native_edge_for(model, Some(&drawing), family.as_deref(), &catalogue.edges)
    };

    // ── Spec ────────────────────────────────────────────────────────────
    start(ctx, SPEC);
    ctx.check_cancelled()?;
    let mut spec = match read_text(&workdir, &spec_path).await {
        Some(json) => {
            // A spec the user wrote is theirs: parsed and validated, never
            // silently rewritten. The one thing the job overrides is the
            // asset size, and it says so.
            let mut spec = read_existing_spec(&json, &spec_path)?;
            let mut resized = String::new();
            if let Some(size) = cfg.target_size {
                let edge = native_edge(spec.style.model.as_deref());
                let from = apply_job_size(&mut spec, size, edge);
                if from.is_some() {
                    write_spec(&workdir, &spec_path, &spec).await?;
                    resized = resized_note(from, size);
                }
            }
            finish(
                ctx,
                SPEC,
                &existing_spec_line(&spec_path, &spec, &resized),
                None,
            );
            spec
        }
        None => {
            // The upscale follows the MODEL: generation happens at
            // target_size * upscale, and each model has its own native edge.
            let profile =
                derive_profile(NormalizeProfile::default(), target_size, native_edge(None));
            let (spec, stats) = derive(ctx, &cfg, &spec_path, &profile).await?;
            write_spec(&workdir, &spec_path, &spec).await?;
            finish(
                ctx,
                SPEC,
                &derived_spec_line(&spec_path, &spec),
                stats.as_ref(),
            );
            spec
        }
    };
    let entry_count = spec.entries.len();

    // Asked once per run, not per entry: a backend that changed its mind
    // mid-run would degrade half the set. Asked before the anchor, because
    // whether the anchor is a real sheet depends on it.
    let caps = images.capabilities().await;
    let turns = ContextTurns::new(ctx);

    // ── Style anchor ────────────────────────────────────────────────────
    start(ctx, ANCHOR);
    ctx.check_cancelled()?;
    let user = ContextAnchorUser { ctx };
    let anchored = establish_anchor(
        &spec,
        &AnchorDeps {
            workdir: &workdir,
            profile: &spec.normalize,
            anchor_attempts: cfg.anchor_attempts.unwrap_or(DEFAULT_ANCHOR_ATTEMPTS),
            attended,
            cancel: &ctx.cancel,
            images: images.as_ref(),
            user: &user,
            caps: Some(&caps),
        },
        MAX_GENERATION_EDGE,
    )
    .await?;
    let prior_palette = std::mem::take(&mut spec.normalize.palette);
    spec = anchored.spec.clone();
    // The palette now lives in the spec, versioned with the entries it
    // governs. Written only when it changed: this file is the user's, and a
    // re-run that reuses the committed anchor must not dirty their tree.
    if !same_palette(&prior_palette, &spec.normalize.palette) {
        write_spec(&workdir, &spec_path, &spec).await?;
    }
    finish(ctx, ANCHOR, &anchor_stage_line(&anchored.outcome), None);

    // ── Generate ────────────────────────────────────────────────────────
    start(ctx, GENERATE);
    ctx.check_cancelled()?;
    // Textures drawn in code need a recipe first, written by the model in
    // one turn for the whole set, and saved in the spec for a re-run.
    let code_textures = cfg.code_textures == Some(true);
    let vision_judge = cfg.vision_judge.unwrap_or(DEFAULT_VISION_JUDGE);
    let mut recipes_failed = HashMap::new();
    // The anchor's sprites, which every code-drawn tile must show them up on.
    let ground = if code_textures {
        let anchor = anchored.image.clone();
        let profile = spec.normalize.clone();
        tokio::task::spawn_blocking(move || ground_of(&anchor, &profile))
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    let recipe_deps = RecipeDeps {
        turns: &turns,
        tone: ground.as_ref().map(|g| g.tone),
    };
    if code_textures {
        ctx.emit_progress("Writing texture recipes…");
        let r = write_recipes(&spec, &recipe_deps).await?;
        recipes_failed = r.failed;
        if !r.written.is_empty() {
            spec = r.spec;
            write_spec(&workdir, &spec_path, &spec).await?;
        }
        ctx.check_cancelled()?;
    }
    let variants = cfg.texture_variants.unwrap_or(DEFAULT_TEXTURE_VARIANTS);
    let tile_size = draw::tile_size(&spec);
    let sheets = Mutex::new(Vec::new());
    let generated = {
        let progress = |n: usize, total: usize, id: &str| {
            ctx.emit_progress(format!("{n}/{total} — {id}"));
        };
        let on_sheet = |o| sheets.lock_or_recover().push(o);
        let draw = OpsCodeTextureDraw::new(&spec, tile_size, ground.as_ref(), &recipe_deps);
        let deps = GenerateDeps {
            images: images.as_ref(),
            imaging: &OpsImaging,
            caps: caps.clone(),
            concurrency: cfg.concurrency.unwrap_or(DEFAULT_CONCURRENCY) as usize,
            max_edge: MAX_GENERATION_EDGE,
            max_attempts: cfg.max_attempts.unwrap_or(DEFAULT_MAX_ATTEMPTS),
            judge: JudgeDeps {
                // Never fail an entry for a capability the user does not have.
                enabled: vision_judge,
                judge: VisionJudge {
                    turns: &turns,
                    style_prompt: &spec.style.prompt,
                    anchor: &anchored.image,
                },
            },
            cancel: ctx.cancel.clone(),
            workdir: &workdir,
            progress: &progress,
            on_sheet: Some(&on_sheet),
            pregenerated: anchored
                .pregenerated
                .iter()
                .map(|p| (p.sheet_id.clone(), p.result.clone()))
                .collect(),
            code_textures: code_textures.then(|| CodeTextureDeps {
                variants,
                // The recipe chooses its colours from the set's; the palette
                // comes from a sheet of sprites and can lack water blue.
                with_sprites: draw.with_sprites(),
                recipe_failures: recipes_failed.clone(),
                draw: &draw,
            }),
        };
        generate_entries(&spec, &deps).await?
    };
    let sheets = sheets.into_inner().unwrap_or_else(|e| e.into_inner());
    let entries: Vec<EntryOutcome> = generated.iter().map(|g| g.outcome.clone()).collect();
    // Kept-but-rejected entries are marked in the spec, for Review assets and
    // for the coding run; ones accepted this time are unmarked.
    let drawn = apply_code_textures(&spec, &entries);
    let marked = mark_rejections(drawn.as_ref().unwrap_or(&spec), &entries);
    if let Some(next) = marked.or(drawn) {
        spec = next;
        write_spec(&workdir, &spec_path, &spec).await?;
    }
    // Sets are drawn from code-drawn textures' recipes, after them.
    let mut transitions = Vec::new();
    if code_textures {
        let judge = VisionJudge {
            turns: &turns,
            style_prompt: &spec.style.prompt,
            anchor: &anchored.image,
        };
        // The window's revision turn for an edge carries no tone.
        let edge_recipes = RecipeDeps {
            turns: &turns,
            tone: None,
        };
        let deps = TransitionDeps {
            spec: &spec,
            tile_size,
            workdir: &workdir,
            cancel: &ctx.cancel,
            judge: (turns.vision_supported() && vision_judge).then_some(&judge),
            recipes: &edge_recipes,
        };
        for t in spec.transitions.iter().flatten() {
            ctx.emit_progress(format!("Drawing transition set {}…", t.id));
            transitions.push(run_transition(t, &deps).await?);
        }
    }
    if let Some(next) = apply_transitions(&spec, &transitions) {
        spec = next;
        write_spec(&workdir, &spec_path, &spec).await?;
    }
    finish(
        ctx,
        GENERATE,
        &generate_stage_line(&GenerateSummary {
            spec: &spec,
            entries: &entries,
            entry_count,
            code_textures,
            variants,
            transitions: &transitions,
            sheets: &sheets,
        }),
        turns.take_stats().as_ref(),
    );

    // ── Report ──────────────────────────────────────────────────────────
    start(ctx, REPORT);
    ctx.check_cancelled()?;
    let sheet_path = write_contact_sheet(&workdir, &spec, &entries, &spec_path).await;
    let reports: HashMap<String, CheckReport> = generated
        .iter()
        .filter_map(|g| g.report.clone().map(|r| (g.outcome.id.clone(), r)))
        .collect();
    let licensing = resolve_licensing(&spec, Some(&drawing), &catalogue.licences);
    let report = render_asset_report(&ReportInput {
        spec: &spec,
        spec_path: &spec_path,
        anchor: Some(&anchored.outcome),
        entries: &entries,
        reports: &reports,
        sheets: &sheets,
        transitions: &transitions,
        contact_sheet: sheet_path.as_deref(),
        // Said once in the document, not once per entry.
        judge_skipped: vision_judge && !turns.vision_supported(),
        licensing: &licensing,
        style_truncated: fit_style(&spec.style.prompt, STYLE_BUDGET_CHARS).truncated,
        sizing: report_sizing(&spec, native_edge(spec.style.model.as_deref())),
        started_at,
        finished_at: now_ms(),
    });
    write_text(&workdir, &report_path, &report).await?;
    finish(
        ctx,
        REPORT,
        &report_stage_line(&entries, &report_path, sheet_path.as_deref()),
        None,
    );

    // ── Handoff ─────────────────────────────────────────────────────────
    start(ctx, HANDOFF);
    ctx.check_cancelled()?;
    let line = handoff(ctx, &trigger, &cfg, &spec_path, &entries);
    finish(ctx, HANDOFF, &line, None);

    Ok(PipelineOutcome::none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steps_are_the_five_stages_in_index_order() {
        let steps = plan_step_prompts();
        assert_eq!(steps.len(), 5);
        assert_eq!(steps[SPEC], "Spec");
        assert_eq!(steps[ANCHOR], "Style anchor");
        assert_eq!(steps[GENERATE], "Generate");
        assert_eq!(steps[REPORT], "Report");
        assert_eq!(steps[HANDOFF], "Handoff");
    }

    #[test]
    fn the_catalogue_is_read_in_both_shapes() {
        let c = Catalogue::of(vec![crate::job_images::CatalogueModel {
            id: "ming".into(),
            filename: "ming.gguf".into(),
            native_edge: 1024,
            license: "MIT".into(),
            description: "Ming-Image".into(),
        }]);
        assert_eq!(c.edges[0].native_edge, 1024);
        assert_eq!(c.licences[0].license, "MIT");
        assert_eq!(c.licences[0].filename, "ming.gguf");
    }
}
