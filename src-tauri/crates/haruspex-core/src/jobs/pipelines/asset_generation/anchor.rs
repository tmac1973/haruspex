//! The style anchor: one reference sheet every asset is matched to, and the
//! exact recipe that produced it, both committed into the project. Ports
//! `src/lib/agent/jobs/types/asset-generation/anchor.ts`.
//!
//! On a backend that gives alpha the anchor is the first real sheet the set
//! needs ([`anchor_sheet_plan`]): approving it approves real assets, its
//! palette comes from the set's own subjects, and the Generate stage cuts its
//! assets from this very image. On a backend without alpha it is the older
//! separate picture of representative subjects, which an SD checkpoint needs.
//!
//! Committing it is the whole point. The style becomes a versioned artifact
//! rather than something reconstructed from a recipe against model weights
//! and node versions that will have moved. So adding ten sprites next month
//! matches the hundred already shipped, because it is the same reference
//! image.
//!
//! The person running the job is reached through [`AnchorUser`]:
//! [`ContextAnchorUser`] in a run, a fake in tests. The sheet is kept in the
//! host's image cache ([`JobImageHost::store_image`]) and goes IN the
//! question, by hash, with the options' descriptions; the window registers
//! it and shows it above the question. The step's text goes without it: the
//! run's timeline drops a picture it cannot resolve, and the window
//! registers only the question's.

use std::path::Path;

use async_trait::async_trait;
use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::file_util::write_atomic;
use crate::image_ops::ops::{image_extract_palette, image_palette_spread, image_split_sheet};
use crate::image_ops::profile::{AssetKind, NormalizeProfile};
use crate::inference::CancellationToken;
use crate::job_images::{
    ImageCapabilities, ImageErrorKind, ImageRequest, ImageResult, JobImageHost,
};
use crate::jobs::pipelines::{PipelineContext, CANCELLED};
use crate::tools::delegates::{QuestionImage, QuestionOptionDetail, UserQuestionRequest};
use crate::tools::native::fs::resolve_path;

use super::gate::retry_seed;
use super::prompt_budget::{fit_style, js_len};
use super::prompts::hex_of;
use super::request::colour_word;
use super::sheets::{plan_sheets, sheet_request, SheetPlan, SHEET_EDGE, SHEET_SIZE};
use super::spec::{kind_name, AssetSpec};
use super::types::{AnchorApproval, AnchorOutcome, AnchorSource};

/// `0xRRGGBBAA` as `#RRGGBB`. For the recipe and the UI, never for a prompt.
pub fn hex_color(packed: u32) -> String {
    hex_of(packed)
}

/// The anchor's own prompt: several distinct subjects in one frame.
///
/// One image with several things in it is far easier for a model than
/// several images that agree with each other. It also shows the style
/// ACROSS subject types, which a reference has to do, since the assets
/// matched to it will be characters and props and ground alike.
///
/// Three rules here were paid for in bad generations against SD1.5, each
/// reproducible at a fixed seed:
///
///   1. THE STYLE GOES FIRST. Subjects first, style appended, gave a
///      competent oil painting of a chair. "16-bit pixel art, flat shading,
///      bold dark outline" first gave pixel art of the same subjects.
///      Whatever opens the prompt decides the medium.
///   2. NO "REFERENCE SHEET", NO "2x2 GRID". That phrasing gave a flat brown
///      floor plan, with no subject at all, twice out of two.
///   3. NO GROUND OR TERRAIN AS A SUBJECT. "A patch of ground" among the
///      subjects made the model draw the whole background as grass, and
///      the flat backdrop the key depends on was gone.
pub fn anchor_prompt(spec: &AssetSpec, profile: &NormalizeProfile) -> String {
    let bg = colour_word(profile.background.color);
    // Trimmed to the text encoder's window. A long style pushes the sheet's
    // own composition instruction out of CLIP's 77 tokens: a 637-character
    // style gave abstract blobs with none of the four named subjects.
    //
    // The colour is named ONCE. Measured on SDXL at a fixed seed: naming it
    // twice tinted 30% of the subjects' own pixels that colour, once 12%.
    let subjects = anchor_subjects(spec);
    let opening =
        format!("A sprite sheet of separate game sprites on a plain solid {bg} background:");
    let closing = "Each sprite small, centred and isolated, with empty space around it.";

    // Budget the WHOLE prompt, not the style alone. The style takes whatever
    // the frame and subjects leave.
    let spare = ANCHOR_PROMPT_CHARS as i64
        - js_len(&opening) as i64
        - js_len(closing) as i64
        - js_len(&subjects) as i64
        - 4;
    let style = fit_style(
        &spec.style.prompt,
        spare.max(MIN_STYLE_CHARS as i64) as usize,
    )
    .text;
    [
        format!("{style}."),
        opening,
        format!("{subjects}."),
        closing.to_string(),
    ]
    .join(" ")
}

/// The whole anchor prompt's character budget. 370 characters is about 100
/// tokens: measured working at 339, and failing badly at 519, where the
/// closing instruction fell out of the window.
const ANCHOR_PROMPT_CHARS: usize = 370;

/// Never squeeze the style to nothing: it is what decides the medium.
const MIN_STYLE_CHARS: usize = 60;

/// Longest a single anchor subject may be. Four of these plus the frame fit.
const SUBJECT_HEAD_CHARS: usize = 40;

/// How many of the spec's own subjects the anchor is asked to show.
const ANCHOR_SUBJECTS: usize = 4;

/// The first clause of an entry's prompt, which is the subject itself.
///
/// An entry prompt says everything ONE image needs. Four of them joined ran
/// the anchor prompt past CLIP's window, and the sheet came back as one
/// character filling the frame.
fn subject_head(prompt: &str) -> String {
    let head = prompt.split(',').next().unwrap_or("").trim();
    // A subject with no commas may still be long; take a readable prefix.
    if js_len(head) <= SUBJECT_HEAD_CHARS {
        return head.to_string();
    }
    let units: Vec<u16> = head.encode_utf16().take(SUBJECT_HEAD_CHARS).collect();
    let cut = String::from_utf16_lossy(&units);
    match cut.rfind(' ') {
        Some(space) if space > 0 => cut[..space].to_string(),
        _ => cut,
    }
}

