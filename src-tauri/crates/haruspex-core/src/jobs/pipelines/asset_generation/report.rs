//! The run's report: what was made, what was degraded, what could not be
//! made. Ports `src/lib/agent/jobs/types/asset-generation/report.ts`.
//!
//! Rendered from the outcomes the stages recorded, never scraped back out of
//! their human-readable output. A report assembled from prose can say
//! something the run did not do, which is the failure the quality gate exists
//! to prevent. The markdown is the TypeScript's, byte for byte.

use std::collections::HashMap;

use serde_json::Value;

use crate::image_ops::checks::CheckReport;
use crate::image_ops::texture::transition::TransitionView;
use crate::jobs::specs::assets::{js_number_string, js_trim};

use super::gate::describe_failures;
use super::spec::{kind_name, AssetSpec};
use super::transitions::TransitionOutcome;
use super::types::{
    AnchorApproval, AnchorOutcome, AnchorSource, EntryOutcome, EntryStatus, SheetOutcome,
};

/// What Haruspex knows about the licence of everything that shaped the
/// output (`stages::resolve_licensing`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Licensing {
    pub model_name: String,
    /// `None` when the run used a checkpoint Haruspex did not provide: a
    /// hand-placed file, or ComfyUI's own configured default.
    pub model_license: Option<String>,
    /// Any LoRA the spec named.
    pub loras: Vec<String>,
}

/// The edge assets were generated at, and the one the model was trained at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sizing {
    pub edge: u32,
    /// `None` when the checkpoint is not one we know.
    pub native_edge: Option<u32>,
}

/// Everything the report is rendered from.
pub struct ReportInput<'a> {
    pub spec: &'a AssetSpec,
    pub spec_path: &'a str,
    pub anchor: Option<&'a AnchorOutcome>,
    pub entries: &'a [EntryOutcome],
    /// Each entry's best check report, by id. An entry with none is absent.
    pub reports: &'a HashMap<String, CheckReport>,
    /// Every generation of every sheet, in order. Empty when nothing used one.
    pub sheets: &'a [SheetOutcome],
    /// What each transition set came to. Empty when the spec lists none.
    pub transitions: &'a [TransitionOutcome],
    /// The contact sheet's relative path, or `None` when none was made.
    pub contact_sheet: Option<&'a str>,
    /// Set when the judge was wanted but the model could not see.
    pub judge_skipped: bool,
    pub licensing: &'a Licensing,
    /// Set when `style.prompt` did not fit the text encoder's window.
    pub style_truncated: bool,
    pub sizing: Sizing,
    /// Wall-clock milliseconds.
    pub started_at: i64,
    pub finished_at: i64,
}

/// Counts by status, so the stage line and the report cannot disagree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusCounts {
    pub done: usize,
    pub skipped: usize,
    pub unresolved: usize,
    pub failed: usize,
}

/// How many entries came to each status (`countByStatus`).
pub fn count_by_status(entries: &[EntryOutcome]) -> StatusCounts {
    let n = |s: EntryStatus| entries.iter().filter(|e| e.status == s).count();
    StatusCounts {
        done: n(EntryStatus::Done),
        skipped: n(EntryStatus::Skipped),
        unresolved: n(EntryStatus::Unresolved),
        failed: n(EntryStatus::Failed),
    }
}

/// The licensing section.
///
/// Present in every report, because its job is to say what is NOT known, and
/// an absent section reads as "nothing to worry about". A LoRA carries its
/// own terms and many were trained on art their author did not own, so a
/// clean base-model licence must not stand for the whole result.
fn licensing_section(l: &Licensing) -> Vec<String> {
    let mut lines = vec!["## Licensing".to_string(), String::new()];
    lines.push(match &l.model_license {
        Some(licence) if !licence.is_empty() => {
            format!("Model: **{}** — {licence}", l.model_name)
        }
        _ => format!(
            "Model: **{}** — licence unknown. Haruspex did not provide this \
             checkpoint and cannot state what may be done with what it produces.",
            l.model_name
        ),
    });
    lines.push(String::new());
    if !l.loras.is_empty() {
        let names: Vec<String> = l.loras.iter().map(|n| format!("`{n}`")).collect();
        lines.push(format!(
            "LoRAs: {} — **licence unknown**.",
            names.join(", ")
        ));
        lines.extend(
            [
                "",
                "A LoRA carries its own terms, separate from the base model, and many published",
                "ones were trained on art their author did not own. The licence above covers the",
                "checkpoint only; it says nothing about these.",
                "",
            ]
            .map(String::from),
        );
    }
    lines.extend(
        [
            "Generated images are generally not copyrightable in their own right. Some storefronts",
            "require AI-generated content to be disclosed.",
            "",
        ]
        .map(String::from),
    );
    lines
}

