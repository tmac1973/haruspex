//! The pure parts of the run's stages. Ports the helpers of
//! `src/lib/agent/jobs/types/asset-generation/pipeline.ts`: the stage
//! indices, reading a spec someone wrote, deriving one from a description,
//! the licensing lookup, and every stage's output line.
//!
//! `run` reads files, asks the model and draws. What it decides, and what it
//! says about it, is here, so both can be tested without a model or a disk.
//! Where the TypeScript asks the window for something (the drawing model, the
//! image catalogue, the default profile), the caller passes it in, as
//! `native_edge` does.

use crate::image_ops::profile::NormalizeProfile;
use crate::job_images::DrawingModel;

use super::config::{DEFAULT_TARGET_SIZE, MAX_GENERATION_EDGE};
use super::derive::derive_spec;
use super::native_edge::upscale_for_edge;
use super::prompts::spec_retry_prompt;
use super::report::{Licensing, Sizing, StatusCounts};
use super::spec::{kind_name, parse_asset_spec, AssetSpec};
use super::tools::SUBMIT_ASSET_SPEC_TOOL;
use super::transitions::TransitionOutcome;
use super::types::{
    AnchorApproval, AnchorOutcome, AnchorSource, EntryOutcome, EntryStatus, SheetOutcome,
};
use super::validate::validate_asset_spec;
use super::write::render_asset_spec;

/// The stages, declared here so their indices never move.
pub const SPEC: usize = 0;
pub const ANCHOR: usize = 1;
pub const GENERATE: usize = 2;
pub const REPORT: usize = 3;
pub const HANDOFF: usize = 4;

/// One retry with the problems quoted, then the stage fails honestly.
pub const MAX_DERIVE_ATTEMPTS: u32 = 2;

/// Why a run with no working folder fails.
pub const NO_WORKDIR: &str = "No working directory — the job needs somewhere to write assets.";

/// Why a run fails when no image backend is configured any more. The
/// availability gate refuses to enqueue without one, so this covers only a
/// run that waited in the queue while the setting changed.
pub const NO_BACKEND: &str = "No image backend configured — Settings → Image generation.";

/// What a derivation turn that called no tool is told on the retry.
pub const NO_SPEC_SUBMITTED: &str = "No spec was submitted — call the tool.";

/// Why a run with no spec and no description fails.
pub fn nothing_to_derive_from(spec_path: &str) -> String {
    format!(
        "No spec at {spec_path} and nothing to write one from — set a spec path that \
         exists, or describe what to make."
    )
}