/// The subjects the anchor sheet shows: the spec's own, wherever possible.
///
/// This is what makes the palette usable. A generic sheet in a muted earthy
/// style had no grey for an iron sword and no red for a health potion, and
/// every asset then measured as off-style. One sprite per distinct subject,
/// sampled across kinds, so forty swords do not make a sheet of four swords.
///
/// Textures are left out: naming one makes the model fill the frame with
/// it. A spec of nothing but textures falls back to the generic list.
pub fn anchor_subjects(spec: &AssetSpec) -> String {
    let usable: Vec<_> = spec
        .entries
        .iter()
        .filter(|e| e.kind != AssetKind::Texture && !e.prompt.trim().is_empty())
        .collect();
    if usable.is_empty() {
        return "a character, a hand-held weapon, a piece of furniture, and a small prop".into();
    }
    // Round-robin by kind, so a long run of one kind does not crowd out the
    // others and leave their colours out of the palette.
    let mut queues: Vec<(AssetKind, Vec<&str>)> = Vec::new();
    for e in usable {
        match queues.iter_mut().find(|(k, _)| *k == e.kind) {
            Some((_, q)) => q.push(e.prompt.trim()),
            None => queues.push((e.kind, vec![e.prompt.trim()])),
        }
    }
    let mut picked: Vec<&str> = Vec::new();
    let mut i = 0;
    while picked.len() < ANCHOR_SUBJECTS {
        let before = picked.len();
        for (_, q) in &queues {
            if picked.len() >= ANCHOR_SUBJECTS {
                break;
            }
            if let Some(p) = q.get(i) {
                picked.push(p);
            }
        }
        if picked.len() == before {
            break;
        }
        i += 1;
    }
    picked
        .iter()
        .map(|p| subject_head(p))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The anchor's negative prompt. The second half is the antidote to rule 2
/// of [`anchor_prompt`]: without naming the abstractions, "sheet" and
/// "grid" pull the model toward floor plans even when the words are gone.
pub const ANCHOR_NEGATIVE: &str = "photo, 3d render, text, watermark, busy background, \
     grid, floor plan, map, blueprint, abstract, rectangles, maze, pattern, landscape, scenery";

pub fn anchor_negative_prompt(spec: &AssetSpec) -> String {
    [
        spec.style.negative_prompt.as_deref().unwrap_or(""),
        ANCHOR_NEGATIVE,
    ]
    .into_iter()
    .filter(|s| !s.trim().is_empty())
    .collect::<Vec<_>>()
    .join(", ")
}

/// The sheet's edge: a 2x2 grid of generation-resolution cells, clamped the
/// same way an entry's generation is. A 512px target with the default
/// upscale would otherwise ask for the image the clamp exists to prevent.
pub fn anchor_edge(profile: &NormalizeProfile, max_edge: u32) -> u32 {
    profile
        .target_size
        .saturating_mul(profile.upscale)
        .saturating_mul(2)
        .min(max_edge)
}

/// The sheet that serves as the anchor: the one the spec names, else the
/// first sheet of sprites, else the first sheet at all. `None` when nothing
/// goes on a sheet, as in a set of textures only.
pub fn anchor_sheet_plan(spec: &AssetSpec) -> Option<SheetPlan> {
    let mut plans = plan_sheets(&spec.entries, SHEET_SIZE);
    let named = spec.anchor.sheet.as_deref().and_then(|named| {
        plans
            .iter()
            .position(|p| p.id == named || p.id == format!("{named}_1"))
    });
    let at = named
        .or_else(|| plans.iter().position(|p| p.kind == AssetKind::Sprite))
        .or((!plans.is_empty()).then_some(0))?;
    Some(plans.swap_remove(at))
}

/// A short "what is about to be made", shown beside the sheet.
pub fn spec_summary(spec: &AssetSpec) -> String {
    let mut by_kind: Vec<(&str, usize)> = Vec::new();
    for e in &spec.entries {
        let k = kind_name(e.kind);
        match by_kind.iter_mut().find(|(name, _)| *name == k) {
            Some((_, n)) => *n += 1,
            None => by_kind.push((k, 1)),
        }
    }
    let counts: Vec<String> = by_kind.iter().map(|(k, n)| format!("{n} {k}")).collect();
    let names: Vec<&str> = spec.entries.iter().take(8).map(|e| e.id.as_str()).collect();
    let more = if spec.entries.len() > names.len() {
        format!(", and {} more", spec.entries.len() - names.len())
    } else {
        String::new()
    };
    format!(
        "{} asset(s) — {}: {}{more}",
        spec.entries.len(),
        counts.join(", "),
        names.join(", ")
    )
}

/// One option of the anchor's question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnchorOption {
    pub label: &'static str,
    pub description: &'static str,
    pub recommended: bool,
}

/// The question that asks the person to approve the anchor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnchorQuestion {
    pub question: String,
    /// The sheet, when the host could keep it. It goes IN the question: shown
    /// only in the run's timeline, the question's modal covered it.
    pub image: Option<QuestionImage>,
    pub options: Vec<AnchorOption>,
}

/// The person running the job, as the anchor stage reaches them.
#[async_trait]
pub trait AnchorUser: Send + Sync {
    /// Put the sheet and the spec summary in front of the user, as the
    /// running step's live text.
    fn present(&self, markdown: &str);

    /// Keep the PNG where the person can be shown it, or `None` when it
    /// cannot be.
    async fn show_image(&self, png: &[u8], width: u32, height: u32) -> Option<QuestionImage>;

    /// Ask the question. `Some(label)` for the answer, `None` when the
    /// person dismissed it. `Err` when it could not be asked.
    async fn ask(&self, question: &AnchorQuestion) -> Result<Option<String>, String>;

    /// End the run as cancelled: the person chose not to go on.
    fn stop(&self);
}

/// The error of an attended run that nobody can answer.
pub const NOBODY_TO_APPROVE: &str = "The style anchor needs approving, and nobody can answer \
                                     this run. Start it from the Haruspex window, or run it \
                                     unattended.";

/// [`AnchorUser`] in a run, through its [`PipelineContext`].
pub struct ContextAnchorUser<'a> {
    pub ctx: &'a PipelineContext,
}

#[async_trait]
impl AnchorUser for ContextAnchorUser<'_> {
    fn present(&self, markdown: &str) {
        self.ctx.emit_progress(markdown);
    }

    /// In the host's image cache, when it has one.
    async fn show_image(&self, png: &[u8], width: u32, height: u32) -> Option<QuestionImage> {
        let hash = self
            .ctx
            .core
            .job_images()?
            .store_image(png, width, height)
            .await?;
        Some(QuestionImage {
            hash,
            mime: "image/png".into(),
            width,
            height,
        })
    }

    async fn ask(&self, q: &AnchorQuestion) -> Result<Option<String>, String> {
        self.ctx.check_cancelled()?;
        if !self.ctx.interaction.can_ask() {
            return Err(NOBODY_TO_APPROVE.into());
        }
        let asked = self
            .ctx
            .interaction
            .ask_user(
                UserQuestionRequest {
                    session_id: format!("job-{}-run-{}", self.ctx.job.id, self.ctx.run_id),
                    question: q.question.clone(),
                    options: q.options.iter().map(|o| o.label.to_string()).collect(),
                    multi_select: false,
                    option_details: q
                        .options
                        .iter()
                        .map(|o| QuestionOptionDetail {
                            label: o.label.to_string(),
                            description: Some(o.description.to_string()),
                            recommended: o.recommended,
                        })
                        .collect(),
                    image: q.image.clone(),
                    body: None,
                },
                self.ctx.cancel.clone(),
            )
            .await;
        self.ctx.check_cancelled()?;
        match asked {
            Ok(answer) => Ok(Some(answer)),
            Err(e) => {
                let lower = e.to_ascii_lowercase();
                if lower.contains("abort") || lower.contains("cancel") {
                    Ok(None)
                } else {
                    Err(format!(
                        "The run stopped because a question could not be asked: {e}"
                    ))
                }
            }
        }
    }

    fn stop(&self) {
        self.ctx.cancel.cancel();
    }
}