/// `(ms / 1000).toFixed(1)` and an `s`.
///
/// `toFixed` rounds an exact tie up, where Rust's formatting rounds it to
/// even. A tie happens only when `ms / 1000` is exact in binary, a multiple
/// of 0.25 ending in 5 (250, 750, 1250 ms…); everything else formats the same.
pub(crate) fn seconds(ms: i64) -> String {
    let sign = if ms < 0 { "-" } else { "" };
    let abs = ms.unsigned_abs();
    if abs % 100 == 50 && abs.is_multiple_of(250) {
        let tenths = (abs + 50) / 100;
        return format!("{sign}{}.{}s", tenths / 10, tenths % 10);
    }
    format!("{sign}{:.1}s", abs as f64 / 1000.0)
}

/// The anchor line, from the structure: reused or generated, approved or not.
fn anchor_line(anchor: Option<&AnchorOutcome>) -> String {
    let Some(anchor) = anchor else {
        return "No style anchor was established.".to_string();
    };
    let how = match anchor.source {
        AnchorSource::Reused => {
            format!("Reused the committed anchor at `{}`", anchor.image_path)
        }
        AnchorSource::Generated => format!(
            "Generated in {} attempt(s) → `{}`",
            anchor.attempts, anchor.image_path
        ),
    };
    let who = match anchor.approval {
        AnchorApproval::Approved => "approved by a human",
        AnchorApproval::Auto => "accepted automatically — nobody saw it",
    };
    let discarded = if anchor.rejected > 0 {
        format!(
            " {} earlier attempt(s) were discarded for a palette that had \
             collapsed onto one colour — usually a sign the style prompt describes a scene \
             rather than a subject.",
            anchor.rejected
        )
    } else {
        String::new()
    };
    format!(
        "{how}, {who}. Palette: {} colour(s). Recipe: `{}`.{discarded}",
        anchor.palette_size, anchor.recipe_path
    )
}

fn status_word(s: EntryStatus) -> &'static str {
    match s {
        EntryStatus::Done => "done",
        EntryStatus::Skipped => "skipped",
        EntryStatus::Unresolved => "unresolved",
        EntryStatus::Failed => "failed",
    }
}

fn view_name(v: TransitionView) -> &'static str {
    match v {
        TransitionView::Top => "top",
        TransitionView::Side => "side",
    }
}

/// The per-entry table. The seed is what makes one asset reproducible, and
/// the time answers "which of these forty cost the twelve minutes".
fn entry_table(input: &ReportInput<'_>) -> Vec<String> {
    let mut lines = vec![
        "| Asset | Kind | Outcome | Attempts | Seed | Time | Degraded |".to_string(),
        "| --- | --- | --- | --- | --- | --- | --- |".to_string(),
    ];
    for e in input.entries {
        let kind = input
            .spec
            .entries
            .iter()
            .find(|x| x.id == e.id)
            .map_or("?", |x| kind_name(x.kind));
        let degraded = if e.degraded.is_empty() {
            "—".to_string()
        } else {
            e.degraded.join("; ")
        };
        let seed = e.seed.map_or("—".to_string(), |s| s.to_string());
        lines.push(format!(
            "| `{}` | {kind} | {} | {} | {seed} | {} | {degraded} |",
            e.id,
            status_word(e.status),
            e.attempts,
            seconds(e.duration_ms as i64)
        ));
    }
    lines
}

/// A reason as a sentence: ends in exactly one stop, whatever it ended in.
fn sentence(text: &str) -> String {
    let t = js_trim(text);
    if t.ends_with(['.', '?', '!']) {
        t.to_string()
    } else {
        format!("{t}.")
    }
}

/// One line for a cause shared by many: a backend that went away fails every
/// asset after it the same way, and thirty identical reasons bury the fix.
fn common_cause(bad: &[&EntryOutcome]) -> Vec<String> {
    // In first-seen order, so a tie goes to the reason seen first, as a
    // stable sort of the TypeScript's `Map` does.
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for e in bad {
        let Some(reason) = e.reason.as_deref().filter(|r| !r.is_empty()) else {
            continue;
        };
        match counts.iter_mut().find(|(r, _)| *r == reason) {
            Some((_, n)) => *n += 1,
            None => counts.push((reason, 1)),
        }
    }
    let Some(&(reason, n)) = counts
        .iter()
        .reduce(|best, c| if c.1 > best.1 { c } else { best })
    else {
        return Vec::new();
    };
    if n < 3 {
        return Vec::new();
    }
    vec![
        format!(
            "**{n} of {} failed for the same reason:** {} Fix that and run \
             the job again; only the assets not on disk are generated.",
            bad.len(),
            sentence(reason)
        ),
        String::new(),
    ]
}