/// How many of each kind, for the stage output: `2 sprite, 1 texture`, in
/// the order each kind first appears.
pub fn breakdown(spec: &AssetSpec) -> String {
    let mut by_kind: Vec<(&str, usize)> = Vec::new();
    for e in &spec.entries {
        let k = kind_name(e.kind);
        match by_kind.iter_mut().find(|(name, _)| *name == k) {
            Some((_, n)) => *n += 1,
            None => by_kind.push((k, 1)),
        }
    }
    if by_kind.is_empty() {
        return "nothing".to_string();
    }
    by_kind
        .iter()
        .map(|(k, n)| format!("{n} {k}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether the anchor left the palette as it was. The spec is rewritten only
/// when it changed: a re-run that reuses the committed anchor would
/// otherwise dirty the user's working tree on every run.
pub fn same_palette(a: &[u32], b: &[u32]) -> bool {
    a == b
}

/// The folder part of `path`, with its slash, or `""`.
fn folder_of(path: &str) -> &str {
    path.rfind('/').map_or("", |slash| &path[..=slash])
}

/// The report lands beside the spec (`reportPathFor`).
pub fn report_path_for(spec_path: &str) -> String {
    format!("{}REPORT-assets.md", folder_of(spec_path))
}

/// The contact sheet lands beside the spec too.
pub fn contact_sheet_path_for(spec_path: &str) -> String {
    format!("{}contact-sheet.png", folder_of(spec_path))
}

/// A spec the user wrote: parsed and validated, never silently rewritten. A
/// run that "fixes" someone's file by replacing it has destroyed the thing it
/// was asked to work from. The error is the run's.
pub fn read_existing_spec(json: &str, spec_path: &str) -> Result<AssetSpec, String> {
    let spec = parse_asset_spec(json).map_err(|errors| {
        format!(
            "The spec at {spec_path} could not be read:\n{}",
            errors.join("\n")
        )
    })?;
    let problems = validate_asset_spec(&spec);
    if !problems.is_empty() {
        return Err(format!(
            "The spec at {spec_path} has problems:\n{}",
            problems.join("\n")
        ));
    }
    Ok(spec)
}

/// What the spec stage says when the job's size replaced the spec's
/// (`applyJobSize` returned `from`). Empty when nothing changed.
pub fn resized_note(from: Option<u32>, target_size: u32) -> String {
    match from {
        Some(from) => format!(
            "\nAsset size changed from {from} to {target_size} px to match the job. \
             Assets already on disk keep their old size; delete them to remake them."
        ),
        None => String::new(),
    }
}

/// The spec stage's output for a spec that was already there.
pub fn existing_spec_line(spec_path: &str, spec: &AssetSpec, resized: &str) -> String {
    format!(
        "{spec_path} — {} asset(s): {}{resized}",
        spec.entries.len(),
        breakdown(spec)
    )
}

/// The profile a derived spec gets: the shipped default (`base`) at the job's
/// size, with the upscale following the MODEL. Generation happens at
/// `target_size * upscale`, and SDXL draws artefacts below its native 1024
/// just as SD1.5 degrades above 512. `native_edge` is
/// `native_edge::native_edge_for` with no model pinned.
pub fn derive_profile(
    base: NormalizeProfile,
    target_size: u32,
    native_edge: Option<u32>,
) -> NormalizeProfile {
    let upscale = native_edge.map_or(base.upscale, |edge| upscale_for_edge(target_size, edge));
    NormalizeProfile {
        target_size,
        upscale,
        ..base
    }
}

/// The derivation turn's user message: the ask, then on a retry the
/// problems quoted.
pub fn derive_user_message(attempt: u32, problems: &[String]) -> String {
    if attempt == 0 {
        format!("List the images this project needs, then call {SUBMIT_ASSET_SPEC_TOOL}.")
    } else {
        spec_retry_prompt(problems)
    }
}

/// A spec from one derivation turn's `submit_asset_spec` arguments, or its
/// problems for the retry. `None` is a turn that called no tool.
pub fn derive_attempt(
    payload: Option<&serde_json::Value>,
    profile: &NormalizeProfile,
) -> Result<AssetSpec, Vec<String>> {
    let Some(payload) = payload else {
        return Err(vec![NO_SPEC_SUBMITTED.to_string()]);
    };
    let candidate = derive_spec(payload, profile.clone());
    let problems = validate_asset_spec(&candidate);
    if problems.is_empty() {
        Ok(candidate)
    } else {
        Err(problems)
    }
}

/// Why the spec stage fails after every attempt.
pub fn derive_failed(problems: &[String]) -> String {
    format!(
        "Could not write a usable spec after {MAX_DERIVE_ATTEMPTS} attempts:\n{}",
        problems.join("\n")
    )
}

/// The spec stage's output for a spec it wrote.
pub fn derived_spec_line(spec_path: &str, spec: &AssetSpec) -> String {
    format!(
        "Wrote {spec_path} — {} asset(s): {}\n\nStyle: {}",
        spec.entries.len(),
        breakdown(spec),
        spec.style.prompt
    )
}

/// The spec as the run writes it, for `write_text`.
pub fn spec_text(spec: &AssetSpec) -> String {
    render_asset_spec(spec)
}

/// The anchor stage's output.
pub fn anchor_stage_line(anchor: &AnchorOutcome) -> String {
    let how = match anchor.source {
        AnchorSource::Reused => format!("Reused the committed anchor at {}", anchor.image_path),
        AnchorSource::Generated => format!(
            "Generated a style anchor in {} attempt(s) → {}",
            anchor.attempts, anchor.image_path
        ),
    };
    let who = match anchor.approval {
        AnchorApproval::Auto => "Accepted automatically — nobody saw it.",
        AnchorApproval::Approved => "Approved.",
    };
    format!("{how}\nPalette: {} colour(s).\n{who}", anchor.palette_size)
}

/// One entry in a catalogue of image models, as the window's `image_models`
/// command lists it: what the report says about its licence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LicenceEntry {
    pub id: String,
    pub filename: String,
    pub license: String,
    /// The model's name as people know it.
    pub description: String,
}

/// What is known about the licence of everything that shaped this run
/// (`resolveLicensing`).
///
/// The catalogue answers only for a checkpoint Haruspex downloaded. A
/// hand-placed file, or whatever ComfyUI has configured, is unknown rather
/// than given the benefit of the doubt, and any LoRA the spec named is
/// unknown regardless. `drawing` is the model a drawing goes to when the
/// spec names none; pass an empty catalogue when it could not be read.
pub fn resolve_licensing(
    spec: &AssetSpec,
    drawing: Option<&DrawingModel>,
    catalogue: &[LicenceEntry],
) -> Licensing {
    let loras: Vec<String> = spec
        .style
        .loras
        .iter()
        .flatten()
        .map(|l| l.name.clone())
        .filter(|n| !crate::jobs::specs::assets::js_trim(n).is_empty())
        .collect();
    // Named even when the spec leaves it to the backend: "the configured
    // default" tells a reader nothing about what made their art.
    let pinned = crate::jobs::specs::assets::js_trim(spec.style.model.as_deref().unwrap_or(""));
    let model = if pinned.is_empty() {
        drawing.map_or("", |d| d.model.as_str())
    } else {
        pinned
    };
    // A model with no file name matches by id alone: every name ends with "".
    if let Some(m) = catalogue.iter().find(|m| {
        m.id == model
            || (!m.filename.is_empty() && (m.filename == model || model.ends_with(&m.filename)))
    }) {
        return Licensing {
            model_name: m.description.clone(),
            model_license: Some(m.license.clone()),
            loras,
        };
    }
    Licensing {
        model_name: if model.is_empty() {
            "the backend's configured default".to_string()
        } else {
            model.to_string()
        },
        model_license: None,
        loras,
    }
}

/// Which coherence layers the run did without, and how many entries each
/// cost, in one line. Empty when nothing was degraded.
pub fn degraded_summary(entries: &[EntryOutcome]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for d in entries.iter().flat_map(|e| &e.degraded) {
        match counts.iter_mut().find(|(name, _)| *name == d.as_str()) {
            Some((_, n)) => *n += 1,
            None => counts.push((d, 1)),
        }
    }
    if counts.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = counts.iter().map(|(d, n)| format!("{d} ({n})")).collect();
    format!("Degraded: {}.", parts.join("; "))
}

/// The stage line for sheets: how many cut exactly leads, as in the report.
pub fn sheet_summary(sheets: &[SheetOutcome]) -> String {
    let exact = sheets.iter().filter(|s| s.exact).count();
    let keyed = sheets.iter().filter(|s| s.keyed).count();
    let keyed = if keyed > 0 {
        format!(", {keyed} keyed from an opaque backdrop")
    } else {
        String::new()
    };
    format!("Sheets: {exact} of {} cut exactly{keyed}.", sheets.len())
}

/// The stage's line about transition sets, or none.
pub fn transition_summary(
    spec: &AssetSpec,
    outcomes: &[TransitionOutcome],
    code_textures: bool,
) -> Vec<String> {
    if spec.transitions.as_ref().is_none_or(Vec::is_empty) {
        return Vec::new();
    }
    if !code_textures {
        return vec![
            "Transition sets were skipped: they are drawn from code-drawn textures (Draw \
             textures in code)."
                .to_string(),
        ];
    }
    let drawn = outcomes
        .iter()
        .filter(|o| matches!(o.status, EntryStatus::Done | EntryStatus::Unresolved))
        .count();
    vec![format!(
        "{drawn} transition set(s) drawn of {}.",
        outcomes.len()
    )]
}

/// What the generate stage did, for its output.
pub struct GenerateSummary<'a> {
    pub spec: &'a AssetSpec,
    pub entries: &'a [EntryOutcome],
    /// How many entries the spec had when the stage began.
    pub entry_count: usize,
    pub code_textures: bool,
    /// Tiles per code-drawn texture.
    pub variants: u32,
    pub transitions: &'a [TransitionOutcome],
    pub sheets: &'a [SheetOutcome],
}

/// The generate stage's output.
pub fn generate_stage_line(g: &GenerateSummary<'_>) -> String {
    let t: StatusCounts = super::report::count_by_status(g.entries);
    let mut lines = vec![format!(
        "{} generated, {} already present, {} failed of {}.",
        t.done, t.skipped, t.failed, g.entry_count
    )];
    let code_drawn = g
        .entries
        .iter()
        .filter(|e| e.code_drawn == Some(true))
        .count();
    if g.code_textures && code_drawn > 0 {
        lines.push(format!(
            "{code_drawn} texture(s) drawn in code, {} tile(s) each.",
            g.variants
        ));
    }
    lines.extend(transition_summary(g.spec, g.transitions, g.code_textures));
    if !g.sheets.is_empty() {
        lines.push(sheet_summary(g.sheets));
    }
    let degraded = degraded_summary(g.entries);
    if !degraded.is_empty() {
        lines.push(degraded);
    }
    lines.join("\n")
}

/// The files to tile into the contact sheet: every entry the run produced
/// or found on disk, in the outcomes' order.
pub fn contact_sheet_inputs(spec: &AssetSpec, entries: &[EntryOutcome]) -> Vec<String> {
    entries
        .iter()
        .filter(|e| matches!(e.status, EntryStatus::Done | EntryStatus::Skipped))
        .filter_map(|e| spec.entries.iter().find(|x| x.id == e.id))
        .map(|x| x.out.clone())
        .collect()
}

/// A contact sheet cell: four times the target size, since a 32 px asset is
/// illegible at 32 px.
pub fn contact_sheet_cell(spec: &AssetSpec) -> u32 {
    let target = match spec.normalize.target_size {
        0 => DEFAULT_TARGET_SIZE,
        n => n,
    };
    target * 4
}

/// The edge the report says assets were generated at, and the model's own.
pub fn report_sizing(spec: &AssetSpec, native_edge: Option<u32>) -> Sizing {
    Sizing {
        edge: spec
            .normalize
            .target_size
            .saturating_mul(spec.normalize.upscale)
            .min(MAX_GENERATION_EDGE),
        native_edge,
    }
}

/// Entries the run did not produce and did not keep: not on disk.
fn not_on_disk(e: &EntryOutcome) -> bool {
    e.kept != Some(true)
}

/// The report stage's output. The missing count leads: it is the only
/// number in the report that asks the user to do something.
pub fn report_stage_line(
    entries: &[EntryOutcome],
    report_path: &str,
    contact_sheet: Option<&str>,
) -> String {
    // Failed (the backend or a write gave up) and unresolved (never passed
    // its checks) are both assets the run did not produce.
    let missing = entries
        .iter()
        .filter(|e| matches!(e.status, EntryStatus::Unresolved | EntryStatus::Failed))
        .filter(|e| not_on_disk(e))
        .count();
    let kept = entries.iter().filter(|e| e.kept == Some(true)).count();
    let mut lines = vec![if missing > 0 {
        format!("{missing} asset(s) could not be produced — see {report_path}.")
    } else if kept > 0 {
        "Every asset is on disk.".to_string()
    } else {
        "Every asset passed.".to_string()
    }];
    if kept > 0 {
        lines.push(format!(
            "{kept} kept despite failing their checks — marked for Review assets."
        ));
    }
    lines.push(match contact_sheet {
        Some(sheet) => format!("Report: {report_path}, contact sheet: {sheet}"),
        None => format!("Report: {report_path}"),
    });
    lines.join("\n")
}

/// The ids the coding run is told are NOT on disk: every entry neither done,
/// skipped nor kept. Its preflight plans around a gap instead of writing
/// code that loads a file nobody made.
pub fn missing_for_handoff(entries: &[EntryOutcome]) -> Vec<String> {
    entries
        .iter()
        .filter(|e| !matches!(e.status, EntryStatus::Done | EntryStatus::Skipped))
        .filter(|e| not_on_disk(e))
        .map(|e| e.id.clone())
        .collect()
}

/// The note the hand-off adds about missing art, or `""`.
pub fn handoff_missing_note(missing: &[String]) -> String {
    if missing.is_empty() {
        return String::new();
    }
    format!(
        " {} asset(s) could not be produced and are NOT on disk: {}.",
        missing.len(),
        missing.join(", ")
    )
}

/// The coding run's description, when this run starts it.
pub fn handoff_description(run_id: i64, spec_path: &str) -> String {
    format!(
        "Started automatically by asset-generation run {run_id}. The asset spec is at \
         {spec_path}."
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::spec::fixtures::{entry, spec};
    use super::*;
    use crate::image_ops::profile::AssetKind;
    use crate::job_images::LoraRef;

    fn kinds(list: &[AssetKind]) -> AssetSpec {
        let mut s = spec();
        s.entries = list
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let mut e = entry(&format!("e{i}"));
                e.kind = *k;
                e
            })
            .collect();
        s
    }

    fn outcome(id: &str, status: EntryStatus) -> EntryOutcome {
        EntryOutcome::new(id, status)
    }

    #[test]
    fn the_report_and_contact_sheet_sit_beside_the_spec() {
        assert_eq!(report_path_for("art/spec.json"), "art/REPORT-assets.md");
        assert_eq!(report_path_for("spec.json"), "REPORT-assets.md");
        assert_eq!(
            contact_sheet_path_for("a/b/spec.json"),
            "a/b/contact-sheet.png"
        );
        assert_eq!(contact_sheet_path_for("spec.json"), "contact-sheet.png");
    }

    #[test]
    fn breakdown_counts_kinds_in_the_order_they_appear() {
        let s = kinds(&[AssetKind::Texture, AssetKind::Sprite, AssetKind::Texture]);
        assert_eq!(breakdown(&s), "2 texture, 1 sprite");
        assert_eq!(breakdown(&spec()), "nothing");
    }

    #[test]
    fn an_existing_spec_is_refused_when_it_cannot_be_read_or_has_problems() {
        let err = read_existing_spec("{ not json", "a/spec.json").unwrap_err();
        assert!(
            err.starts_with("The spec at a/spec.json could not be read:\n"),
            "{err}"
        );
        let mut s = kinds(&[AssetKind::Sprite]);
        s.entries[0].id = "evil".into();
        s.entries[0].out = "../evil.png".into();
        let err = read_existing_spec(&render_asset_spec(&s), "a/spec.json").unwrap_err();
        assert!(
            err.starts_with("The spec at a/spec.json has problems:\n"),
            "{err}"
        );
        assert!(err.contains("evil"));
        let good = kinds(&[AssetKind::Sprite]);
        assert_eq!(
            read_existing_spec(&render_asset_spec(&good), "x")
                .unwrap()
                .entries,
            good.entries
        );
    }

    #[test]
    fn the_spec_stage_says_what_it_found_and_whether_it_resized() {
        let s = kinds(&[AssetKind::Sprite, AssetKind::Sprite]);
        assert_eq!(
            existing_spec_line("a/s.json", &s, ""),
            "a/s.json — 2 asset(s): 2 sprite"
        );
        assert!(resized_note(Some(32), 64)
            .contains("Asset size changed from 32 to 64 px to match the job."));
        assert_eq!(resized_note(None, 64), "");
        let mut s = s;
        s.style.prompt = "chunky pixel art".into();
        let line = derived_spec_line("a/s.json", &s);
        assert!(line.contains("Wrote a/s.json — 2 asset(s): 2 sprite"));
        assert!(line.ends_with("\n\nStyle: chunky pixel art"));
    }

    #[test]
    fn a_derived_profile_follows_the_model_when_it_is_known() {
        let base = NormalizeProfile::default();
        let p = derive_profile(base.clone(), 64, Some(1024));
        assert_eq!((p.target_size, p.upscale), (64, 16));
        let p = derive_profile(base.clone(), 32, None);
        assert_eq!((p.target_size, p.upscale), (32, base.upscale));
    }

    #[test]
    fn a_derivation_asks_then_quotes_the_problems_and_gives_up_after_two() {
        assert_eq!(
            derive_user_message(0, &[]),
            "List the images this project needs, then call submit_asset_spec."
        );
        let profile = NormalizeProfile::default();
        let none = derive_attempt(None, &profile).unwrap_err();
        assert_eq!(none, [NO_SPEC_SUBMITTED]);
        assert!(derive_user_message(1, &none).contains("No spec was submitted — call the tool."));
        let empty = derive_attempt(Some(&json!({ "entries": [] })), &profile).unwrap_err();
        assert_eq!(empty, ["The spec lists no assets to generate."]);
        let spec = derive_attempt(
            Some(&json!({
                "style": { "prompt": "chunky pixel art" },
                "entries": [{ "title": "Iron sword", "kind": "sprite", "prompt": "an iron sword" }]
            })),
            &profile,
        )
        .unwrap();
        assert_eq!(spec.entries[0].id, "iron_sword");
        assert!(
            derive_failed(&empty).starts_with("Could not write a usable spec after 2 attempts:\n")
        );
        assert!(nothing_to_derive_from("a/s.json")
            .starts_with("No spec at a/s.json and nothing to write one from"));
    }

    fn catalogue() -> Vec<LicenceEntry> {
        vec![LicenceEntry {
            id: "ming".into(),
            filename: "ming.gguf".into(),
            license: "MIT".into(),
            description: "Ming-Image".into(),
        }]
    }

    fn drawing(model: &str) -> DrawingModel {
        DrawingModel {
            name: "x".into(),
            backend: "comfyui".into(),
            model: model.into(),
        }
    }

    #[test]
    fn licensing_names_the_catalogues_licence_for_a_model_it_knows() {
        let mut s = spec();
        s.style.model = Some("ming.gguf".into());
        let l = resolve_licensing(&s, None, &catalogue());
        assert_eq!(l.model_name, "Ming-Image");
        assert_eq!(l.model_license.as_deref(), Some("MIT"));
        let l = resolve_licensing(&spec(), Some(&drawing("models/ming.gguf")), &catalogue());
        assert_eq!(l.model_name, "Ming-Image");
    }

    #[test]
    fn licensing_is_unknown_for_a_model_it_cannot_place_and_for_every_lora() {
        let l = resolve_licensing(&spec(), None, &catalogue());
        assert_eq!(l.model_name, "the backend's configured default");
        assert_eq!(l.model_license, None);
        let mut s = spec();
        s.style.loras = Some(vec![
            LoraRef {
                name: "px".into(),
                strength: 1.0,
            },
            LoraRef {
                name: " ".into(),
                strength: 1.0,
            },
        ]);
        let l = resolve_licensing(&s, Some(&drawing("mystery.safetensors")), &[]);
        assert_eq!(l.model_name, "mystery.safetensors");
        assert_eq!(l.loras, ["px"]);
        // A catalogue model with no file name is matched by id alone.
        let mut nameless = catalogue();
        nameless[0].filename.clear();
        let l = resolve_licensing(&spec(), Some(&drawing("mystery.gguf")), &nameless);
        assert_eq!(l.model_license, None);
    }

    #[test]
    fn the_anchor_stage_says_where_the_anchor_came_from_and_who_saw_it() {
        let mut a = AnchorOutcome {
            source: AnchorSource::Generated,
            approval: AnchorApproval::Auto,
            attempts: 2,
            rejected: 0,
            palette_size: 24,
            image_path: "a/anchor.png".into(),
            recipe_path: "a/anchor.json".into(),
        };
        assert_eq!(
            anchor_stage_line(&a),
            "Generated a style anchor in 2 attempt(s) → a/anchor.png\nPalette: 24 colour(s).\n\
             Accepted automatically — nobody saw it."
        );
        a.source = AnchorSource::Reused;
        a.approval = AnchorApproval::Approved;
        assert_eq!(
            anchor_stage_line(&a),
            "Reused the committed anchor at a/anchor.png\nPalette: 24 colour(s).\nApproved."
        );
    }

    fn sheet(exact: bool, keyed: bool) -> SheetOutcome {
        SheetOutcome {
            id: "items".into(),
            round: 1,
            subjects: Vec::new(),
            exact,
            keyed,
            missing: 0,
            merged: 0,
            rejected: 0,
            seed: None,
        }
    }

    #[test]
    fn the_generate_stage_counts_and_summarises_what_it_did_without() {
        let mut s = kinds(&[AssetKind::Sprite, AssetKind::Texture, AssetKind::Sprite]);
        s.transitions = Some(vec![]);
        let mut drawn = outcome("e1", EntryStatus::Done);
        drawn.code_drawn = Some(true);
        let mut a = outcome("e0", EntryStatus::Done);
        a.degraded = vec!["no reference".into(), "not seamless".into()];
        let mut b = outcome("e2", EntryStatus::Failed);
        b.degraded = vec!["no reference".into()];
        let entries = [a, drawn, b];
        let sheets = [sheet(true, false), sheet(false, true)];
        let line = generate_stage_line(&GenerateSummary {
            spec: &s,
            entries: &entries,
            entry_count: 3,
            code_textures: true,
            variants: 4,
            transitions: &[],
            sheets: &sheets,
        });
        assert_eq!(
            line,
            "2 generated, 0 already present, 1 failed of 3.\n\
             1 texture(s) drawn in code, 4 tile(s) each.\n\
             Sheets: 1 of 2 cut exactly, 1 keyed from an opaque backdrop.\n\
             Degraded: no reference (2); not seamless (1)."
        );
    }

    #[test]
    fn transition_sets_are_counted_or_said_to_need_code_textures() {
        let mut s = spec();
        assert!(transition_summary(&s, &[], true).is_empty());
        s.transitions = Some(vec![super::super::spec::TransitionEntry {
            id: "shore".into(),
            view: crate::image_ops::texture::transition::TransitionView::Top,
            a: "a".into(),
            b: Some("b".into()),
            cap: None,
            out: "o.png".into(),
            edge: None,
            rejected: None,
            notes: None,
        }]);
        assert!(transition_summary(&s, &[], false)[0].starts_with("Transition sets were skipped"));
        let o = |status| TransitionOutcome {
            id: "shore".into(),
            status,
            attempts: 1,
            duration_ms: 0,
            reason: None,
            edge: None,
            files: None,
        };
        let outcomes = [
            o(EntryStatus::Done),
            o(EntryStatus::Unresolved),
            o(EntryStatus::Failed),
        ];
        assert_eq!(
            transition_summary(&s, &outcomes, true),
            ["2 transition set(s) drawn of 3."]
        );
    }

    #[test]
    fn the_report_stage_leads_with_what_is_missing() {
        let mut kept = outcome("b", EntryStatus::Unresolved);
        kept.kept = Some(true);
        let entries = [
            outcome("a", EntryStatus::Done),
            kept.clone(),
            outcome("c", EntryStatus::Failed),
        ];
        assert_eq!(
            report_stage_line(&entries, "a/R.md", Some("a/c.png")),
            "1 asset(s) could not be produced — see a/R.md.\n\
             1 kept despite failing their checks — marked for Review assets.\n\
             Report: a/R.md, contact sheet: a/c.png"
        );
        assert_eq!(
            report_stage_line(&[outcome("a", EntryStatus::Done), kept], "R.md", None),
            "Every asset is on disk.\n1 kept despite failing their checks — marked for Review \
             assets.\nReport: R.md"
        );
        assert_eq!(
            report_stage_line(&[outcome("a", EntryStatus::Skipped)], "R.md", None),
            "Every asset passed.\nReport: R.md"
        );
    }

    #[test]
    fn the_contact_sheet_tiles_what_is_on_disk_at_four_times_the_size() {
        let s = kinds(&[AssetKind::Sprite, AssetKind::Sprite, AssetKind::Sprite]);
        let entries = [
            outcome("e2", EntryStatus::Skipped),
            outcome("e0", EntryStatus::Done),
            outcome("e1", EntryStatus::Failed),
            outcome("gone", EntryStatus::Done),
        ];
        assert_eq!(
            contact_sheet_inputs(&s, &entries),
            ["out/e2.png", "out/e0.png"]
        );
        assert_eq!(contact_sheet_cell(&s), s.normalize.target_size * 4);
        let sizing = report_sizing(&s, Some(1024));
        assert_eq!(
            sizing.edge,
            (s.normalize.target_size * s.normalize.upscale).min(MAX_GENERATION_EDGE)
        );
    }

    #[test]
    fn the_handoff_names_what_is_not_on_disk() {
        let mut kept = outcome("k", EntryStatus::Unresolved);
        kept.kept = Some(true);
        let entries = [
            outcome("a", EntryStatus::Done),
            outcome("b", EntryStatus::Failed),
            kept,
            outcome("c", EntryStatus::Unresolved),
        ];
        let missing = missing_for_handoff(&entries);
        assert_eq!(missing, ["b", "c"]);
        assert_eq!(
            handoff_missing_note(&missing),
            " 2 asset(s) could not be produced and are NOT on disk: b, c."
        );
        assert_eq!(handoff_missing_note(&[]), "");
        assert_eq!(
            handoff_description(7, "a/s.json"),
            "Started automatically by asset-generation run 7. The asset spec is at a/s.json."
        );
    }
}