/// What the anchor stage works with.
pub struct AnchorDeps<'a> {
    /// The working folder the anchor and its recipe are read from and
    /// written to.
    pub workdir: &'a Path,
    pub profile: &'a NormalizeProfile,
    /// Regenerations allowed. Not the per-entry budget; they are different
    /// questions.
    pub anchor_attempts: u32,
    pub attended: bool,
    pub cancel: &'a CancellationToken,
    pub images: &'a dyn JobImageHost,
    pub user: &'a dyn AnchorUser,
    /// What the backend can do. A sheet anchor needs transparency.
    pub caps: Option<&'a ImageCapabilities>,
}

/// When the anchor is a sheet of real assets: the generation to cut them from.
#[derive(Clone, Debug, PartialEq)]
pub struct Pregenerated {
    pub sheet_id: String,
    pub result: ImageResult,
}

#[derive(Clone, Debug)]
pub struct AnchorResult {
    pub outcome: AnchorOutcome,
    /// The anchor image: what the judge compares every asset with.
    pub image: Vec<u8>,
    /// The spec with the palette filled in.
    pub spec: AssetSpec,
    pub pregenerated: Option<Pregenerated>,
}

/// One anchor generation, whichever kind, and the palette taken from it.
struct AnchorShot {
    request: ImageRequest,
    result: ImageResult,
    palette: Vec<u32>,
}

async fn generate(deps: &AnchorDeps<'_>, request: &ImageRequest) -> Result<ImageResult, String> {
    deps.images
        .generate(request, deps.cancel)
        .await
        .map_err(|e| match e.kind {
            ImageErrorKind::Cancelled => CANCELLED.to_string(),
            _ => e.message,
        })
}

async fn shoot(
    spec: &AssetSpec,
    deps: &AnchorDeps<'_>,
    plan: Option<&SheetPlan>,
    seed: Option<u64>,
    edge: u32,
) -> Result<AnchorShot, String> {
    if let Some(plan) = plan {
        let request = ImageRequest {
            seed,
            ..sheet_request(&plan.entries, spec)
        };
        let result = generate(deps, &request).await?;
        // From the CUT sheet: the transparent canvas, and any backdrop an
        // opaque sheet had keyed, cannot enter it. Only the subjects can.
        let split = image_split_sheet(
            result.bytes.clone(),
            deps.profile.alpha_threshold,
            Some(deps.profile.background.clone()),
            Some(deps.profile.palette_size),
        )?;
        return Ok(AnchorShot {
            request,
            result,
            palette: split.palette,
        });
    }
    let request = ImageRequest {
        prompt: anchor_prompt(spec, deps.profile),
        negative_prompt: anchor_negative_prompt(spec),
        width: edge,
        height: edge,
        seed,
        model: spec.style.model.clone().unwrap_or_default(),
        loras: spec.style.loras.clone().unwrap_or_default(),
        ..ImageRequest::default()
    };
    let result = generate(deps, &request).await?;
    let palette = image_extract_palette(
        result.bytes.clone(),
        deps.profile.palette_size,
        Some(deps.profile.background.clone()),
    )?;
    Ok(AnchorShot {
        request,
        result,
        palette,
    })
}

/// A number as `JSON.stringify` writes it: a whole one without a `.0`.
fn js_number<S: Serializer>(n: &f64, s: S) -> Result<S::Ok, S::Error> {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        s.serialize_i64(*n as i64)
    } else {
        s.serialize_f64(*n)
    }
}

#[derive(Serialize)]
struct RecipeSampler<'a> {
    name: &'a str,
    steps: u32,
    #[serde(serialize_with = "js_number")]
    cfg: f64,
}

#[derive(Serialize)]
struct RecipeLora<'a> {
    name: &'a str,
    #[serde(serialize_with = "js_number")]
    strength: f64,
}

/// The committed anchor's recipe (`AnchorRecipe`), in the TypeScript's key
/// order.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AnchorRecipe<'a> {
    version: u32,
    prompt: &'a str,
    negative_prompt: &'a str,
    seed: u64,
    backend: &'a str,
    model: &'a str,
    sampler: RecipeSampler<'a>,
    loras: Vec<RecipeLora<'a>>,
    size: u32,
    palette: &'a [u32],
    created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sheet: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    entries: Option<Vec<&'a str>>,
}

/// An `f32` as JavaScript reads it from JSON: its shortest form, as `f64`.
fn as_js(n: f32) -> f64 {
    n.to_string().parse().unwrap_or(n as f64)
}