fn unresolved_section(input: &ReportInput<'_>) -> Vec<String> {
    let bad: Vec<&EntryOutcome> = input
        .entries
        .iter()
        .filter(|e| {
            matches!(e.status, EntryStatus::Unresolved | EntryStatus::Failed)
                && e.kept != Some(true)
        })
        .collect();
    if bad.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["## Not produced".to_string(), String::new()];
    lines.extend(common_cause(&bad));
    for e in &bad {
        let closest = match input.reports.get(&e.id) {
            Some(r) if !r.failed.is_empty() => format!(
                " Closest attempt still failed: {}.",
                describe_failures(&r.failed)
            ),
            _ => String::new(),
        };
        let nothing = input
            .spec
            .entries
            .iter()
            .find(|x| x.id == e.id)
            .map_or(String::new(), |x| {
                format!("\n  Nothing was written to `{}`.", x.out)
            });
        lines.push(format!(
            "- **`{}`** ({}, {} attempt(s)) — {}{closest}{nothing}",
            e.id,
            status_word(e.status),
            e.attempts,
            sentence(e.reason.as_deref().unwrap_or("no reason recorded"))
        ));
    }
    lines.push(String::new());
    lines
}

/// A value as JavaScript's `Array.prototype.join` writes it.
fn js_join_part(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.as_f64().map(js_number_string).unwrap_or_default(),
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(js_join_part).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

/// Textures drawn by code: which layers, how many tiles, and the judge's word.
fn code_texture_section(input: &ReportInput<'_>) -> Vec<String> {
    let drawn: Vec<&EntryOutcome> = input
        .entries
        .iter()
        .filter(|e| e.code_drawn == Some(true))
        .collect();
    if drawn.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![
        "## Textures drawn in code".to_string(),
        String::new(),
        "Drawn from a recipe rather than by the image model, so each tiles and is seen from \
         above. The tiles of one texture are interchangeable."
            .to_string(),
        String::new(),
        "| Texture | Layers | Tiles | Verdict |".to_string(),
        "| --- | --- | --- | --- |".to_string(),
    ];
    for e in drawn {
        let recipe = input
            .spec
            .entries
            .iter()
            .find(|x| x.id == e.id)
            .and_then(|x| x.recipe.as_ref());
        let layers = recipe
            .and_then(|r| r.get("layers"))
            .and_then(Value::as_array)
            .map(|ls| {
                ls.iter()
                    .map(|l| l.get("type").map(js_join_part).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "base only".to_string());
        let verdict = match (e.status, &e.recipe) {
            (EntryStatus::Done, Some(_)) => {
                format!("passed after {} revision(s)", i64::from(e.attempts) - 1)
            }
            (EntryStatus::Done, None) => "passed".to_string(),
            _ => format!("kept, rejected: {}", e.reason.as_deref().unwrap_or("")),
        };
        let tiles = e.variants.as_ref().map_or(1, Vec::len);
        lines.push(format!("| `{}` | {layers} | {tiles} | {verdict} |", e.id));
    }
    lines.push(String::new());
    lines
}

fn transition_section(input: &ReportInput<'_>) -> Vec<String> {
    if input.transitions.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![
        "## Transition sets".to_string(),
        String::new(),
        "The 16 edge tiles where two textures meet, or platform ground against air, drawn from \
         the textures' recipes: a 4×4 sheet, with a JSON file beside it naming each tile's \
         corners."
            .to_string(),
        String::new(),
        "| Set | View | Materials | Sheet | Verdict |".to_string(),
        "| --- | --- | --- | --- | --- |".to_string(),
    ];
    for o in input.transitions {
        let t = input
            .spec
            .transitions
            .iter()
            .flatten()
            .find(|x| x.id == o.id);
        // `undefined` is what the TypeScript writes for a top set with no
        // `b`, which validation would have refused.
        let what = match t {
            Some(t) if t.view == TransitionView::Top => format!(
                "`{}` meets `{}`",
                t.a,
                t.b.as_deref().unwrap_or("undefined")
            ),
            Some(t) => format!(
                "`{}`{}",
                t.a,
                t.cap
                    .as_deref()
                    .filter(|c| !c.is_empty())
                    .map_or(String::new(), |c| format!(" with `{c}` on top"))
            ),
            None => String::new(),
        };
        let reason = o.reason.as_deref().unwrap_or("");
        let verdict = match o.status {
            EntryStatus::Done if o.edge.is_some() => "passed after a new edge".to_string(),
            EntryStatus::Done => "passed".to_string(),
            EntryStatus::Skipped => "already present".to_string(),
            EntryStatus::Failed => format!("failed: {reason}"),
            EntryStatus::Unresolved => format!("kept, rejected: {reason}"),
        };
        lines.push(format!(
            "| `{}` | {} | {what} | {} | {verdict} |",
            o.id,
            t.map_or("", |t| view_name(t.view)),
            t.map_or(String::new(), |t| format!("`{}`", t.out)),
        ));
    }
    lines.push(String::new());
    lines
}

/// Assets on disk that never passed: the best attempt, kept for the code to
/// load.
fn kept_section(input: &ReportInput<'_>) -> Vec<String> {
    let kept: Vec<&EntryOutcome> = input
        .entries
        .iter()
        .filter(|e| e.kept == Some(true))
        .collect();
    if kept.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![
        "## Kept, but rejected".to_string(),
        String::new(),
        "Every attempt at these failed its checks. The best one was kept so the code has a file \
         to load, and the spec marks it `rejected`. Review assets offers them to be made again."
            .to_string(),
        String::new(),
    ];
    for e in kept {
        let best = input
            .spec
            .entries
            .iter()
            .find(|x| x.id == e.id)
            .map_or(String::new(), |x| {
                format!("\n  The best attempt is at `{}`.", x.out)
            });
        lines.push(format!(
            "- **`{}`** ({} attempt(s)) — {}{best}",
            e.id,
            e.attempts,
            sentence(e.reason.as_deref().unwrap_or("no reason recorded"))
        ));
    }
    lines.push(String::new());
    lines
}

/// Degradation, aggregated by layer: each missing layer is named once, with
/// the entries it cost.
fn degraded_section(input: &ReportInput<'_>) -> Vec<String> {
    let mut by_layer: Vec<(&str, Vec<&str>)> = Vec::new();
    for e in input.entries {
        for d in &e.degraded {
            match by_layer.iter_mut().find(|(l, _)| *l == d.as_str()) {
                Some((_, ids)) => ids.push(&e.id),
                None => by_layer.push((d, vec![&e.id])),
            }
        }
    }
    if by_layer.is_empty() {
        return Vec::new();
    }
    let mut lines = [
        "## Degraded",
        "",
        "Coherence layers the backend could not provide. These assets were still",
        "made, and they may not match the rest of the set as closely.",
        "",
    ]
    .map(String::from)
    .to_vec();
    for (layer, ids) in by_layer {
        let ids: Vec<String> = ids.iter().map(|i| format!("`{i}`")).collect();
        lines.push(format!(
            "- **{layer}** — {} asset(s): {}",
            ids.len(),
            ids.join(", ")
        ));
    }
    lines.push(String::new());
    lines
}

/// The sheets, generation by generation. How many cut exactly leads: it says
/// whether the sheet size suits this model.
fn sheet_section(sheets: &[SheetOutcome]) -> Vec<String> {
    if sheets.is_empty() {
        return Vec::new();
    }
    let exact = sheets.iter().filter(|s| s.exact).count();
    let keyed = sheets.iter().filter(|s| s.keyed).count();
    let retries = sheets.iter().filter(|s| s.round > 1).count();
    let keyed_line = if keyed > 0 {
        format!(
            " {keyed} came back on an opaque backdrop, which was keyed rather than regenerated."
        )
    } else {
        String::new()
    };
    let mut lines = vec![
        "## Sheets".to_string(),
        String::new(),
        format!(
            "**{exact} of {} sheet generation(s) cut exactly.** {retries} were retries of \
             subjects an earlier sheet did not deliver.{keyed_line}",
            sheets.len()
        ),
        String::new(),
        "| Sheet | Round | Subjects | Exact | Missing | Touching | Rejected | Keyed | Seed |"
            .to_string(),
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- |".to_string(),
    ];
    for s in sheets {
        lines.push(format!(
            "| `{}` | {} | {} | {} | {} | {} | {} | {} | {} |",
            s.id,
            s.round,
            s.subjects.len(),
            if s.exact { "yes" } else { "no" },
            s.missing,
            s.merged,
            s.rejected,
            if s.keyed { "yes" } else { "—" },
            s.seed.map_or("—".to_string(), |n| n.to_string()),
        ));
    }
    lines.push(String::new());
    lines
}

/// The report, as markdown (`renderAssetReport`).
pub fn render_asset_report(input: &ReportInput<'_>) -> String {
    let t = count_by_status(input.entries);
    let mut lines = vec![
        "# Asset report".to_string(),
        String::new(),
        format!(
            "Spec: `{}` — {} asset(s), {} total.",
            input.spec_path,
            input.entries.len(),
            seconds(input.finished_at - input.started_at)
        ),
        String::new(),
        format!(
            "**{} generated**, {} already present, {} unresolved, {} failed.",
            t.done, t.skipped, t.unresolved, t.failed
        ),
        String::new(),
    ];

    if let Some(sheet) = input.contact_sheet.filter(|s| !s.is_empty()) {
        lines.extend(
            [
                "## Contact sheet",
                "",
                "The set, side by side. Incoherence is only visible this way — one asset",
                "at a time always looks fine.",
                "",
            ]
            .map(String::from),
        );
        lines.push(format!("![Contact sheet]({sheet})"));
        lines.push(String::new());
    }

    lines.push("## Style anchor".to_string());
    lines.push(String::new());
    lines.push(anchor_line(input.anchor));
    lines.push(String::new());

    if input.judge_skipped {
        // Once, not once per entry.
        lines.extend(
            [
                "The vision judge was enabled but this run’s model does not accept",
                "images, so every asset was accepted on the mechanical checks alone.",
                "",
            ]
            .map(String::from),
        );
    }

    let Sizing { edge, native_edge } = input.sizing;
    if let Some(native) = native_edge.filter(|n| *n != edge) {
        // Not corrected automatically: the spec is the user's file. But a
        // mismatch is not a matter of taste, so it is said plainly.
        let why = if edge < native {
            "Generating below native resolution produces mush at these sizes."
        } else {
            "Generating above native resolution produces artefacts and duplicated subjects."
        };
        let target = match input.spec.normalize.target_size {
            0 => 32,
            n => n,
        };
        let upscale = (((native as f64) / (target as f64)) + 0.5).floor().max(1.0);
        lines.push(format!(
            "Assets were generated at {edge}px, but this model was trained at {native}px. {why}"
        ));
        lines.push(format!(
            "Set `normalize.upscale` to {} in the spec to match.",
            js_number_string(upscale)
        ));
        lines.push(String::new());
    }

    if input.style_truncated {
        lines.extend(
            [
                "Your style prompt was longer than the text encoder accepts, so only its",
                "opening clauses were used. CLIP reads 77 tokens; past that the subject of",
                "the picture falls out of the window and the model renders the style alone.",
                "Shorten `style.prompt` to keep control of what is dropped — it should",
                "describe the medium and palette, not the subject or the camera.",
                "",
            ]
            .map(String::from),
        );
    }

    lines.extend(sheet_section(input.sheets));
    lines.push("## Assets".to_string());
    lines.push(String::new());
    lines.extend(entry_table(input));
    lines.push(String::new());
    lines.extend(unresolved_section(input));
    lines.extend(kept_section(input));
    lines.extend(code_texture_section(input));
    lines.extend(transition_section(input));
    lines.extend(degraded_section(input));
    lines.extend(licensing_section(input.licensing));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::spec::fixtures::{entry, spec};
    use super::super::spec::TransitionEntry;
    use super::*;
    use crate::image_ops::checks::CheckName;
    use crate::image_ops::profile::AssetKind;
    use crate::image_ops::stats::ImageStats;

    fn the_spec() -> AssetSpec {
        let mut s = spec();
        s.normalize.target_size = 32;
        s.normalize.upscale = 16;
        let e = |id: &str, kind: AssetKind, prompt: &str| {
            let mut x = entry(id);
            x.kind = kind;
            x.prompt = prompt.into();
            x.out = format!("a/{id}.png");
            x
        };
        s.entries = vec![
            e("sword", AssetKind::Sprite, "a sword"),
            e("stone", AssetKind::Texture, "cobblestone"),
            e("coin", AssetKind::Icon, "a coin"),
        ];
        s
    }

    fn outcome(id: &str) -> EntryOutcome {
        let mut o = EntryOutcome::new(id, EntryStatus::Done);
        o.attempts = 1;
        o.seed = Some(42);
        o.duration_ms = 1500;
        o
    }

    fn with(id: &str, f: impl FnOnce(&mut EntryOutcome)) -> EntryOutcome {
        let mut o = outcome(id);
        f(&mut o);
        o
    }

    fn anchor() -> AnchorOutcome {
        AnchorOutcome {
            source: AnchorSource::Generated,
            approval: AnchorApproval::Approved,
            attempts: 1,
            rejected: 0,
            palette_size: 16,
            image_path: "a/anchor.png".into(),
            recipe_path: "a/anchor.json".into(),
        }
    }

    /// The fields a test changes; the rest are `input()`'s in `report.test.ts`.
    struct Over {
        spec: AssetSpec,
        anchor: Option<AnchorOutcome>,
        entries: Vec<EntryOutcome>,
        reports: HashMap<String, CheckReport>,
        sheets: Vec<SheetOutcome>,
        transitions: Vec<TransitionOutcome>,
        contact_sheet: Option<&'static str>,
        judge_skipped: bool,
        licensing: Licensing,
        style_truncated: bool,
        sizing: Sizing,
    }

    impl Default for Over {
        fn default() -> Self {
            Over {
                spec: the_spec(),
                anchor: Some(anchor()),
                entries: vec![outcome("sword")],
                reports: HashMap::new(),
                sheets: Vec::new(),
                transitions: Vec::new(),
                contact_sheet: Some("a/contact-sheet.png"),
                judge_skipped: false,
                licensing: Licensing {
                    model_name: "SD 1.5".into(),
                    model_license: Some("OpenRAIL-M.".into()),
                    loras: Vec::new(),
                },
                style_truncated: false,
                sizing: Sizing {
                    edge: 512,
                    native_edge: Some(512),
                },
            }
        }
    }

    fn render(o: Over) -> String {
        render_asset_report(&ReportInput {
            spec: &o.spec,
            spec_path: "a/spec.json",
            anchor: o.anchor.as_ref(),
            entries: &o.entries,
            reports: &o.reports,
            sheets: &o.sheets,
            transitions: &o.transitions,
            contact_sheet: o.contact_sheet,
            judge_skipped: o.judge_skipped,
            licensing: &o.licensing,
            style_truncated: o.style_truncated,
            sizing: o.sizing,
            started_at: 0,
            finished_at: 60_000,
        })
    }

    fn report() -> String {
        render(Over::default())
    }

    fn row<'a>(md: &'a str, prefix: &str) -> &'a str {
        md.lines().find(|l| l.starts_with(prefix)).unwrap()
    }

    #[test]
    fn the_totals_line_counts_every_status_and_the_wall_clock() {
        let md = render(Over {
            entries: vec![
                outcome("sword"),
                with("stone", |o| o.status = EntryStatus::Skipped),
                with("coin", |o| {
                    o.status = EntryStatus::Unresolved;
                    o.reason = Some("came back blank".into());
                }),
            ],
            ..Over::default()
        });
        assert!(md.contains("**1 generated**"));
        assert!(md.contains("1 already present"));
        assert!(md.contains("1 unresolved"));
        assert!(report().contains("60.0s total"));
    }

    #[test]
    fn seconds_round_a_tie_up_as_to_fixed_does() {
        assert_eq!(seconds(250), "0.3s");
        assert_eq!(seconds(750), "0.8s");
        assert_eq!(seconds(1250), "1.3s");
        assert_eq!(seconds(150), "0.1s");
        assert_eq!(seconds(1500), "1.5s");
        assert_eq!(seconds(1449), "1.4s");
        assert_eq!(seconds(0), "0.0s");
    }

    #[test]
    fn the_contact_sheet_is_embedded_only_when_one_was_made() {
        assert!(report().contains("![Contact sheet](a/contact-sheet.png)"));
        let md = render(Over {
            contact_sheet: None,
            ..Over::default()
        });
        assert!(!md.contains("Contact sheet"));
    }

    #[test]
    fn the_anchor_line_is_rendered_from_the_structure() {
        let mut reused = anchor();
        reused.source = AnchorSource::Reused;
        reused.attempts = 0;
        let md = render(Over {
            anchor: Some(reused),
            ..Over::default()
        });
        assert!(md.contains("Reused the committed anchor"));
        assert!(md.contains("approved by a human"));
        let mut auto = anchor();
        auto.approval = AnchorApproval::Auto;
        let md = render(Over {
            anchor: Some(auto),
            ..Over::default()
        });
        assert!(md.contains("Generated in 1 attempt"));
        assert!(md.contains("nobody saw it"));
        let md = render(Over {
            anchor: None,
            ..Over::default()
        });
        assert!(md.contains("No style anchor"));
    }

    #[test]
    fn the_table_gives_each_entry_its_seed_attempts_and_time_or_a_dash() {
        let md = render(Over {
            entries: vec![with("sword", |o| {
                o.attempts = 3;
                o.seed = Some(77);
            })],
            ..Over::default()
        });
        let r = row(&md, "| `sword`");
        assert!(r.contains("sprite") && r.contains("| 3 |") && r.contains("| 77 |"));
        assert!(r.contains("1.5s"));
        let md = render(Over {
            entries: vec![with("sword", |o| {
                o.status = EntryStatus::Skipped;
                o.seed = None;
            })],
            ..Over::default()
        });
        assert!(row(&md, "| `sword`").contains("| — |"));
    }

    #[test]
    fn the_unresolved_section_names_the_reason_and_the_file_not_written() {
        let md = render(Over {
            entries: vec![with("coin", |o| {
                o.status = EntryStatus::Unresolved;
                o.attempts = 3;
                o.reason = Some("flat mush".into());
            })],
            ..Over::default()
        });
        assert!(md.contains("## Not produced"));
        assert!(md.contains("flat mush"));
        assert!(md.contains("Nothing was written to `a/coin.png`"));
        assert!(!report().contains("## Not produced"));
    }

    #[test]
    fn the_unresolved_section_says_how_close_the_closest_attempt_got() {
        let r = CheckReport {
            passed: false,
            stats: ImageStats {
                alpha: 0.9,
                entropy: 0.4,
                palette_distance: 0.02,
                keyed: None,
                seam: None,
            },
            failed: vec![CheckName::Entropy],
        };
        let md = render(Over {
            entries: vec![with("coin", |o| {
                o.status = EntryStatus::Unresolved;
                o.reason = Some("r".into());
            })],
            reports: HashMap::from([("coin".to_string(), r)]),
            ..Over::default()
        });
        assert!(md.contains("Closest attempt still failed"));
        assert!(md.contains("flat mush"));
    }

    #[test]
    fn a_cause_many_assets_share_leads_and_two_that_agree_do_not() {
        let gone = "Could not reach the image backend at http://x — refused. Is ComfyUI running \
                    there?";
        let entries = ["a", "b", "c", "d"]
            .iter()
            .map(|id| {
                with(id, |o| {
                    o.status = EntryStatus::Failed;
                    o.reason = Some(if *id == "d" { "other" } else { gone }.into());
                })
            })
            .collect();
        let md = render(Over {
            entries,
            ..Over::default()
        });
        assert!(md.contains(&format!(
            "**3 of 4 failed for the same reason:** {gone} Fix that and run"
        )));
        assert!(!md.contains("there?."));
        let entries = ["a", "b"]
            .iter()
            .map(|id| {
                with(id, |o| {
                    o.status = EntryStatus::Failed;
                    o.reason = Some("same".into());
                })
            })
            .collect();
        let md = render(Over {
            entries,
            ..Over::default()
        });
        assert!(!md.contains("for the same reason"));
    }

    #[test]
    fn the_degraded_section_names_each_layer_once() {
        let md = render(Over {
            entries: vec![
                with("sword", |o| {
                    o.degraded = vec!["no reference conditioning".into()]
                }),
                with("stone", |o| {
                    o.degraded = vec!["no reference conditioning".into(), "not seamless".into()]
                }),
            ],
            ..Over::default()
        });
        let summary = &md[md.find("## Degraded").unwrap()..];
        assert_eq!(summary.matches("no reference conditioning").count(), 1);
        assert!(summary.contains("`sword`, `stone`"));
        assert!(summary.contains("not seamless"));
        assert!(!report().contains("## Degraded"));
    }

    #[test]
    fn a_skipped_judge_is_mentioned_once() {
        let md = render(Over {
            judge_skipped: true,
            entries: vec![outcome("sword"), outcome("stone"), outcome("coin")],
            ..Over::default()
        });
        assert_eq!(md.matches("does not accept").count(), 1);
        assert!(!report().contains("does not accept"));
    }

    #[test]
    fn the_licensing_section_is_always_there_and_names_what_is_unknown() {
        let md = report();
        assert!(md.contains("## Licensing") && md.contains("OpenRAIL-M."));
        assert!(md.contains("not copyrightable"));
        assert!(!md.contains("A LoRA carries its own terms"));
        let md = render(Over {
            licensing: Licensing {
                model_name: "mystery.safetensors".into(),
                model_license: None,
                loras: Vec::new(),
            },
            ..Over::default()
        });
        assert!(md.contains("licence unknown") && md.contains("mystery.safetensors"));
        let md = render(Over {
            licensing: Licensing {
                model_name: "SD 1.5".into(),
                model_license: Some("OpenRAIL-M — commercial use allowed.".into()),
                loras: vec!["pixel-art-xl".into(), "retro-rpg".into()],
            },
            ..Over::default()
        });
        for want in [
            "pixel-art-xl",
            "retro-rpg",
            "licence unknown",
            "says nothing about these",
            "OpenRAIL-M",
        ] {
            assert!(md.contains(want), "{want}");
        }
    }

    #[test]
    fn a_truncated_style_is_explained() {
        let md = render(Over {
            style_truncated: true,
            ..Over::default()
        });
        assert!(md.contains("77 tokens") && md.contains("style.prompt"));
        assert!(!report().contains("77 tokens"));
    }

    #[test]
    fn the_generation_size_note_says_which_way_it_is_off() {
        let sized = |edge, native_edge| {
            render(Over {
                sizing: Sizing { edge, native_edge },
                ..Over::default()
            })
        };
        let md = sized(512, Some(1024));
        for want in ["512px", "1024px", "mush", "normalize.upscale` to 32"] {
            assert!(md.contains(want), "{want}");
        }
        assert!(sized(1024, Some(512)).contains("artefacts"));
        assert!(!report().contains("was trained at"));
        assert!(!sized(512, None).contains("was trained at"));
    }

    fn sheet(f: impl FnOnce(&mut SheetOutcome)) -> SheetOutcome {
        let mut s = SheetOutcome {
            id: "items".into(),
            round: 1,
            subjects: vec!["a".into(), "b".into(), "c".into()],
            exact: true,
            keyed: false,
            missing: 0,
            merged: 0,
            rejected: 0,
            seed: Some(7),
        };
        f(&mut s);
        s
    }

    #[test]
    fn the_sheets_section_leads_with_how_many_cut_exactly() {
        assert!(!report().contains("## Sheets"));
        let md = render(Over {
            sheets: vec![
                sheet(|s| {
                    s.exact = false;
                    s.missing = 1;
                    s.keyed = true;
                }),
                sheet(|s| {
                    s.round = 2;
                    s.subjects = vec!["b".into()];
                }),
            ],
            ..Over::default()
        });
        assert!(md.contains("**1 of 2 sheet generation(s) cut exactly.** 1 were retries"));
        assert!(md.contains("1 came back on an opaque backdrop"));
        assert!(md.contains("| `items` | 1 | 3 | no | 1 | 0 | 0 | yes | 7 |"));
    }

    #[test]
    fn the_code_texture_section_counts_revisions() {
        let recipe = json!({ "base": { "ramp": ["#000000", "#ffffff"] }, "layers": [] });
        let drawn = |attempts: u32, recipe: Option<Value>| {
            render(Over {
                entries: vec![with("stone", |o| {
                    o.code_drawn = Some(true);
                    o.variants = Some(vec!["a/stone.png".into()]);
                    o.attempts = attempts;
                    o.recipe = recipe;
                })],
                ..Over::default()
            })
        };
        assert!(drawn(1, None).contains("| `stone` | base only | 1 | passed |"));
        assert!(drawn(2, Some(recipe.clone())).contains("passed after 1 revision(s)"));
        assert!(drawn(3, Some(recipe)).contains("passed after 2 revision(s)"));
    }

    fn set_outcome(
        id: &str,
        status: EntryStatus,
        f: impl FnOnce(&mut TransitionOutcome),
    ) -> TransitionOutcome {
        let mut o = TransitionOutcome {
            id: id.into(),
            status,
            attempts: 2,
            duration_ms: 1,
            reason: None,
            edge: None,
            files: None,
        };
        f(&mut o);
        o
    }

    #[test]
    fn the_transition_section_lists_each_set_and_how_it_went() {
        let mut s = the_spec();
        let set = |id: &str, view, b: Option<&str>| TransitionEntry {
            id: id.into(),
            view,
            a: "stone".into(),
            b: b.map(String::from),
            cap: None,
            out: format!("a/sets/{id}.png"),
            edge: None,
            rejected: None,
            notes: None,
        };
        s.transitions = Some(vec![
            set("shore", TransitionView::Top, Some("grass")),
            set("ledge", TransitionView::Side, None),
        ]);
        let md = render(Over {
            spec: s,
            transitions: vec![
                set_outcome("shore", EntryStatus::Done, |o| {
                    o.edge = Some(json!({ "wobble": 0.2 }))
                }),
                set_outcome("ledge", EntryStatus::Unresolved, |o| {
                    o.reason = Some("Seams show.".into())
                }),
            ],
            ..Over::default()
        });
        assert!(md.contains("## Transition sets"));
        assert!(md.contains(
            "| `shore` | top | `stone` meets `grass` | `a/sets/shore.png` | passed after a new \
             edge |"
        ));
        assert!(md.contains(
            "| `ledge` | side | `stone` | `a/sets/ledge.png` | kept, rejected: Seams show. |"
        ));
        assert!(!report().contains("Transition sets"));
    }
}