/// Reuse the committed anchor, or generate one and, when someone is there,
/// have them approve it. Writes the anchor and its recipe when generated.
///
/// `Err(CANCELLED)` when the run was cancelled or the person stopped it.
pub async fn establish_anchor(
    spec: &AssetSpec,
    deps: &AnchorDeps<'_>,
    max_edge: u32,
) -> Result<AnchorResult, String> {
    // Reuse first, always. Generating is the exception, and this order is
    // what makes a run six months from now match the one that shipped.
    if let Some(reused) = try_reuse(spec, deps) {
        return Ok(reused);
    }

    let plan = if deps.caps.is_some_and(|c| c.transparency) {
        anchor_sheet_plan(spec)
    } else {
        None
    };
    let edge = if plan.is_some() {
        SHEET_EDGE
    } else {
        anchor_edge(deps.profile, max_edge)
    };
    let mut attempts = 0;
    let mut seed: Option<u64> = None;
    let mut approval = AnchorApproval::Auto;
    // Anchors thrown away for an unusable palette, for the run's report.
    let mut rejected = 0;

    let shot = loop {
        attempts += 1;
        let shot = shoot(spec, deps, plan.as_ref(), seed, edge).await?;

        // The anchor's own quality gate, and it runs BEFORE the human is
        // asked. Every asset is quantized into this palette, so one that has
        // collapsed onto a single hue turns the whole set that colour. In
        // the run that found this, 31 of 32 palette entries were green, and
        // a shopping cart came out as a bush.
        let spread = image_palette_spread(shot.palette.clone());
        // Only for the older anchor, whose palette every asset is forced
        // into. A sheet anchor's palette is imposed on nothing.
        let usable = plan.is_some() || spread.ok;
        if !usable && attempts < deps.anchor_attempts {
            // Mechanically unusable: re-roll, and say so in the outcome.
            rejected += 1;
            seed = Some(retry_seed());
            continue;
        }

        if !deps.attended {
            break shot;
        }

        // Show the sheet and the spec together: this is the run's only
        // checkpoint, so it answers what is about to be made and what it
        // will look like.
        let r = &shot.result;
        let image = deps.user.show_image(&r.bytes, r.width, r.height).await;
        // Named in the question when it applies. A human approving a sheet
        // they were not told is unusable is how this bug reached a hundred
        // assets.
        let warning = if plan.is_none() && !spread.ok {
            format!(
                "\n\n**Warning:** {}% of this anchor's palette is a single colour, so every \
                 asset will be pushed toward it whatever its prompt says. This usually means \
                 the sheet is a scene rather than separate subjects on a plain background.",
                (as_js(spread.dominant_fraction) * 100.0).round() as i64
            )
        } else {
            String::new()
        };
        let on_sheet = match &plan {
            Some(p) => format!(
                "\n\nThis sheet is real assets — {} — and they are cut from it if you approve.",
                p.entries
                    .iter()
                    .map(|e| e.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            None => String::new(),
        };
        deps.user
            .present(&format!("{}{on_sheet}{warning}", spec_summary(spec)));
        let last = attempts >= deps.anchor_attempts;
        let mut question = format!(
            "This is the style every asset will be generated in, and the list it will be \
             applied to. Approve to generate them{}.",
            if last {
                ""
            } else {
                ", or ask for a different anchor"
            }
        );
        if !warning.is_empty() {
            question.push(' ');
            question.push_str(warning.replace("**", "").trim());
        }
        let mut options = vec![AnchorOption {
            label: "Approve",
            description: "Use this style.",
            recommended: true,
        }];
        if !last {
            options.push(AnchorOption {
                label: "Regenerate",
                description: "Try a different anchor.",
                recommended: false,
            });
        }
        options.push(AnchorOption {
            label: "Stop",
            description: "End the run so I can edit the spec first.",
            recommended: false,
        });
        let answer = deps
            .user
            .ask(&AnchorQuestion {
                question,
                image,
                options,
            })
            .await?;
        let choice = answer.unwrap_or_else(|| "Stop".into());
        if choice == "Approve" {
            approval = AnchorApproval::Approved;
            break shot;
        }
        if choice == "Regenerate" && !last {
            // A new seed, or the same picture comes back and the button
            // looks broken.
            seed = Some(retry_seed());
            continue;
        }
        // Stop, a dismissed question, or an answer we did not offer, such as
        // a regenerate on the last attempt. The bound lives here rather than
        // in the option list: a loop that trusts its own UI to end it does
        // not end, and going on with an answer we do not understand means a
        // whole set in a style nobody approved.
        deps.user.stop();
        return Err(CANCELLED.into());
    };

    let AnchorShot {
        request,
        result,
        palette,
    } = shot;
    let recipe = AnchorRecipe {
        version: 1,
        prompt: &request.prompt,
        negative_prompt: &request.negative_prompt,
        // The RESOLVED seed, not the `None` we may have sent: a recipe
        // recording "whatever you like" reproduces nothing.
        seed: result.seed,
        backend: &result.backend,
        model: &result.model,
        sampler: RecipeSampler {
            name: &result.sampler.name,
            steps: result.sampler.steps,
            cfg: result.sampler.cfg,
        },
        loras: result
            .loras
            .iter()
            .map(|l| RecipeLora {
                name: &l.name,
                strength: l.strength,
            })
            .collect(),
        size: edge,
        palette: &palette,
        created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        sheet: plan.as_ref().map(|p| p.id.as_str()),
        entries: plan
            .as_ref()
            .map(|p| p.entries.iter().map(|e| e.id.as_str()).collect()),
    };
    let recipe_text = serde_json::to_string_pretty(&recipe).map_err(|e| e.to_string())?;

    write(deps.workdir, &spec.anchor.image, &result.bytes)?;
    write(
        deps.workdir,
        &spec.anchor.recipe,
        format!("{recipe_text}\n").as_bytes(),
    )?;

    let mut next = spec.clone();
    next.normalize.palette = palette.clone();
    Ok(AnchorResult {
        outcome: AnchorOutcome {
            source: AnchorSource::Generated,
            approval,
            attempts,
            rejected,
            palette_size: palette.len() as u32,
            image_path: spec.anchor.image.clone(),
            recipe_path: spec.anchor.recipe.clone(),
        },
        image: result.bytes.clone(),
        spec: next,
        pregenerated: plan.map(|p| Pregenerated {
            sheet_id: p.id,
            result,
        }),
    })
}

fn read_bytes(workdir: &Path, rel: &str) -> Option<Vec<u8>> {
    std::fs::read(resolve_path(rel, Some(workdir)).ok()?).ok()
}

fn read_text(workdir: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(resolve_path(rel, Some(workdir)).ok()?).ok()
}

fn write(workdir: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    write_atomic(&resolve_path(rel, Some(workdir))?, bytes)
}

/// The committed anchor, when there is one.
///
/// The palette copy is not optional. A chained run derives a fresh spec each
/// time, and a fresh spec has an empty palette. Without the recipe's palette
/// copied back, a reused anchor reaches the generation loop with nothing to
/// quantize against, and the set's colours go unchecked for the whole run.
fn try_reuse(spec: &AssetSpec, deps: &AnchorDeps<'_>) -> Option<AnchorResult> {
    let image = read_bytes(deps.workdir, &spec.anchor.image).filter(|b| !b.is_empty())?;
    let raw = read_text(deps.workdir, &spec.anchor.recipe)?;
    // A corrupt recipe falls back to generating rather than failing: the run
    // can still make a coherent set, it just cannot reuse this one.
    let recipe: Value = serde_json::from_str(&raw).ok()?;
    let palette: Vec<u32> = recipe
        .get("palette")
        .and_then(Value::as_array)
        .filter(|p| !p.is_empty())?
        .iter()
        .filter_map(|c| c.as_u64().map(|c| c as u32))
        .collect();

    let mut next = spec.clone();
    next.normalize.palette = palette.clone();
    Some(AnchorResult {
        outcome: AnchorOutcome {
            source: AnchorSource::Reused,
            approval: AnchorApproval::Approved,
            attempts: 0,
            rejected: 0,
            palette_size: palette.len() as u32,
            image_path: spec.anchor.image.clone(),
            recipe_path: spec.anchor.recipe.clone(),
        },
        image,
        spec: next,
        pregenerated: None,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::image_ops::png::encode_rgba;
    use crate::job_images::{DrawingModel, ImageError, SamplerSettings};
    use crate::jobs::pipelines::asset_generation::spec::{fixtures, AssetEntry, AssetStyle};
    use crate::sync_util::LockExt;

    fn profile() -> NormalizeProfile {
        let mut p = fixtures::profile();
        p.target_size = 32;
        p.upscale = 16;
        p.background.color = 0xff00ffff;
        p
    }

    fn spec_with(entries: Vec<AssetEntry>) -> AssetSpec {
        AssetSpec {
            style: AssetStyle {
                prompt: "flat pixel art, muted palette".into(),
                ..AssetStyle::default()
            },
            normalize: profile(),
            entries,
            ..fixtures::spec()
        }
    }

    fn spec() -> AssetSpec {
        spec_with(Vec::new())
    }

    fn entry(id: &str, kind: AssetKind, prompt: &str) -> AssetEntry {
        AssetEntry {
            kind,
            prompt: prompt.into(),
            ..fixtures::entry(id)
        }
    }

    fn entries(list: &[(AssetKind, &str)]) -> Vec<AssetEntry> {
        list.iter()
            .enumerate()
            .map(|(i, (kind, prompt))| entry(&format!("e{i}"), *kind, prompt))
            .collect()
    }

    #[test]
    fn hex_color_reads_the_packed_rgba_dropping_alpha() {
        assert_eq!(hex_color(0xff00ffff), "#ff00ff");
        assert_eq!(hex_color(0x1a1a1aff), "#1a1a1a");
        assert_eq!(hex_color(0x000000ff), "#000000");
    }

    #[test]
    fn colour_word_names_the_key_colours_and_snaps_a_near_miss() {
        assert_eq!(colour_word(0xff00ffff), "magenta");
        assert_eq!(colour_word(0x00ff00ff), "bright green");
        assert_eq!(colour_word(0x000000ff), "black");
        assert_eq!(colour_word(0xfa05f0ff), "magenta");
    }

    #[test]
    fn the_prompt_leads_with_the_style() {
        assert!(anchor_prompt(&spec(), &profile()).starts_with("flat pixel art, muted palette"));
    }

    #[test]
    fn the_prompt_never_says_reference_sheet_or_grid() {
        let p = anchor_prompt(&spec(), &profile()).to_lowercase();
        for word in ["reference sheet", "grid", "2x2"] {
            assert!(!p.contains(word), "{p}");
        }
    }

    #[test]
    fn the_prompt_asks_for_no_ground_or_terrain() {
        let p = anchor_prompt(&spec(), &profile()).to_lowercase();
        let words: Vec<&str> = p
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        // Whole words: "background" contains "ground".
        for word in ["ground", "terrain", "grass", "floor"] {
            assert!(!words.contains(&word), "{p}");
        }
    }

    #[test]
    fn the_prompt_names_the_background_once_and_in_a_word() {
        let p = anchor_prompt(&spec(), &profile());
        assert_eq!(p.matches("magenta").count(), 1);
        let mut green = profile();
        green.background.color = 0x00ff00ff;
        let p = anchor_prompt(&spec(), &green);
        assert!(p.contains("bright green"));
        assert!(!p.contains('#'));
    }

    #[test]
    fn the_prompt_is_exactly_the_typescripts() {
        assert_eq!(
            anchor_prompt(&spec(), &profile()),
            "flat pixel art, muted palette. A sprite sheet of separate game sprites on a plain \
             solid magenta background: a character, a hand-held weapon, a piece of furniture, \
             and a small prop. Each sprite small, centred and isolated, with empty space around \
             it."
        );
    }

    #[test]
    fn a_long_style_is_trimmed_so_the_sheet_instruction_survives() {
        let long = "16-bit era top-down pixel art for a roguelike, 32x32 pixel scale, crisp \
                    chunky pixels with hard pixel edges, strictly no anti-aliasing; \
                    near-orthogonal top-down view with a slight 3/4 tilt; desaturated \
                    post-apocalyptic palette of ash grey, rust orange-brown, faded olive drab, \
                    dusty beige and oxidised teal; bold near-black 1px outline on every \
                    silhouette; flat limited shading of two or three tones per surface; \
                    overhead daylight";
        let mut s = spec();
        s.style.prompt = long.into();
        let p = anchor_prompt(&s, &profile());
        assert!(!p.contains("overhead daylight"));
        assert!(p.contains("sprite sheet"));
        assert!(p.contains("magenta"));
        assert!(p.starts_with("16-bit era top-down pixel art"));
        assert!(p.to_lowercase().contains("isolated"));
    }

    #[test]
    fn the_prompt_shows_the_specs_own_subjects() {
        let s = spec_with(vec![
            entry("a", AssetKind::Sprite, "an iron sword"),
            entry("b", AssetKind::Icon, "a gold coin"),
        ]);
        let p = anchor_prompt(&s, &profile());
        assert!(p.contains("an iron sword"));
        assert!(p.contains("a gold coin"));
    }

    #[test]
    fn subjects_are_sampled_across_kinds() {
        let s = spec_with(entries(&[
            (AssetKind::Sprite, "sword one"),
            (AssetKind::Sprite, "sword two"),
            (AssetKind::Sprite, "sword three"),
            (AssetKind::Sprite, "sword four"),
            (AssetKind::Icon, "a gold coin"),
        ]));
        assert_eq!(
            anchor_subjects(&s),
            "sword one, a gold coin, sword two, sword three"
        );
    }

    #[test]
    fn subjects_leave_textures_out_and_fall_back_when_all_are_textures() {
        let s = spec_with(entries(&[
            (AssetKind::Sprite, "an iron sword"),
            (AssetKind::Texture, "grey cobblestone floor"),
        ]));
        let subjects = anchor_subjects(&s);
        assert!(subjects.contains("an iron sword"));
        assert!(!subjects.contains("cobblestone"));

        let s = spec_with(entries(&[(AssetKind::Texture, "cobblestone")]));
        let subjects = anchor_subjects(&s);
        assert!(subjects.contains("a character"));
        assert!(!subjects.contains("cobblestone"));
    }

    #[test]
    fn a_subject_is_its_first_clause_and_never_long() {
        let s = spec_with(vec![entry(
            "a",
            AssetKind::Sprite,
            "lone scavenger survivor in patched duster coat and respirator, \
             seen top-down from directly above facing down",
        )]);
        let subjects = anchor_subjects(&s);
        assert!(js_len(&subjects) <= 40);
        assert!(subjects.starts_with("lone scavenger survivor"));
        assert!(!subjects.contains("top-down"));

        let s = spec_with(vec![entry("a", AssetKind::Sprite, &"x".repeat(200))]);
        assert!(js_len(&anchor_subjects(&s)) <= 40);
    }

    #[test]
    fn the_whole_prompt_stays_inside_the_encoder_window() {
        let s = spec_with(
            (0..6)
                .map(|n| {
                    entry(
                        &format!("e{n}"),
                        AssetKind::Sprite,
                        &format!(
                            "subject {n} with a great many descriptive words about it, seen \
                             from directly above"
                        ),
                    )
                })
                .collect(),
        );
        let p = anchor_prompt(&s, &profile());
        // ~3.7 characters per CLIP token; 100 is measured-working.
        assert!((js_len(&p) as f64 / 3.7) < 100.0, "{p}");
    }

    #[test]
    fn never_more_subjects_than_a_sheet_can_show() {
        let many: Vec<(AssetKind, String)> = (0..20)
            .map(|i| (AssetKind::Sprite, format!("thing {i}")))
            .collect();
        let list: Vec<(AssetKind, &str)> = many.iter().map(|(k, p)| (*k, p.as_str())).collect();
        let subjects = anchor_subjects(&spec_with(entries(&list)));
        assert_eq!(subjects.split(", ").count(), 4);
    }

    #[test]
    fn the_negative_joins_the_styles_with_the_anchors() {
        let mut s = spec();
        s.style.negative_prompt = Some("blurry".into());
        let n = anchor_negative_prompt(&s);
        assert!(n.starts_with("blurry, photo"));
        assert!(n.contains("busy background"));
        let n = anchor_negative_prompt(&spec());
        for word in ["grid", "floor plan", "blueprint", "abstract"] {
            assert!(n.contains(word));
        }
        assert!(!n.starts_with(','));
    }

    #[test]
    fn the_edge_is_a_2x2_grid_clamped() {
        let mut p = profile();
        p.target_size = 32;
        p.upscale = 8;
        assert_eq!(anchor_edge(&p, 4096), 512);
        p.target_size = 512;
        p.upscale = 16;
        assert_eq!(anchor_edge(&p, 1024), 1024);
    }

    #[test]
    fn the_summary_counts_by_kind_and_truncates() {
        let mut list = entries(&[(AssetKind::Sprite, "p"), (AssetKind::Sprite, "p")]);
        list.push(entry("t", AssetKind::Texture, "p"));
        let s = spec_summary(&spec_with(list));
        assert_eq!(s, "3 asset(s) — 2 sprite, 1 texture: e0, e1, t");

        let many: Vec<(AssetKind, &str)> = (0..20).map(|_| (AssetKind::Sprite, "p")).collect();
        let s = spec_summary(&spec_with(entries(&many)));
        assert!(s.contains("and 12 more"));
        assert!(!s.contains("e19"));
    }

    // ---- the sheet anchor (anchorSheet.test.ts) and the stage ----

    fn sheeted(id: &str, sheet: &str) -> AssetEntry {
        AssetEntry {
            sheet: Some(sheet.into()),
            ..fixtures::entry(id)
        }
    }

    fn sheet_spec() -> AssetSpec {
        let mut s = spec_with(vec![
            sheeted("ghoul", "characters"),
            sheeted("sword", "items"),
            sheeted("potion", "items"),
            AssetEntry {
                kind: AssetKind::Texture,
                seamless: Some(true),
                ..fixtures::entry("grass")
            },
        ]);
        s.style.prompt = "16-bit pixel art".into();
        s
    }

    /// A transparent picture with a square of each colour, far apart.
    fn picture(colours: &[[u8; 3]]) -> Vec<u8> {
        let mut img = RgbaImage::from_pixel(256, 256, Rgba([0, 0, 0, 0]));
        for (i, c) in colours.iter().enumerate() {
            let (x0, y0) = (8 + (i as u32 % 4) * 60, 8 + (i as u32 / 4) * 60);
            for y in y0..y0 + 40 {
                for x in x0..x0 + 40 {
                    img.put_pixel(x, y, Rgba([c[0], c[1], c[2], 255]));
                }
            }
        }
        encode_rgba(&img, "picture").unwrap()
    }

    const SPREAD: &[[u8; 3]] = &[[200, 30, 30], [30, 180, 30], [30, 30, 200], [220, 200, 40]];
    const ONE_HUE: &[[u8; 3]] = &[[200, 30, 30], [150, 20, 20], [240, 60, 60], [100, 10, 10]];

    /// An image model that draws `png` and records what it was asked for.
    struct FakeImages {
        png: Vec<u8>,
        requests: Mutex<Vec<ImageRequest>>,
    }

    impl FakeImages {
        fn new(png: Vec<u8>) -> Self {
            Self {
                png,
                requests: Mutex::new(Vec::new()),
            }
        }

        fn requests(&self) -> Vec<ImageRequest> {
            self.requests.lock_or_recover().clone()
        }
    }

    #[async_trait]
    impl JobImageHost for FakeImages {
        fn drawing_model(&self) -> Option<DrawingModel> {
            None
        }

        async fn capabilities(&self) -> ImageCapabilities {
            ImageCapabilities::default()
        }

        async fn generate(
            &self,
            request: &ImageRequest,
            _cancel: &CancellationToken,
        ) -> Result<ImageResult, ImageError> {
            self.requests.lock_or_recover().push(request.clone());
            Ok(ImageResult {
                bytes: self.png.clone(),
                width: 256,
                height: 256,
                seed: request.seed.unwrap_or(77),
                model: "ming.safetensors".into(),
                backend: "comfyui".into(),
                sampler: SamplerSettings {
                    name: "euler".into(),
                    steps: 12,
                    cfg: 1.0,
                },
                ..ImageResult::default()
            })
        }
    }

    /// A person who gives scripted answers (`None` dismisses), then approves.
    #[derive(Default)]
    struct FakeUser {
        hash: Option<String>,
        answers: Mutex<VecDeque<Option<String>>>,
        shown: Mutex<Vec<String>>,
        asked: Mutex<Vec<AnchorQuestion>>,
        stopped: Mutex<bool>,
    }

    impl FakeUser {
        fn answering(answers: &[Option<&str>]) -> Self {
            Self {
                answers: Mutex::new(answers.iter().map(|a| a.map(String::from)).collect()),
                ..Self::default()
            }
        }
    }

    #[async_trait]
    impl AnchorUser for FakeUser {
        fn present(&self, markdown: &str) {
            self.shown.lock_or_recover().push(markdown.to_string());
        }

        async fn show_image(&self, _png: &[u8], w: u32, h: u32) -> Option<QuestionImage> {
            self.hash.clone().map(|hash| QuestionImage {
                hash,
                mime: "image/png".into(),
                width: w,
                height: h,
            })
        }

        async fn ask(&self, q: &AnchorQuestion) -> Result<Option<String>, String> {
            self.asked.lock_or_recover().push(q.clone());
            Ok(self
                .answers
                .lock_or_recover()
                .pop_front()
                .unwrap_or(Some("Approve".into())))
        }

        fn stop(&self) {
            *self.stopped.lock_or_recover() = true;
        }
    }

    const ALPHA: ImageCapabilities = ImageCapabilities {
        transparency: true,
        seamless_tiling: false,
        loras: false,
        max_loras: 0,
        edit: false,
        max_edit_images: 0,
    };
    const OPAQUE: ImageCapabilities = ImageCapabilities {
        transparency: false,
        seamless_tiling: false,
        loras: false,
        max_loras: 0,
        edit: false,
        max_edit_images: 0,
    };

    struct Stage {
        dir: tempfile::TempDir,
        cancel: CancellationToken,
        images: FakeImages,
        user: FakeUser,
    }

    impl Stage {
        fn new(png: Vec<u8>, user: FakeUser) -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                cancel: CancellationToken::new(),
                images: FakeImages::new(png),
                user,
            }
        }

        async fn run(
            &self,
            spec: &AssetSpec,
            caps: &ImageCapabilities,
            attended: bool,
        ) -> Result<AnchorResult, String> {
            let deps = AnchorDeps {
                workdir: self.dir.path(),
                profile: &spec.normalize,
                anchor_attempts: 3,
                attended,
                cancel: &self.cancel,
                images: &self.images,
                user: &self.user,
                caps: Some(caps),
            };
            establish_anchor(spec, &deps, 1024).await
        }

        fn read(&self, rel: &str) -> Option<String> {
            std::fs::read_to_string(self.dir.path().join(rel)).ok()
        }
    }

    #[test]
    fn the_sheet_plan_takes_the_named_sheet_else_the_first_sprites() {
        let mut s = sheet_spec();
        s.anchor.sheet = Some("items".into());
        let ids: Vec<String> = anchor_sheet_plan(&s)
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, vec!["sword", "potion"]);
        assert_eq!(anchor_sheet_plan(&sheet_spec()).unwrap().id, "characters");
        let textures = spec_with(vec![AssetEntry {
            kind: AssetKind::Texture,
            ..fixtures::entry("grass")
        }]);
        assert_eq!(anchor_sheet_plan(&textures), None);
    }

    #[tokio::test]
    async fn a_sheet_anchor_is_the_named_sheet_drawn_transparent_at_the_sheet_edge() {
        let st = Stage::new(picture(SPREAD), FakeUser::default());
        let mut s = sheet_spec();
        s.anchor.sheet = Some("items".into());
        let r = st.run(&s, &ALPHA, false).await.unwrap();
        let reqs = st.images.requests();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].transparent);
        assert_eq!((reqs[0].width, reqs[0].height), (1024, 1024));
        assert!(
            reqs[0].prompt.contains("a sword; a potion"),
            "{}",
            reqs[0].prompt
        );
        assert_eq!(r.pregenerated.unwrap().sheet_id, "items");
        assert_eq!(r.outcome.approval, AnchorApproval::Auto);
        assert_eq!(r.outcome.source, AnchorSource::Generated);
    }

    #[tokio::test]
    async fn a_sheet_anchor_takes_its_palette_from_the_cut_sheet() {
        let png = picture(SPREAD);
        let st = Stage::new(png.clone(), FakeUser::default());
        let s = sheet_spec();
        let r = st.run(&s, &ALPHA, false).await.unwrap();
        let cut = image_split_sheet(
            png,
            s.normalize.alpha_threshold,
            Some(s.normalize.background.clone()),
            Some(16),
        )
        .unwrap();
        assert!(!cut.palette.is_empty());
        assert_eq!(r.spec.normalize.palette, cut.palette);
        assert_eq!(r.outcome.palette_size, cut.palette.len() as u32);
    }

    #[tokio::test]
    async fn a_sheet_anchor_records_its_sheet_and_entries_in_the_recipe() {
        let st = Stage::new(picture(SPREAD), FakeUser::default());
        let r = st.run(&sheet_spec(), &ALPHA, false).await.unwrap();
        let text = st.read("a/anchor.json").unwrap();
        assert!(text.ends_with("}\n"));
        assert!(text.contains("\n  \"cfg\": 1\n") || text.contains("\"cfg\": 1\n"));
        let recipe: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(recipe["sheet"], "characters");
        assert_eq!(recipe["entries"], serde_json::json!(["ghoul"]));
        assert_eq!(recipe["seed"], 77);
        assert_eq!(recipe["size"], 1024);
        assert_eq!(
            recipe["palette"],
            serde_json::to_value(&r.spec.normalize.palette).unwrap()
        );
        let prompt = recipe["prompt"].as_str().unwrap();
        assert!(
            prompt.contains("A single game sprite of a ghoul"),
            "{prompt}"
        );
        let keys: Vec<&str> = recipe
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert!(keys.contains(&"createdAt") && keys.contains(&"negativePrompt"));
        assert!(std::fs::read(st.dir.path().join("a/anchor.png")).is_ok());
    }

    #[tokio::test]
    async fn a_sheet_anchor_tells_the_person_approving_it_that_these_are_real_assets() {
        let user = FakeUser {
            hash: Some("abc".into()),
            ..FakeUser::default()
        };
        let st = Stage::new(picture(SPREAD), user);
        let r = st.run(&sheet_spec(), &ALPHA, true).await.unwrap();
        let shown = st.user.shown.lock_or_recover().clone();
        assert_eq!(
            shown,
            vec!["4 asset(s) — 3 sprite, 1 texture: ghoul, \
                 sword, potion, grass\n\nThis sheet is real assets — ghoul — and they are cut \
                 from it if you approve."
                .to_string()]
        );
        let asked = st.user.asked.lock_or_recover().clone();
        assert_eq!(asked.len(), 1);
        assert_eq!(
            asked[0].image.as_ref().map(|i| i.hash.as_str()),
            Some("abc")
        );
        assert_eq!(
            asked[0].question,
            "This is the style every asset will be generated in, and the list it will be \
             applied to. Approve to generate them, or ask for a different anchor."
        );
        let labels: Vec<&str> = asked[0].options.iter().map(|o| o.label).collect();
        assert_eq!(labels, vec!["Approve", "Regenerate", "Stop"]);
        assert_eq!(r.outcome.approval, AnchorApproval::Approved);
    }

    #[tokio::test]
    async fn the_old_anchor_is_drawn_on_a_backend_without_alpha() {
        let png = picture(SPREAD);
        let st = Stage::new(png.clone(), FakeUser::default());
        let s = sheet_spec();
        let r = st.run(&s, &OPAQUE, false).await.unwrap();
        let reqs = st.images.requests();
        assert!(!reqs[0].transparent);
        assert_eq!(reqs[0].width, 1024);
        assert_eq!(reqs[0].prompt, anchor_prompt(&s, &s.normalize));
        assert_eq!(reqs[0].negative_prompt, anchor_negative_prompt(&s));
        assert!(r.pregenerated.is_none());
        let want = image_extract_palette(png, 16, Some(s.normalize.background.clone())).unwrap();
        assert_eq!(r.spec.normalize.palette, want);
        let recipe: Value = serde_json::from_str(&st.read("a/anchor.json").unwrap()).unwrap();
        assert!(recipe.get("sheet").is_none());
    }

    #[tokio::test]
    async fn a_committed_anchor_is_reused_not_regenerated() {
        let st = Stage::new(picture(SPREAD), FakeUser::default());
        let a = st.dir.path().join("a");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join("anchor.png"), [1]).unwrap();
        std::fs::write(
            a.join("anchor.json"),
            r#"{ "palette": [538976511, 2153791743], "sheet": "characters" }"#,
        )
        .unwrap();
        let r = st.run(&sheet_spec(), &ALPHA, true).await.unwrap();
        assert!(st.images.requests().is_empty());
        assert_eq!(r.outcome.source, AnchorSource::Reused);
        assert_eq!(r.outcome.approval, AnchorApproval::Approved);
        assert_eq!(r.spec.normalize.palette, vec![538976511, 2153791743]);
        assert_eq!(r.image, vec![1]);
        assert!(r.pregenerated.is_none());
        assert!(st.user.asked.lock_or_recover().is_empty());
    }

    #[tokio::test]
    async fn a_corrupt_or_empty_recipe_is_generated_again() {
        for recipe in ["{ nope", r#"{ "palette": [] }"#] {
            let st = Stage::new(picture(SPREAD), FakeUser::default());
            let a = st.dir.path().join("a");
            std::fs::create_dir_all(&a).unwrap();
            std::fs::write(a.join("anchor.png"), [1]).unwrap();
            std::fs::write(a.join("anchor.json"), recipe).unwrap();
            let r = st.run(&sheet_spec(), &ALPHA, false).await.unwrap();
            assert_eq!(r.outcome.source, AnchorSource::Generated);
        }
    }

    #[tokio::test]
    async fn a_sheet_anchor_is_not_rerolled_for_a_palette_that_leans_on_one_colour() {
        let png = picture(ONE_HUE);
        let cut =
            image_split_sheet(png.clone(), None, Some(profile().background), Some(16)).unwrap();
        assert!(!image_palette_spread(cut.palette).ok);
        let st = Stage::new(png, FakeUser::default());
        let r = st.run(&sheet_spec(), &ALPHA, false).await.unwrap();
        assert_eq!(st.images.requests().len(), 1);
        assert_eq!(r.outcome.rejected, 0);
    }

    #[tokio::test]
    async fn the_old_anchor_rerolls_a_collapsed_palette_and_warns_on_the_last() {
        let st = Stage::new(picture(ONE_HUE), FakeUser::default());
        let r = st.run(&sheet_spec(), &OPAQUE, true).await.unwrap();
        let reqs = st.images.requests();
        assert_eq!(reqs.len(), 3);
        // A new seed for each re-roll.
        assert_eq!(reqs[0].seed, None);
        assert!(reqs[1].seed.is_some() && reqs[2].seed.is_some());
        assert_eq!((r.outcome.attempts, r.outcome.rejected), (3, 2));
        let asked = st.user.asked.lock_or_recover().clone();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].question.contains(
            "Approve to generate them. Warning: 100% of this anchor's palette is a single \
             colour"
        ));
        let labels: Vec<&str> = asked[0].options.iter().map(|o| o.label).collect();
        assert_eq!(labels, vec!["Approve", "Stop"]);
        let shown = st.user.shown.lock_or_recover().clone();
        assert!(shown[0].contains("\n\n**Warning:** 100% of this anchor's"));
        assert!(!shown[0].starts_with("!["));
    }

    #[tokio::test]
    async fn regenerate_draws_again_with_a_new_seed() {
        let user = FakeUser::answering(&[Some("Regenerate")]);
        let st = Stage::new(picture(SPREAD), user);
        let r = st.run(&sheet_spec(), &ALPHA, true).await.unwrap();
        let reqs = st.images.requests();
        assert_eq!(reqs.len(), 2);
        assert!(reqs[1].seed.is_some());
        assert_eq!((r.outcome.attempts, r.outcome.rejected), (2, 0));
        assert_eq!(st.user.asked.lock_or_recover().len(), 2);
    }

    #[tokio::test]
    async fn stop_a_dismissal_or_an_unoffered_answer_ends_the_run() {
        for answer in [Some("Stop"), None, Some("Something else")] {
            let st = Stage::new(picture(SPREAD), FakeUser::answering(&[answer]));
            let r = st.run(&sheet_spec(), &ALPHA, true).await;
            assert_eq!(r.unwrap_err(), CANCELLED);
            assert!(*st.user.stopped.lock_or_recover());
            assert!(st.read("a/anchor.json").is_none());
        }
        // A regenerate on the last attempt is not offered, and not obeyed.
        let user =
            FakeUser::answering(&[Some("Regenerate"), Some("Regenerate"), Some("Regenerate")]);
        let st = Stage::new(picture(SPREAD), user);
        assert_eq!(
            st.run(&sheet_spec(), &ALPHA, true).await.unwrap_err(),
            CANCELLED
        );
        assert_eq!(st.images.requests().len(), 3);
    }

    #[tokio::test]
    async fn a_cancelled_drawing_is_a_cancelled_run() {
        struct Cancelled;
        #[async_trait]
        impl JobImageHost for Cancelled {
            fn drawing_model(&self) -> Option<DrawingModel> {
                None
            }
            async fn capabilities(&self) -> ImageCapabilities {
                ImageCapabilities::default()
            }
            async fn generate(
                &self,
                _r: &ImageRequest,
                _c: &CancellationToken,
            ) -> Result<ImageResult, ImageError> {
                Err(ImageError::new(ImageErrorKind::Cancelled, "stopped"))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let user = FakeUser::default();
        let s = sheet_spec();
        let deps = AnchorDeps {
            workdir: dir.path(),
            profile: &s.normalize,
            anchor_attempts: 3,
            attended: false,
            cancel: &cancel,
            images: &Cancelled,
            user: &user,
            caps: Some(&ALPHA),
        };
        assert_eq!(
            establish_anchor(&s, &deps, 1024).await.unwrap_err(),
            CANCELLED
        );
    }
}
