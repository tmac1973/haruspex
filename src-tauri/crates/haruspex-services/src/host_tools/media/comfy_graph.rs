//! A ComfyUI drawing as the window builds it, with no network of its own.
//!
//! This is the pure half of the window's ComfyUI image backend
//! (`src/lib/image/comfyui/` and `src/lib/comfyui/`), for `generate_image`
//! with no window open: the model family read from the filename
//! (`families.ts`), the bundled workflows and their field maps
//! (`templates/index.ts`, the graphs loaded from the same JSON files), the
//! choice of workflow (`selectTemplate`), the companion files found in the
//! server's own lists (`resolveCompanions`), the filled graph (`prepare` and
//! `applyFieldMap`), and the readers for ComfyUI's answers (`rejectionMessage`,
//! `history` and `throwIfFailed`).
//!
//! Drawing and plain edits are here. An edit workflow is chosen only for an
//! edit ([`select_edit_template`]) and a drawing never gets one
//! ([`select_template`]); how many pictures each family combines is
//! [`max_edit_images`], and whether the server has the nodes an edit needs is
//! [`server_edits`] (`editsByServer`). An extend goes into a plain drawing
//! graph with [`Template::apply_inpaint`]. Resume stays in the window.
//!
//! A field map is kept as JSON, as the window keeps it, so a user's own map
//! (Settings → Image generation → Custom workflow) is read and checked by the
//! same rules as a bundled one.

use std::sync::OnceLock;

use haruspex_core::job_images::{LoraRef, SamplerSettings};
use serde_json::{json, Map, Value};

// ---- What the server has ------------------------------------------------------

/// ComfyUI's GET answers, as the window asks for them:
/// `get("/object_info/UNETLoader")` and so on.
#[async_trait::async_trait]
pub trait ComfyLister: Send + Sync {
    async fn get(&self, path: &str) -> Result<Value, String>;
}

/// The option list of one loader input (`optionsOf`): a bare list, or
/// `["COMBO", {options}]` from a node on ComfyUI's newer node API.
pub async fn options_of(
    lister: &dyn ComfyLister,
    class: &str,
    input: &str,
) -> Result<Vec<String>, String> {
    let info = lister.get(&format!("/object_info/{class}")).await?;
    Ok(options_in(&info, class, input))
}

/// The option list of one loader input in an `/object_info/<class>` answer.
pub fn options_in(info: &Value, class: &str, input: &str) -> Vec<String> {
    let declared = &info[class]["input"]["required"][input];
    let names = if declared[0] == "COMBO" {
        &declared[1]["options"]
    } else {
        &declared[0]
    };
    names
        .as_array()
        .map(|all| {
            all.iter()
                .filter_map(|n| n.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

// ---- Filename patterns ----------------------------------------------------------

/// One step of a filename pattern.
enum Atom {
    /// One byte from the set; `optional` when followed by `?`.
    Class { set: Vec<u8>, optional: bool },
    /// `.`: any one byte, or none when optional.
    Any { optional: bool },
    /// `.*`
    AnyRun,
}

/// Whether `name` matches `pattern`, ignoring ASCII case, as the window's
/// regular expressions do (`/…/i`, unanchored unless `^` or `$`).
///
/// The app crate has no regex engine, and these patterns use only `^`, `$`,
/// `.*`, `[…]`, `\.` and `?`, so this reads exactly that much.
pub fn matches(pattern: &str, name: &str) -> bool {
    let p = pattern.as_bytes();
    let mut atoms = Vec::new();
    let mut i = 0;
    let start = p.first() == Some(&b'^');
    if start {
        i = 1;
    }
    let end = p.last() == Some(&b'$');
    let stop = if end { p.len() - 1 } else { p.len() };
    while i < stop {
        let atom = match p[i] {
            b'.' if p.get(i + 1) == Some(&b'*') => {
                i += 2;
                atoms.push(Atom::AnyRun);
                continue;
            }
            b'.' => {
                i += 1;
                Atom::Any { optional: false }
            }
            b'[' => {
                let close = p[i..]
                    .iter()
                    .position(|&c| c == b']')
                    .map_or(stop, |at| i + at);
                let set = p[i + 1..close].to_ascii_lowercase();
                i = close + 1;
                Atom::Class {
                    set,
                    optional: false,
                }
            }
            b'\\' => {
                let c = p.get(i + 1).copied().unwrap_or(b'\\');
                i += 2;
                Atom::Class {
                    set: vec![c.to_ascii_lowercase()],
                    optional: false,
                }
            }
            c => {
                i += 1;
                Atom::Class {
                    set: vec![c.to_ascii_lowercase()],
                    optional: false,
                }
            }
        };
        let optional = p.get(i) == Some(&b'?') && i < stop;
        if optional {
            i += 1;
        }
        atoms.push(match atom {
            Atom::Class { set, .. } => Atom::Class { set, optional },
            Atom::Any { .. } => Atom::Any { optional },
            run => run,
        });
    }
    let s = name.to_ascii_lowercase().into_bytes();
    if start {
        return match_at(&atoms, &s, 0, end);
    }
    (0..=s.len()).any(|from| match_at(&atoms, &s, from, end))
}

fn match_at(atoms: &[Atom], s: &[u8], at: usize, end: bool) -> bool {
    let Some((first, rest)) = atoms.split_first() else {
        return !end || at == s.len();
    };
    match first {
        Atom::AnyRun => (at..=s.len()).rev().any(|to| match_at(rest, s, to, end)),
        Atom::Any { optional } => {
            (at < s.len() && match_at(rest, s, at + 1, end))
                || (*optional && match_at(rest, s, at, end))
        }
        Atom::Class { set, optional } => {
            (s.get(at).is_some_and(|c| set.contains(c)) && match_at(rest, s, at + 1, end))
                || (*optional && match_at(rest, s, at, end))
        }
    }
}

// ---- Families -------------------------------------------------------------------

/// Which kind of model a ComfyUI request runs on (`ModelFamily`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Sd,
    Ming,
    Qwen21,
    Qwen21Turbo,
    Flux2Klein,
    QwenEdit2511,
}

impl Family {
    /// Whether pictures from this family may not be used commercially: the
    /// window's `nonCommercialModel` for a ComfyUI entry.
    pub fn non_commercial(self) -> bool {
        matches!(self, Family::Qwen21 | Family::Qwen21Turbo)
    }
}

/// In order: Turbo before the base model, whose pattern it also matches. Only
/// klein's distilled 4B; the base model samples otherwise and the 9B is
/// non-commercial.
const FAMILY_PATTERNS: [(Family, &str); 5] = [
    (Family::Ming, "ming[_-]?image"),
    (Family::Qwen21Turbo, "qwen[_-]?image[_-]?2[._-]?1.*turbo"),
    (Family::Qwen21, "qwen[_-]?image[_-]?2[._-]?1"),
    (Family::Flux2Klein, "flux[._-]?2[._-]?klein[._-]?4b"),
    (Family::QwenEdit2511, "qwen[_-]?image[_-]?edit[_-]?2511"),
];

/// The family a model filename names (`familyOf`); anything else is an SD
/// checkpoint, so an old configuration keeps working.
pub fn family_of(model: &str) -> Family {
    FAMILY_PATTERNS
        .iter()
        .find(|(_, pattern)| matches(pattern, model))
        .map_or(Family::Sd, |(family, _)| *family)
}

/// The release a Ming file names (`ming_image_0.2_design_…` → `0.2`), or None
/// (`mingVersion`).
fn ming_version(name: &str) -> Option<String> {
    let b = name.to_ascii_lowercase().into_bytes();
    let digits = |from: usize| {
        b[from.min(b.len())..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    for at in 0..b.len() {
        if !b[at..].starts_with(b"ming") {
            continue;
        }
        let mut i = at + 4;
        if matches!(b.get(i), Some(b'_' | b'-')) {
            i += 1;
        }
        if !b[i..].starts_with(b"image") {
            continue;
        }
        i += 5;
        // `[_-]?` takes the separator when it can, and gives it back if not.
        let tries = if matches!(b.get(i), Some(b'_' | b'-')) {
            vec![i + 1, i]
        } else {
            vec![i]
        };
        for from in tries {
            let whole = digits(from);
            if whole == 0 || b.get(from + whole) != Some(&b'.') {
                continue;
            }
            let part = digits(from + whole + 1);
            if part > 0 {
                let end = from + whole + 1 + part;
                return Some(String::from_utf8_lossy(&b[from..end]).into_owned());
            }
        }
    }
    None
}

/// Whether `file` can go with `model`: the same Ming release, or one of them
/// names none (`sameRelease`).
fn same_release(file: &str, model: Option<&str>) -> bool {
    let Some(model) = model else {
        return true;
    };
    match (ming_version(file), ming_version(model)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// Files that share a companion's prefix but are another model or a prompt
/// rewriter.
const NOT_A_COMPANION: [&str; 2] = ["layer", "_pe_"];

/// The first name matching the first pattern that matches anything
/// (`pickCompanion`).
pub fn pick_companion(names: &[String], wanted: &[&str]) -> Option<String> {
    let candidates: Vec<&String> = names
        .iter()
        .filter(|n| {
            let lower = n.to_ascii_lowercase();
            !NOT_A_COMPANION.iter().any(|bad| lower.contains(bad))
        })
        .collect();
    wanted.iter().find_map(|pattern| {
        candidates
            .iter()
            .find(|n| matches(pattern, n))
            .map(|n| (*n).clone())
    })
}

/// What to look for beside a family's diffusion model, best first.
struct Wanted {
    text_encoder: &'static [&'static str],
    vae: &'static [&'static str],
    lora: Option<&'static [&'static str]>,
    /// What the error messages call the family's files.
    label: &'static str,
}

const QWEN21_TEXT_ENCODER: &[&str] = &["^qwen3vl_8b.*int8", "^qwen3vl_8b.*w4a8", "^qwen3vl_8b"];
const QWEN21_VAE: &[&str] = &["^qwen_image_2[._]1.*vae"];

fn wanted(family: Family) -> Option<Wanted> {
    Some(match family {
        Family::Sd => return None,
        // The w4a8 encoder first: the smallest, and no different in the spike.
        Family::Ming => Wanted {
            text_encoder: &[
                "^ming_image.*ling.*w4a8",
                "^ming_image.*ling.*int8",
                "^ming_image.*ling",
            ],
            vae: &["^ming_image.*vae"],
            lora: None,
            label: "Ming-Image",
        },
        // Turbo shares the base model's text encoder and VAE.
        Family::Qwen21 | Family::Qwen21Turbo => Wanted {
            text_encoder: QWEN21_TEXT_ENCODER,
            vae: QWEN21_VAE,
            lora: None,
            label: "Qwen-Image-2.1",
        },
        // The bf16 encoder first, as ComfyUI's klein workflows load it.
        Family::Flux2Klein => Wanted {
            text_encoder: &["^qwen_3_4b\\.safetensors$", "^qwen_3_4b.*fp8", "^qwen_3_4b"],
            vae: &["^flux2[_-]?vae"],
            lora: None,
            label: "FLUX.2 klein",
        },
        // Qwen-Image's own encoder and VAE, and lightx2v's 4-step LoRA.
        Family::QwenEdit2511 => Wanted {
            text_encoder: &["^qwen_2\\.5_vl_7b.*fp8", "^qwen_2\\.5_vl_7b"],
            vae: &["^qwen_image_vae"],
            lora: Some(&["qwen[_-]?image[_-]?edit[_-]?2511[_-]?lightning[_-]?4steps"]),
            label: "Qwen-Image-Edit-2511",
        },
    })
}

/// The separate files a DiT family loads beside its diffusion model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Companions {
    pub text_encoder: String,
    pub vae: String,
    /// A LoRA the family's workflows always load, such as 2511's Lightning.
    pub lora: Option<String>,
}

/// A family's text encoder and VAE (and LoRA, for 2511) from what the server
/// has (`resolveCompanions`). `model`, the diffusion model, narrows the text
/// encoder to its own Ming release. The errors name the missing file in the
/// window's words, or are the lister's own.
pub async fn resolve_companions(
    lister: &dyn ComfyLister,
    family: Family,
    model: &str,
) -> Result<Companions, String> {
    let Some(want) = wanted(family) else {
        return Err("An SD checkpoint carries its own text encoder and VAE.".to_string());
    };
    let model = (!model.is_empty()).then_some(model);
    let (encoders, vaes, loras) = tokio::join!(
        options_of(lister, "CLIPLoader", "clip_name"),
        options_of(lister, "VAELoader", "vae_name"),
        async {
            match want.lora {
                Some(_) => options_of(lister, "LoraLoaderModelOnly", "lora_name").await,
                None => Ok(Vec::new()),
            }
        }
    );
    let (encoders, vaes, loras) = (encoders?, vaes?, loras?);
    let encoders: Vec<String> = encoders
        .into_iter()
        .filter(|n| same_release(n, model))
        .collect();
    let label = want.label;
    let Some(text_encoder) = pick_companion(&encoders, want.text_encoder) else {
        let release = model
            .and_then(ming_version)
            .map(|r| format!(" {r}"))
            .unwrap_or_default();
        return Err(format!(
            "The backend has no {label}{release} text encoder in models/text_encoders — Settings → Image generation → Install."
        ));
    };
    let Some(vae) = pick_companion(&vaes, want.vae) else {
        return Err(format!(
            "The backend has no {label} VAE in models/vae — Settings → Image generation → Install."
        ));
    };
    let lora = match want.lora {
        Some(patterns) => match pick_companion(&loras, patterns) {
            Some(found) => Some(found),
            None => {
                return Err(format!(
                    "The backend has no {label} Lightning LoRA in models/loras — Settings → Image generation → Install."
                ))
            }
        },
        None => None,
    };
    Ok(Companions {
        text_encoder,
        vae,
        lora,
    })
}

/// Whether the server has this diffusion model (DiT families) or checkpoint
/// (SD), or None when it will not say (`hasModel`). An empty list is "no".
async fn has_model(lister: &dyn ComfyLister, family: Family, name: &str) -> Option<bool> {
    let names = match family {
        Family::Sd => options_of(lister, "CheckpointLoaderSimple", "ckpt_name").await,
        _ => options_of(lister, "UNETLoader", "unet_name").await,
    };
    names.ok().map(|all| all.iter().any(|n| n == name))
}

/// Why the server can't draw with `model` (the trimmed name), or None
/// (`probeModel`). A server that won't list its models is not held against
/// it: the check is a convenience, not a gate.
pub async fn model_problem(
    lister: &dyn ComfyLister,
    family: Family,
    model: &str,
) -> Option<String> {
    if model.is_empty() {
        return Some("No model is set — Settings → Image generation.".to_string());
    }
    if has_model(lister, family, model).await == Some(false) {
        return Some(if family == Family::Sd {
            format!(
                "The backend does not have a checkpoint called \"{model}\" — pick one it has in Settings → Image generation."
            )
        } else {
            format!(
                "The backend does not have a diffusion model called \"{model}\" in models/diffusion_models — Settings → Image generation → Install."
            )
        });
    }
    if family != Family::Sd {
        return resolve_companions(lister, family, model).await.err();
    }
    None
}

// ---- Templates ------------------------------------------------------------------

/// What a workflow samples with when the request names nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sampler {
    pub name: &'static str,
    pub steps: u32,
    pub cfg: f64,
}

const SD_SAMPLER: Sampler = Sampler {
    name: "euler_ancestral",
    steps: 28,
    cfg: 7.0,
};
const MING_SAMPLER: Sampler = Sampler {
    name: "euler",
    steps: 12,
    cfg: 1.0,
};
const QWEN21_SAMPLER: Sampler = Sampler {
    name: "euler",
    steps: 25,
    cfg: 1.0,
};
const QWEN21_TURBO_SAMPLER: Sampler = Sampler {
    name: "euler",
    steps: 8,
    cfg: 1.0,
};
const KLEIN_SAMPLER: Sampler = Sampler {
    name: "euler",
    steps: 4,
    cfg: 1.0,
};
const QWEN_EDIT_SAMPLER: Sampler = Sampler {
    name: "euler",
    steps: 4,
    cfg: 1.0,
};
/// What a custom workflow samples with (`DEFAULT_SAMPLER`).
const CUSTOM_SAMPLER: Sampler = SD_SAMPLER;

/// One workflow and the field map that says where a request's values go
/// (`WorkflowTemplate`), for drawing or editing.
#[derive(Clone, Debug)]
pub struct Template {
    id: String,
    family: Family,
    graph: Value,
    map: Value,
    transparent: bool,
    seamless: bool,
    /// Changes the request's pictures rather than drawing from nothing
    /// (`supports.edit`). Only ever chosen for an edit.
    edit: bool,
    default_sampler: Sampler,
    /// Applied to the prompt when this template serves a transparent request.
    wrap_prompt: Option<fn(&str) -> String>,
}

impl Template {
    pub fn id(&self) -> &str {
        &self.id
    }
    /// A plain drawing graph that can start from a canvas under a noise
    /// mask (`map.inpaint`): it can extend a picture.
    pub fn supports_inpaint(&self) -> bool {
        self.map.get("inpaint").is_some_and(|b| b.is_object())
    }

    /// Put an inpaint's canvas and mask, uploaded as `canvas` and `mask`,
    /// into `graph` built from this template (`applyInpaint`): the canvas,
    /// scaled to the request's size, encoded under a noise mask as the
    /// sampler's latent.
    pub fn apply_inpaint(
        &self,
        graph: &mut Value,
        (canvas, mask): (&str, &str),
        (width, height): (u32, u32),
    ) -> Result<(), String> {
        let binding =
            self.map.get("inpaint").filter(|b| b.is_object()).ok_or(
                "This workflow can't extend a picture — a custom workflow has no inpaint.",
            )?;
        let node = js_str(binding.get("node"));
        let input = js_str(binding.get("input"));
        let vae = binding.get("vae").cloned().unwrap_or(Value::Null);
        let vae_node = js_str(vae.get(0));
        if !has_node(graph, &node) || !has_node(graph, &vae_node) {
            return Err("Workflow has no sampler or VAE for the inpaint.".into());
        }
        let g = graph
            .as_object_mut()
            .ok_or("The workflow is not a graph.")?;
        let mut scaled = |id: &str, image: &str| {
            g.insert(
                format!("{id}_image"),
                json!({ "class_type": "LoadImage", "inputs": { "image": image } }),
            );
            g.insert(
                format!("{id}_scaled"),
                json!({ "class_type": "ImageScale", "inputs": {
                    "image": [format!("{id}_image"), 0], "upscale_method": "lanczos",
                    "width": width, "height": height, "crop": "disabled" } }),
            );
            json!([format!("{id}_scaled"), 0])
        };
        let pixels = scaled("inpaint_canvas", canvas);
        let mask_image = scaled("inpaint_mask", mask);
        g.insert(
            "inpaint_latent".into(),
            json!({ "class_type": "VAEEncode", "inputs": { "pixels": pixels, "vae": vae } }),
        );
        g.insert(
            "inpaint_mask".into(),
            json!({ "class_type": "ImageToMask", "inputs": { "image": mask_image, "channel": "red" } }),
        );
        g.insert(
            "inpaint_noise_mask".into(),
            json!({ "class_type": "SetLatentNoiseMask", "inputs": {
                "samples": ["inpaint_latent", 0], "mask": ["inpaint_mask", 0] } }),
        );
        graph[node.as_str()]["inputs"][input.as_str()] = json!(["inpaint_noise_mask", 0]);
        Ok(())
    }
    pub fn supports_transparent(&self) -> bool {
        self.transparent
    }
    pub fn supports_seamless(&self) -> bool {
        self.seamless
    }
    pub fn supports_edit(&self) -> bool {
        self.edit
    }
    /// What it samples with when a request names nothing (`defaultSampler`).
    pub fn default_sampler(&self) -> SamplerSettings {
        SamplerSettings {
            name: self.default_sampler.name.to_string(),
            steps: self.default_sampler.steps,
            cfg: self.default_sampler.cfg,
        }
    }
    /// How many LoRAs its map has slots for (`map.loras.nodes.length`).
    pub fn lora_slots(&self) -> usize {
        self.map
            .get("loras")
            .filter(|b| truthy(Some(b)))
            .and_then(|b| b.get("nodes"))
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    }
    /// The SaveImage node whose pictures are collected; empty when a custom
    /// map names none (`template_problem` says so).
    pub fn output_node(&self) -> &str {
        self.map["outputNode"].as_str().unwrap_or("")
    }
}

/// One of Ming's documented RGBA phrases (`mingTransparent`). Ming gives alpha
/// only from a transparent start AND this phrase; neither works alone.
pub fn ming_transparent(prompt: &str) -> String {
    format!("RGBA, 4-channel, transparent background. {}", prompt.trim())
}

/// The wrapper from Qwen-Image-2.1's own template (`qwen21Transparent`).
pub fn qwen21_transparent(prompt: &str) -> String {
    format!(
        "This is an RGBA format image with transparency. {} The image has an alpha channel and a transparent background.",
        prompt.trim()
    )
}

/// A slot that takes a value as is.
fn at(node: &str, input: &str) -> Value {
    json!({ "kind": "scalar", "node": node, "input": input })
}

/// A slot that takes the request's width or height times `scale`.
fn at_scaled(node: &str, input: &str, scale: f64) -> Value {
    json!({ "kind": "scalar", "node": node, "input": input, "scale": scale })
}

/// The plain drawing graph's sampler latent and VAE, for an inpaint.
fn inpaint_at(node: &str, vae: (&str, u32)) -> Value {
    json!({ "kind": "inpaint", "node": node, "input": "latent_image", "vae": [vae.0, vae.1] })
}

/// A field map from its entries.
fn field_map(entries: Vec<(&str, Value)>) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// The bindings both SD graphs share (`SD_BINDINGS`).
fn sd_bindings() -> Vec<(&'static str, Value)> {
    vec![
        ("outputNode", json!("9")),
        ("prompt", at("4", "text")),
        ("negativePrompt", at("5", "text")),
        ("seed", at("7", "seed")),
        ("model", at("1", "ckpt_name")),
        ("samplerName", at("7", "sampler_name")),
        ("samplerSteps", at("7", "steps")),
        ("samplerCfg", at("7", "cfg")),
        (
            "loras",
            json!({ "kind": "loraSlots", "nodes": ["2", "3"], "source": "1" }),
        ),
        ("width", at("6", "width")),
        ("height", at("6", "height")),
    ]
}

/// Ming's bindings bar the size (`MING_BINDINGS`). No cfg: BasicGuider is CFG 1.
fn ming_bindings() -> Vec<(&'static str, Value)> {
    vec![
        ("outputNode", json!("9")),
        ("prompt", at("4", "text")),
        ("seed", at("7", "noise_seed")),
        ("model", at("1", "unet_name")),
        ("textEncoder", at("2", "clip_name")),
        ("vae", at("3", "vae_name")),
        ("samplerName", at("8", "sampler_name")),
        ("samplerSteps", at("10", "steps")),
    ]
}

/// Where `ming_t2i_seamless.json` needs the size, axis by axis
/// (`seamlessSize`): the half roll and its cross (20-37), then the quarter
/// roll and its two patches (60-76).
fn seamless_size(width: bool) -> Value {
    let axis = if width { "width" } else { "height" };
    let pos = if width { "x" } else { "y" };
    let (across, along) = if width { ("31", "32") } else { ("32", "31") };
    // Pass two's crops: node, size along this axis, offset along this axis.
    let quarter: [(&str, f64, f64); 4] = if width {
        [
            ("60", 0.75, 0.0),
            ("61", 0.25, 0.75),
            ("62", 0.75, 0.0),
            ("63", 0.25, 0.75),
        ]
    } else {
        [
            ("60", 0.75, 0.0),
            ("61", 0.75, 0.0),
            ("62", 0.25, 0.75),
            ("63", 0.25, 0.75),
        ]
    };
    let mut slots = vec![at("6", axis)];
    // Pass one.
    for n in ["20", "21", "22", "23"] {
        slots.push(at_scaled(n, axis, 0.5));
    }
    let half_offsets = if width {
        ["21", "23", "25", "27"]
    } else {
        ["22", "23", "26", "27"]
    };
    for n in half_offsets {
        slots.push(at_scaled(n, pos, 0.5));
    }
    slots.push(at_scaled("30", axis, 1.0 / 8.0));
    slots.push(at_scaled(across, axis, 1.0 / 32.0));
    slots.push(at_scaled(along, axis, 1.0 / 8.0));
    slots.push(at_scaled(if width { "33" } else { "34" }, pos, 3.0 / 64.0));
    slots.push(at("37", axis));
    // Pass two.
    for (n, size, _) in quarter {
        slots.push(at_scaled(n, axis, size));
    }
    for (n, _, off) in quarter {
        if off > 0.0 {
            slots.push(at_scaled(n, pos, off));
        }
    }
    for n in if width { ["64", "66"] } else { ["64", "65"] } {
        slots.push(at_scaled(n, pos, 0.25));
    }
    slots.push(at_scaled("70", axis, 1.0 / 8.0));
    slots.push(at_scaled("71", axis, 3.0 / 64.0));
    slots.push(at_scaled(
        "72",
        pos,
        if width { 9.0 / 128.0 } else { 1.0 / 128.0 },
    ));
    slots.push(at_scaled(
        "73",
        pos,
        if width { 1.0 / 128.0 } else { 9.0 / 128.0 },
    ));
    slots.push(at("76", axis));
    Value::Array(slots)
}

/// Qwen-Image-2.1's bindings (`QWEN21_BINDINGS`).
fn qwen21_bindings() -> Vec<(&'static str, Value)> {
    vec![
        ("outputNode", json!("9")),
        ("prompt", at("4", "prompt")),
        ("negativePrompt", at("4", "negative_prompt")),
        ("seed", at("7", "seed")),
        ("model", at("1", "unet_name")),
        ("textEncoder", at("2", "clip_name")),
        ("vae", at("3", "vae_name")),
        ("samplerName", at("7", "sampler_name")),
        ("samplerSteps", at("7", "steps")),
        ("samplerCfg", at("7", "cfg")),
        ("width", at("6", "width")),
        ("height", at("6", "height")),
    ]
}

/// Turbo samples on its own schedule (node 11), so no step count
/// (`QWEN21_TURBO_BINDINGS`).
fn qwen21_turbo_bindings() -> Vec<(&'static str, Value)> {
    vec![
        ("outputNode", json!("9")),
        ("prompt", at("4", "prompt")),
        ("negativePrompt", at("4", "negative_prompt")),
        ("seed", at("7", "noise_seed")),
        ("model", at("1", "unet_name")),
        ("textEncoder", at("2", "clip_name")),
        ("vae", at("3", "vae_name")),
        ("samplerName", at("10", "sampler_name")),
        ("samplerCfg", at("7", "cfg")),
        ("width", at("6", "width")),
        ("height", at("6", "height")),
    ]
}

/// FLUX.2 klein 4B, as ComfyUI's own klein workflows run it
/// (`KLEIN_BINDINGS`).
fn klein_bindings() -> Vec<(&'static str, Value)> {
    vec![
        ("outputNode", json!("9")),
        ("prompt", at("4", "text")),
        ("seed", at("7", "noise_seed")),
        ("model", at("1", "unet_name")),
        ("textEncoder", at("2", "clip_name")),
        ("vae", at("3", "vae_name")),
        ("samplerName", at("8", "sampler_name")),
        ("samplerSteps", at("10", "steps")),
        ("samplerCfg", at("11", "cfg")),
    ]
}

/// Qwen-Image-Edit-2511 with its Lightning LoRA (`QWEN_EDIT_BINDINGS`).
fn qwen_edit_bindings() -> Vec<(&'static str, Value)> {
    vec![
        ("outputNode", json!("9")),
        ("prompt", at("4", "prompt")),
        ("negativePrompt", at("5", "prompt")),
        ("seed", at("13", "seed")),
        ("model", at("1", "unet_name")),
        ("textEncoder", at("2", "clip_name")),
        ("vae", at("3", "vae_name")),
        ("lora", at("15", "lora_name")),
        ("samplerName", at("13", "sampler_name")),
        ("samplerSteps", at("13", "steps")),
        ("samplerCfg", at("13", "cfg")),
    ]
}

/// Editing with Qwen-Image-2.1's own text encoder (`editBindings`): the
/// drawing bindings without a size, which is the first picture's at
/// `resolution`, and the pictures on the encoder's `images` slots.
fn qwen21_edit_bindings(base: Vec<(&'static str, Value)>) -> Value {
    let mut kept: Vec<(&'static str, Value)> = base
        .into_iter()
        .filter(|(k, _)| *k != "width" && *k != "height")
        .collect();
    kept.push((
        "editImages",
        json!({ "kind": "editImages", "node": "4", "prefix": "images.image_" }),
    ));
    kept.push(("resolution", at("4", "resolution")));
    field_map(kept)
}

/// `base` with `more` added.
fn with(mut base: Vec<(&'static str, Value)>, more: Vec<(&'static str, Value)>) -> Value {
    base.extend(more);
    field_map(base)
}

/// A bundled graph. The files are this crate's own and a test parses every
/// one, so a bad file fails the suite, never a user.
fn graph(src: &str) -> Value {
    serde_json::from_str(src).expect("a bundled ComfyUI template is JSON (tested)")
}

const TXT2IMG: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/txt2img.json");
const SEAMLESS: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/seamless.json");
const MING: &str = include_str!("../../../../../../src/lib/image/comfyui/templates/ming_t2i.json");
const MING_RGBA: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/ming_t2i_rgba.json");
const MING_SEAMLESS: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/ming_t2i_seamless.json");
const QWEN21: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/qwen21_t2i.json");
const QWEN21_TURBO: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/qwen21_turbo_t2i.json");
const KLEIN: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/flux2_klein_t2i.json");
const QWEN_EDIT_DRAW: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/qwen_edit_2511_t2i.json");
const QWEN21_EDIT: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/qwen21_edit.json");
const QWEN21_TURBO_EDIT: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/qwen21_turbo_edit.json");
const KLEIN_EDIT: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/flux2_klein_edit.json");
const QWEN_EDIT: &str =
    include_str!("../../../../../../src/lib/image/comfyui/templates/qwen_edit_2511_edit.json");

/// Every bundled workflow (`TEMPLATES`): the drawing ones, then the edit ones.
fn bundled() -> &'static [Template] {
    static ALL: OnceLock<Vec<Template>> = OnceLock::new();
    ALL.get_or_init(|| {
        let t = |id: &str,
                 family: Family,
                 src: &str,
                 map: Value,
                 (transparent, seamless): (bool, bool),
                 default_sampler: Sampler,
                 wrap_prompt: Option<fn(&str) -> String>| Template {
            id: id.to_string(),
            family,
            graph: graph(src),
            map,
            transparent,
            seamless,
            edit: false,
            default_sampler,
            wrap_prompt,
        };
        // Neither alpha nor tiling, and sized from the first picture.
        let e = |id: &str, family: Family, src: &str, map: Value, default_sampler: Sampler| {
            Template {
                edit: true,
                ..t(id, family, src, map, (false, false), default_sampler, None)
            }
        };
        vec![
            t(
                "txt2img",
                Family::Sd,
                TXT2IMG,
                // The checkpoint carries the VAE, as its third output.
                with(sd_bindings(), vec![("inpaint", inpaint_at("7", ("1", 2)))]),
                (false, false),
                SD_SAMPLER,
                None,
            ),
            t(
                "seamless",
                Family::Sd,
                SEAMLESS,
                field_map(sd_bindings()),
                (false, true),
                SD_SAMPLER,
                None,
            ),
            t(
                "ming_t2i",
                Family::Ming,
                MING,
                with(
                    ming_bindings(),
                    vec![
                        ("width", at("6", "width")),
                        ("height", at("6", "height")),
                        ("inpaint", inpaint_at("12", ("3", 0))),
                    ],
                ),
                (false, false),
                MING_SAMPLER,
                None,
            ),
            t(
                "ming_t2i_seamless",
                Family::Ming,
                MING_SEAMLESS,
                with(
                    ming_bindings(),
                    vec![
                        ("width", seamless_size(true)),
                        ("height", seamless_size(false)),
                    ],
                ),
                (false, true),
                MING_SAMPLER,
                None,
            ),
            t(
                "ming_t2i_rgba",
                Family::Ming,
                MING_RGBA,
                with(
                    ming_bindings(),
                    vec![
                        ("width", json!([at("14", "width"), at("15", "width")])),
                        ("height", json!([at("14", "height"), at("15", "height")])),
                    ],
                ),
                (true, false),
                MING_SAMPLER,
                Some(ming_transparent),
            ),
            t(
                "qwen21_t2i",
                Family::Qwen21,
                QWEN21,
                with(
                    qwen21_bindings(),
                    vec![("inpaint", inpaint_at("7", ("3", 0)))],
                ),
                (false, false),
                QWEN21_SAMPLER,
                None,
            ),
            // The same graph: Qwen turns alpha on with words, not with the graph.
            t(
                "qwen21_t2i_rgba",
                Family::Qwen21,
                QWEN21,
                field_map(qwen21_bindings()),
                (true, false),
                QWEN21_SAMPLER,
                Some(qwen21_transparent),
            ),
            t(
                "qwen21_turbo_t2i",
                Family::Qwen21Turbo,
                QWEN21_TURBO,
                with(
                    qwen21_turbo_bindings(),
                    vec![("inpaint", inpaint_at("7", ("3", 0)))],
                ),
                (false, false),
                QWEN21_TURBO_SAMPLER,
                None,
            ),
            t(
                "qwen21_turbo_t2i_rgba",
                Family::Qwen21Turbo,
                QWEN21_TURBO,
                field_map(qwen21_turbo_bindings()),
                (true, false),
                QWEN21_TURBO_SAMPLER,
                Some(qwen21_transparent),
            ),
            t(
                "flux2_klein_t2i",
                Family::Flux2Klein,
                KLEIN,
                with(
                    klein_bindings(),
                    vec![
                        ("width", json!([at("6", "width"), at("10", "width")])),
                        ("height", json!([at("6", "height"), at("10", "height")])),
                        ("inpaint", inpaint_at("12", ("3", 0))),
                    ],
                ),
                (false, false),
                KLEIN_SAMPLER,
                None,
            ),
            t(
                "qwen_edit_2511_t2i",
                Family::QwenEdit2511,
                QWEN_EDIT_DRAW,
                with(
                    qwen_edit_bindings(),
                    vec![
                        ("width", at("12", "width")),
                        ("height", at("12", "height")),
                        ("inpaint", inpaint_at("13", ("3", 0))),
                    ],
                ),
                (false, false),
                QWEN_EDIT_SAMPLER,
                None,
            ),
            e(
                "qwen21_edit",
                Family::Qwen21,
                QWEN21_EDIT,
                qwen21_edit_bindings(qwen21_bindings()),
                QWEN21_SAMPLER,
            ),
            e(
                "qwen21_turbo_edit",
                Family::Qwen21Turbo,
                QWEN21_TURBO_EDIT,
                qwen21_edit_bindings(qwen21_turbo_bindings()),
                QWEN21_TURBO_SAMPLER,
            ),
            e(
                "flux2_klein_edit",
                Family::Flux2Klein,
                KLEIN_EDIT,
                with(
                    klein_bindings(),
                    vec![(
                        "referenceLatents",
                        json!({ "kind": "referenceLatents", "guider": "11", "vae": "3", "size": "14" }),
                    )],
                ),
                KLEIN_SAMPLER,
            ),
            // The first picture goes through `FluxKontextImageScale`, which sizes it.
            e(
                "qwen_edit_2511_edit",
                Family::QwenEdit2511,
                QWEN_EDIT,
                with(
                    qwen_edit_bindings(),
                    vec![(
                        "editImages",
                        json!({ "kind": "editImages", "node": ["4", "5"], "prefix": "image", "firstThrough": "6" }),
                    )],
                ),
                QWEN_EDIT_SAMPLER,
            ),
        ]
    })
}

/// The bundled templates for `family` (`templatesFor`), edit ones included.
pub fn templates_for(family: Family) -> Vec<Template> {
    bundled()
        .iter()
        .filter(|t| t.family == family)
        .cloned()
        .collect()
}

/// A user's workflow and field map, already parsed, as `customTemplate`
/// builds it: it never claims transparency and is trusted about its own
/// tiling. Err when either is not a JSON object. `_source`, the workflow's
/// path, is the window's provenance note; nothing here reads it.
pub fn custom_template(
    family: Family,
    graph: Value,
    map: Value,
    _source: &str,
) -> Result<Template, String> {
    for (what, value) in [("workflow", &graph), ("field map", &map)] {
        if !value.is_object() {
            return Err(format!(
                "Could not read the custom workflow — the {what} is not a JSON object."
            ));
        }
    }
    Ok(Template {
        id: "custom".to_string(),
        family,
        graph,
        map,
        transparent: false,
        seamless: true,
        // The window's custom template leaves `supports.edit` unset.
        edit: false,
        default_sampler: CUSTOM_SAMPLER,
        wrap_prompt: None,
    })
}

/// The template for a drawing (`selectTemplate`, then `templateFor`'s
/// fallback to the first). Exact first; then keep transparency and drop
/// seamless; then opaque. Never an edit workflow: an edit and a drawing
/// never stand in for each other.
pub fn select_template(
    templates: &[Template],
    transparent: bool,
    seamless: bool,
) -> Option<&Template> {
    let drawing = || templates.iter().filter(|x| !x.edit);
    let find = |t: bool, s: bool| drawing().find(|x| x.transparent == t && x.seamless == s);
    find(transparent, seamless)
        .or_else(|| find(transparent, false))
        .or_else(|| find(false, seamless))
        .or_else(|| find(false, false))
        .or_else(|| drawing().next())
}

/// The template for an edit (`selectTemplate` with `edit`): the family's
/// first edit workflow, or none when it has none.
pub fn select_edit_template(templates: &[Template]) -> Option<&Template> {
    templates.iter().find(|t| t.edit)
}

/// Pictures one edit combines, by family (`MAX_EDIT_IMAGES`): Qwen-Image-2.1's
/// encoder takes up to 16, and three is where it still keeps them apart;
/// klein is made for four. One for a family the window has no number for.
pub fn max_edit_images(family: Family) -> u32 {
    match family {
        Family::Qwen21 | Family::Qwen21Turbo | Family::QwenEdit2511 => 3,
        Family::Flux2Klein => 4,
        Family::Sd | Family::Ming => 1,
    }
}

/// Whether the server can run `family`'s edit workflow (`serverEdits`).
/// Qwen-Image-2.1: ComfyUI added its encoder's `images` input (and `vae`)
/// after the node itself, so an older build draws with it but can't edit.
/// klein: `ReferenceLatent`. 2511: its encoder. A server that won't say
/// can't. Asked on every edit, where the window remembers it per server.
pub async fn server_edits(lister: &dyn ComfyLister, family: Family) -> bool {
    let class = match family {
        Family::Flux2Klein => "ReferenceLatent",
        Family::QwenEdit2511 => "TextEncodeQwenImageEditPlus",
        Family::Qwen21 | Family::Qwen21Turbo => "TextEncodeQwenImage21",
        Family::Sd | Family::Ming => return false,
    };
    let Ok(info) = lister.get(&format!("/object_info/{class}")).await else {
        return false;
    };
    let Some(node) = info.get(class).filter(|n| n.is_object()) else {
        return false;
    };
    if class != "TextEncodeQwenImage21" {
        return true;
    }
    let has = |input: &str| {
        ["required", "optional"]
            .iter()
            .any(|group| node["input"][*group].get(input).is_some())
    };
    has("images") && has("vae")
}

/// Whether `template` needs companion files: a DiT family whose map binds a
/// text encoder or a VAE.
pub fn needs_companions(template: &Template) -> bool {
    template.family != Family::Sd
        && (truthy(template.map.get("textEncoder")) || truthy(template.map.get("vae")))
}

// ---- Field maps -------------------------------------------------------------------

/// A value as JavaScript writes it into a string, which is how the window
/// turns a binding's node into a graph key and into its messages.
fn js_str(v: Option<&Value>) -> String {
    match v {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|x| match x {
                Value::Null => String::new(),
                x => js_str(Some(x)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
    }
}

/// JavaScript's truthiness, for "is this binding set".
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// A number as JavaScript would write it to JSON: whole numbers without `.0`.
fn num(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9_007_199_254_740_992.0 {
        Value::from(x as i64)
    } else {
        Value::from(x)
    }
}

/// `Math.round`: halves go up.
fn js_round(x: f64) -> f64 {
    let floor = x.floor();
    if x - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

fn has_node(graph: &Value, node: &str) -> bool {
    graph.as_object().is_some_and(|g| g.contains_key(node))
}

fn has_input(graph: &Value, node: &str, input: &str) -> bool {
    graph[node]["inputs"]
        .as_object()
        .is_some_and(|inputs| inputs.contains_key(input))
}

/// The order the window's field map declares its keys in. A user's map is
/// checked in this order, then its other keys alphabetically.
const KEY_ORDER: [&str; 18] = [
    "outputNode",
    "prompt",
    "negativePrompt",
    "seed",
    "width",
    "height",
    "model",
    "textEncoder",
    "vae",
    "lora",
    "samplerName",
    "samplerSteps",
    "samplerCfg",
    "loras",
    "editImages",
    "referenceLatents",
    "inpaint",
    "resolution",
];

/// Every problem with a map against a graph, as sentences (`validateFieldMap`).
pub fn validate_field_map(graph: &Value, map: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    let check_slot =
        |problems: &mut Vec<String>, label: &str, node: Option<&Value>, input: Option<&Value>| {
            let node = js_str(node);
            if !has_node(graph, &node) {
                problems.push(format!(
                    "{label} binds node \"{node}\", which the workflow does not contain."
                ));
                return;
            }
            let input = js_str(input);
            if !has_input(graph, &node, &input) {
                problems.push(format!(
                    "{label} binds input \"{input}\" of node \"{node}\", which does not exist."
                ));
            }
        };

    let output = js_str(map.get("outputNode"));
    if !has_node(graph, &output) {
        problems.push(format!(
            "The output node \"{output}\" is not in the workflow."
        ));
    }
    let empty = Map::new();
    let entries = map.as_object().unwrap_or(&empty);
    let ordered = KEY_ORDER
        .iter()
        .filter_map(|k| entries.get_key_value(*k))
        .chain(
            entries
                .iter()
                .filter(|(k, _)| !KEY_ORDER.contains(&k.as_str())),
        );
    for (label, binding) in ordered {
        if label == "outputNode" || !truthy(Some(binding)) {
            continue;
        }
        match binding {
            Value::Array(slots) => {
                if slots.is_empty() {
                    problems.push(format!("{label} binds no slots; omit it instead."));
                }
                for (i, b) in slots.iter().enumerate() {
                    check_slot(
                        &mut problems,
                        &format!("{label} [{i}]"),
                        b.get("node"),
                        b.get("input"),
                    );
                }
            }
            Value::Object(b) => match b.get("kind").and_then(Value::as_str) {
                Some("inpaint") => {
                    check_slot(&mut problems, label, b.get("node"), b.get("input"));
                    let vae = js_str(b.get("vae").and_then(|v| v.get(0)));
                    if !has_node(graph, &vae) {
                        problems.push(format!(
                            "{label} binds node \"{vae}\", which the workflow does not contain."
                        ));
                    }
                }
                Some(kind @ ("referenceLatents" | "editImages")) => {
                    // Their nodes are made per request; the nodes they join must be there.
                    let joined: Vec<Option<&Value>> = if kind == "referenceLatents" {
                        ["guider", "vae", "size"]
                            .iter()
                            .map(|k| b.get(*k))
                            .collect()
                    } else {
                        let mut all = flat(b.get("node"));
                        all.extend(flat(b.get("firstThrough").filter(|v| !v.is_null())));
                        all.into_iter().map(Some).collect()
                    };
                    for node in joined.into_iter().map(js_str) {
                        if !has_node(graph, &node) {
                            problems.push(format!(
                                "{label} binds node \"{node}\", which the workflow does not contain."
                            ));
                        }
                    }
                }
                Some("loraSlots") => {
                    let nodes = b
                        .get("nodes")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if nodes.is_empty() {
                        problems.push(
                            "The LoRA binding declares no slots; omit it instead.".to_string(),
                        );
                    }
                    let input = json!("lora_name");
                    for (i, n) in nodes.iter().enumerate() {
                        check_slot(
                            &mut problems,
                            &format!("LoRA slot {i}"),
                            Some(n),
                            Some(&input),
                        );
                    }
                }
                _ => check_slot(&mut problems, label, b.get("node"), b.get("input")),
            },
            _ => {}
        }
    }
    problems
}

/// `[v].flat()`: an array's items, or the value itself; nothing for absent.
fn flat(v: Option<&Value>) -> Vec<&Value> {
    match v {
        None => Vec::new(),
        Some(Value::Array(items)) => items.iter().collect(),
        Some(one) => vec![one],
    }
}

/// `validateFieldMap`'s first problem with a template, or None. The window
/// shows it as `Workflow "<id>": <problem>`.
pub fn template_problem(t: &Template) -> Option<String> {
    validate_field_map(&t.graph, &t.map).into_iter().next()
}

/// Write `value` into every slot of `binding` (`setScalar`).
fn set_scalar(graph: &mut Value, binding: &Value, value: &Value) -> Result<(), String> {
    for b in flat(Some(binding)) {
        let node = js_str(b.get("node"));
        let input = js_str(b.get("input"));
        if !has_node(graph, &node) || !has_input(graph, &node, &input) {
            return Err(format!(
                "Workflow has no input \"{input}\" on node \"{node}\"."
            ));
        }
        let landed = match (b.get("scale"), value.as_f64()) {
            (Some(scale), Some(x)) => {
                let scale = match scale {
                    Value::Null => 0.0,
                    s => s.as_f64().unwrap_or(f64::NAN),
                };
                num(js_round(x * scale))
            }
            _ => value.clone(),
        };
        if let Some(inputs) = graph[node.as_str()]["inputs"].as_object_mut() {
            inputs.insert(input, landed);
        }
    }
    Ok(())
}

/// Replace every link to `from` with one to `to`, keeping the output index
/// (`relink`).
fn relink(graph: &mut Value, from: &Value, to: &Value) {
    let Some(nodes) = graph.as_object_mut() else {
        return;
    };
    for node in nodes.values_mut() {
        let Some(inputs) = node.get_mut("inputs").and_then(Value::as_object_mut) else {
            continue;
        };
        for value in inputs.values_mut() {
            if let Value::Array(link) = value {
                if link.len() == 2 && link[0] == *from {
                    link[0] = to.clone();
                }
            }
        }
    }
}

/// Fill the first LoRA slots with `wanted`, then remove the slots left over
/// and splice the chain back to the last one used, or to its source when
/// none is (`applyLoraChain`). A loader left with an empty name is refused
/// by the server, so an unused one goes.
fn apply_lora_chain(graph: &mut Value, binding: &Value, wanted: &[LoraRef]) -> Result<(), String> {
    let nodes = binding
        .get("nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for node in &nodes {
        let key = js_str(Some(node));
        if !has_node(graph, &key) {
            return Err(format!("Workflow has no LoRA node \"{key}\"."));
        }
    }
    let source = binding.get("source").cloned().unwrap_or(Value::Null);
    let source_key = js_str(binding.get("source"));
    if !has_node(graph, &source_key) {
        return Err(format!(
            "Workflow has no node \"{source_key}\" to feed the LoRA chain."
        ));
    }
    let used = wanted.len().min(nodes.len());
    for (node, lora) in nodes.iter().zip(wanted) {
        if let Some(inputs) = graph[js_str(Some(node)).as_str()]["inputs"].as_object_mut() {
            inputs.insert("lora_name".to_string(), Value::from(lora.name.as_str()));
            inputs.insert("strength_model".to_string(), num(lora.strength));
            inputs.insert("strength_clip".to_string(), num(lora.strength));
        }
    }
    let unused = &nodes[used..];
    if unused.is_empty() {
        return Ok(());
    }
    // Everything downstream took the chain's last node; now it takes the last
    // one kept, or the source when the whole chain goes.
    let old_tail = &nodes[nodes.len() - 1];
    let new_tail = if used > 0 { &nodes[used - 1] } else { &source };
    if old_tail != new_tail {
        relink(graph, old_tail, new_tail);
    }
    if let Some(all) = graph.as_object_mut() {
        for node in unused {
            all.remove(&js_str(Some(node)));
        }
    }
    Ok(())
}

/// What one drawing or edit asks for.
pub struct Draw<'a> {
    pub prompt: &'a str,
    /// Empty leaves the workflow's own, as a request without one does.
    pub negative_prompt: &'a str,
    pub seed: u64,
    pub width: u32,
    pub height: u32,
    pub transparent: bool,
    /// An edit's pictures, as `LoadImage` names them once uploaded; empty
    /// for a drawing.
    pub pictures: &'a [String],
}

/// What a job may choose beyond [`Draw`]: the sampler (`None` for the
/// template's own) and the LoRAs, which fill the template's slots in order.
#[derive(Clone, Copy, Debug, Default)]
pub struct Choice<'a> {
    pub sampler: Option<&'a SamplerSettings>,
    pub loras: &'a [LoraRef],
}

/// The filled graph for one drawing (`prepare` + `applyFieldMap`): the prompt
/// wrapped when the template makes alpha with words, the template's own
/// sampler, no LoRAs, the companion files, and `prefix` as the output node's
/// `filename_prefix`. The template's graph is not changed.
#[cfg(test)]
pub fn build_graph(
    template: &Template,
    draw: &Draw,
    model: &str,
    companions: Option<&Companions>,
    prefix: &str,
) -> Result<Value, String> {
    build_graph_with(template, draw, model, companions, prefix, Choice::default())
}

/// [`build_graph`] with a job's sampler and LoRAs.
pub fn build_graph_with(
    template: &Template,
    draw: &Draw,
    model: &str,
    companions: Option<&Companions>,
    prefix: &str,
    choice: Choice,
) -> Result<Value, String> {
    let map = &template.map;
    let mut out = template.graph.clone();
    let prompt = match template.wrap_prompt {
        Some(wrap) if draw.transparent && template.transparent => wrap(draw.prompt),
        _ => draw.prompt.to_string(),
    };
    let sampler = choice
        .sampler
        .cloned()
        .unwrap_or_else(|| template.default_sampler());
    let area = f64::from(draw.width) * f64::from(draw.height);
    let resolution = (js_round(area.sqrt() / 32.0) * 32.0).max(32.0);
    let companion = |pick: fn(&Companions) -> Option<&String>| {
        companions.and_then(pick).map(|s| Value::from(s.as_str()))
    };
    let scalars: [(&str, Option<Value>); 13] = [
        ("prompt", Some(Value::from(prompt))),
        (
            "negativePrompt",
            (!draw.negative_prompt.is_empty()).then(|| Value::from(draw.negative_prompt)),
        ),
        ("seed", Some(Value::from(draw.seed))),
        ("width", Some(Value::from(draw.width))),
        ("height", Some(Value::from(draw.height))),
        ("model", Some(Value::from(model))),
        ("textEncoder", companion(|c| Some(&c.text_encoder))),
        ("vae", companion(|c| Some(&c.vae))),
        ("lora", companion(|c| c.lora.as_ref())),
        ("samplerName", Some(Value::from(sampler.name.as_str()))),
        ("samplerSteps", Some(Value::from(sampler.steps))),
        ("samplerCfg", Some(num(sampler.cfg))),
        ("resolution", Some(num(resolution))),
    ];
    for (key, value) in scalars {
        // An absent value leaves the template's own default in place; an
        // absent binding means this template does not take it at all.
        if let (Some(binding), Some(value)) = (map.get(key).filter(|b| truthy(Some(b))), value) {
            set_scalar(&mut out, binding, &value)?;
        }
    }

    if let Some(loras) = map.get("loras").filter(|b| truthy(Some(b))) {
        apply_lora_chain(&mut out, loras, choice.loras)?;
    }
    // `applyPictures`: a map that wants pictures can't run without them.
    if let Some(edit) = map.get("editImages").filter(|b| truthy(Some(b))) {
        apply_edit_images(&mut out, edit, draw.pictures)?;
    }
    if let Some(refs) = map.get("referenceLatents").filter(|b| truthy(Some(b))) {
        apply_reference_latents(&mut out, refs, draw)?;
    }

    // Unique per request, so two runs can't be confused in /history.
    let output = js_str(map.get("outputNode"));
    if let Some(inputs) = out
        .get_mut(output.as_str())
        .and_then(|save| save.get_mut("inputs"))
        .and_then(Value::as_object_mut)
    {
        inputs.insert("filename_prefix".to_string(), Value::from(prefix));
    }
    Ok(out)
}

/// Each picture in a `LoadImage` of its own, wired to the binding's nodes'
/// `<prefix>1`, `<prefix>2`, …; the first through `firstThrough` when the map
/// names one (`applyEditImages`).
fn apply_edit_images(graph: &mut Value, binding: &Value, names: &[String]) -> Result<(), String> {
    let nodes: Vec<String> = flat(binding.get("node"))
        .into_iter()
        .map(|n| js_str(Some(n)))
        .collect();
    let through = binding
        .get("firstThrough")
        .filter(|v| !v.is_null())
        .map(|v| js_str(Some(v)));
    for node in nodes.iter().chain(through.iter()) {
        if !has_node(graph, node) {
            return Err(format!(
                "Workflow has no node \"{node}\" for the edit's pictures."
            ));
        }
    }
    if names.is_empty() {
        return Err("An edit workflow needs at least one picture.".to_string());
    }
    let prefix = js_str(binding.get("prefix"));
    for (i, name) in names.iter().enumerate() {
        let id = format!("edit_image_{}", i + 1);
        graph[id.as_str()] = json!({ "class_type": "LoadImage", "inputs": { "image": name } });
        let mut source = json!([id, 0]);
        if let (0, Some(through)) = (i, &through) {
            graph[through.as_str()]["inputs"]["image"] = source;
            source = json!([through, 0]);
        }
        for node in &nodes {
            graph[node.as_str()]["inputs"][format!("{prefix}{}", i + 1)] = source.clone();
        }
    }
    Ok(())
}

/// Each picture loaded, scaled to the request's area, VAE-encoded and chained
/// through a `ReferenceLatent` onto both of the guider's conditionings; the
/// size node reads the first as scaled (`applyReferenceLatents`).
fn apply_reference_latents(graph: &mut Value, binding: &Value, draw: &Draw) -> Result<(), String> {
    let [guider, vae, size] = ["guider", "vae", "size"].map(|k| js_str(binding.get(k)));
    for node in [&guider, &vae, &size] {
        if !has_node(graph, node) {
            return Err(format!("Workflow has no node \"{node}\" for the edit."));
        }
    }
    if draw.pictures.is_empty() {
        return Err("An edit workflow needs at least one picture.".to_string());
    }
    let area = f64::from(draw.width) * f64::from(draw.height);
    let megapixels = (js_round(area / 1_048_576.0 / 0.01) * 0.01).max(0.01);
    // `Number(megapixels.toFixed(2))`.
    let megapixels = num(js_round(megapixels * 100.0) / 100.0);
    let mut positive = graph[guider.as_str()]["inputs"]["positive"].clone();
    let mut negative = graph[guider.as_str()]["inputs"]["negative"].clone();
    for (i, name) in draw.pictures.iter().enumerate() {
        let n = i + 1;
        let (image, scale, latent) = (
            format!("edit_image_{n}"),
            format!("edit_scale_{n}"),
            format!("edit_latent_{n}"),
        );
        let nodes = [
            (
                image.clone(),
                json!({ "class_type": "LoadImage", "inputs": { "image": name } }),
            ),
            (
                scale.clone(),
                json!({ "class_type": "ImageScaleToTotalPixels", "inputs": {
                    "image": [image, 0],
                    "upscale_method": "nearest-exact",
                    "megapixels": megapixels,
                    "resolution_steps": 1
                } }),
            ),
            (
                latent.clone(),
                json!({ "class_type": "VAEEncode", "inputs": {
                    "pixels": [scale, 0],
                    "vae": [vae, 0]
                } }),
            ),
            (
                format!("edit_positive_{n}"),
                json!({ "class_type": "ReferenceLatent", "inputs": {
                    "conditioning": positive,
                    "latent": [latent, 0]
                } }),
            ),
            (
                format!("edit_negative_{n}"),
                json!({ "class_type": "ReferenceLatent", "inputs": {
                    "conditioning": negative,
                    "latent": [latent, 0]
                } }),
            ),
        ];
        for (id, node) in nodes {
            graph[id.as_str()] = node;
        }
        positive = json!([format!("edit_positive_{n}"), 0]);
        negative = json!([format!("edit_negative_{n}"), 0]);
    }
    graph[guider.as_str()]["inputs"]["positive"] = positive;
    graph[guider.as_str()]["inputs"]["negative"] = negative;
    graph[size.as_str()]["inputs"]["image"] = json!(["edit_scale_1", 0]);
    Ok(())
}

// ---- ComfyUI's answers --------------------------------------------------------------

/// A refused call in words (`rejectionMessage`): the first node error of a
/// validation report, else ComfyUI's own summary, else the bare refusal. The
/// status does not change the words, as in the window.
pub fn rejection_message(path: &str, _status: u16, body: &str) -> String {
    let base = format!("The image backend refused {path}");
    let Ok(json) = serde_json::from_str::<Value>(body) else {
        return format!("{base}.");
    };
    let node = json
        .get("node_errors")
        .and_then(Value::as_object)
        .and_then(|errors| {
            object_values(errors).into_iter().find(|n| {
                n.get("errors")
                    .and_then(Value::as_array)
                    .is_some_and(|e| !e.is_empty())
            })
        });
    if let Some(first) = node
        .and_then(|n| n["errors"].get(0))
        .filter(|f| truthy(Some(f)))
    {
        let what = ["details", "message", "type"]
            .iter()
            .map(|k| first.get(*k))
            .find(|v| truthy(*v))
            .flatten();
        let what = match what {
            None => String::new(),
            Some(Value::String(s)) => s.chars().take(200).collect(),
            // Not text: the window's `slice` throws, and it says only the refusal.
            Some(_) => return format!("{base}."),
        };
        let missing = if first.get("type").and_then(Value::as_str) == Some("value_not_in_list") {
            " — a file the workflow needs is not on the server (Settings → Image generation)"
        } else {
            ""
        };
        let class = match node.and_then(|n| n.get("class_type")) {
            None | Some(Value::Null) => "a node".to_string(),
            Some(v) => js_str(Some(v)),
        };
        return format!("{base}: {class} — {what}{missing}.");
    }
    if let Some(message) = json
        .get("error")
        .and_then(|e| e.get("message"))
        .filter(|m| truthy(Some(m)))
    {
        return format!("{base}: {}.", js_str(Some(message)));
    }
    format!("{base}.")
}

/// An object's values in JavaScript's order: integer keys ascending first.
fn object_values(map: &Map<String, Value>) -> Vec<&Value> {
    let index = |k: &str| {
        (k == "0" || !k.starts_with('0'))
            .then(|| k.parse::<u32>().ok())
            .flatten()
    };
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort_by_key(|k| (index(k).is_none(), index(k)));
    keys.into_iter().map(|k| &map[k]).collect()
}

/// One file a finished prompt saved (`HistoryImage`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputImage {
    pub filename: String,
    pub subfolder: String,
    /// ComfyUI's `type`: `output`, `temp` or `input`.
    pub kind: String,
}

/// Longest exception message carried into an error; some run to pages.
const MAX_EXCEPTION_CHARS: usize = 300;

/// The failing node's own error when the prompt failed (`throwIfFailed`).
pub fn run_failure(run: &Value) -> Option<String> {
    if run["status"]["status_str"] != "error" {
        return None;
    }
    let messages = run["status"]["messages"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let kind_is = |m: &Value, kind: &str| m.get(0).and_then(Value::as_str) == Some(kind);
    if messages.iter().any(|m| kind_is(m, "execution_interrupted")) {
        return Some("ComfyUI stopped the job before it finished.".to_string());
    }
    let detail = messages
        .iter()
        .find(|m| kind_is(m, "execution_error") && (m[1].is_object() || m[1].is_array()))
        .map(|m| m[1].clone())
        .unwrap_or(Value::Null);
    let text = |k: &str| {
        detail
            .get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let node = match (text("node_type"), text("node_id")) {
        (Some(class), _) => class.to_string(),
        (None, Some(id)) => format!("Node {id}"),
        (None, None) => "The workflow".to_string(),
    };
    let raw = detail
        .get("exception_message")
        .and_then(Value::as_str)
        .unwrap_or("");
    // The first line; a traceback follows it.
    let first = raw.trim().split('\n').next().unwrap_or("").trim();
    let message = if first.chars().count() > MAX_EXCEPTION_CHARS {
        let cut: String = first.chars().take(MAX_EXCEPTION_CHARS).collect();
        format!("{}…", cut.trim_end())
    } else {
        first.to_string()
    };
    let what = if message.is_empty() {
        format!("{node} failed on the ComfyUI server.")
    } else {
        format!("{node} failed: {message}")
    };
    Some(if raw.to_lowercase().contains("out of memory") {
        format!("{what} The GPU ran out of memory: a smaller size or a shorter clip needs less.")
    } else {
        what
    })
}

/// A `/history/<prompt_id>` answer (`history`): the output node's pictures
/// once the prompt is done, None while it is not, Err in the window's words
/// when it failed or the node saved no pictures.
pub fn read_history(
    history: &Value,
    prompt_id: &str,
    output_node: &str,
) -> Result<Option<Vec<OutputImage>>, String> {
    let run = &history[prompt_id];
    if let Some(failure) = run_failure(run) {
        return Err(failure);
    }
    let outputs = &run["outputs"];
    if !truthy(Some(outputs)) {
        return Ok(None);
    }
    let images = &outputs[output_node]["images"];
    if !truthy(Some(images)) {
        return Err(format!(
            "The workflow finished but node \"{output_node}\" produced no images — is it the SaveImage node?"
        ));
    }
    let field = |img: &Value, k: &str, default: &str| {
        img.get(k)
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_string()
    };
    Ok(Some(
        images
            .as_array()
            .map(|all| {
                all.iter()
                    .filter(|img| img.is_object())
                    .map(|img| OutputImage {
                        filename: field(img, "filename", ""),
                        subfolder: field(img, "subfolder", ""),
                        kind: field(img, "type", "output"),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    // ---- Names ----

    #[test]
    fn family_from_the_filenames_the_models_ship_under() {
        let cases = [
            (
                "ming_image_0.1_design_int8_convrot.safetensors",
                Family::Ming,
            ),
            ("Ming-Image-0.1-Design-Q4.gguf", Family::Ming),
            ("qwen_image_2.1_int8_convrot.safetensors", Family::Qwen21),
            ("Qwen-Image-2.1-Q4_K_M.gguf", Family::Qwen21),
            (
                "qwen_image_2.1_turbo_int8_convrot.safetensors",
                Family::Qwen21Turbo,
            ),
            ("qwen-image-2.1-turbo-Q4_K_M.gguf", Family::Qwen21Turbo),
            ("flux-2-klein-4b-fp8.safetensors", Family::Flux2Klein),
            ("flux-2-klein-4b.safetensors", Family::Flux2Klein),
            (
                "qwen_image_edit_2511_int8_convrot.safetensors",
                Family::QwenEdit2511,
            ),
            ("Qwen-Image-Edit-2511-Q4_K_M.gguf", Family::QwenEdit2511),
            // klein base and 9B: other steps, and 9B is non-commercial.
            ("flux-2-klein-base-4b.safetensors", Family::Sd),
            ("flux-2-klein-9b-fp8.safetensors", Family::Sd),
            // Anything else is an SD checkpoint.
            ("sd_xl_base_1.0.safetensors", Family::Sd),
            ("", Family::Sd),
            // The earlier Qwen-Image is not 2.1.
            ("qwen_image_2512_fp8.safetensors", Family::Sd),
        ];
        for (name, family) in cases {
            assert_eq!(family_of(name), family, "{name}");
        }
    }

    #[test]
    fn only_qwen_image_2_1_is_non_commercial() {
        assert!(Family::Qwen21.non_commercial());
        assert!(Family::Qwen21Turbo.non_commercial());
        for f in [
            Family::Sd,
            Family::Ming,
            Family::Flux2Klein,
            Family::QwenEdit2511,
        ] {
            assert!(!f.non_commercial(), "{f:?}");
        }
    }

    #[test]
    fn patterns_anchor_and_escape_as_the_window_s_do() {
        assert!(matches(
            "^qwen_3_4b\\.safetensors$",
            "Qwen_3_4B.safetensors"
        ));
        assert!(!matches(
            "^qwen_3_4b\\.safetensors$",
            "qwen_3_4b.safetensors.bak"
        ));
        assert!(!matches(
            "^qwen_3_4b\\.safetensors$",
            "qwen_3_4bxsafetensors"
        ));
        assert!(!matches("^qwen_3_4b", "my_qwen_3_4b.safetensors"));
        assert!(matches("qwen_3_4b", "my_qwen_3_4b.safetensors"));
        assert!(matches(
            "^qwen_image_2[._]1.*vae",
            "qwen_image_2_1_vae.safetensors"
        ));
        assert!(!matches(
            "^qwen_image_2[._]1.*vae",
            "qwen_image_21_vae.safetensors"
        ));
        assert!(matches("^flux2[_-]?vae", "flux2vae.safetensors"));
        assert!(matches("^flux2[_-]?vae", "flux2-vae.safetensors"));
    }

    fn names(all: &[&str]) -> Vec<String> {
        all.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn pick_companion_by_preference_skipping_lookalikes() {
        let encoders = names(&[
            "clip_l.safetensors",
            "ming_image_0.1_ling_mini_2.0_bf16.safetensors",
            "ming_image_0.1_ling_mini_2.0_int8_convrot.safetensors",
            "ming_image_0.1_ling_mini_2.0_layer_int8_convrot.safetensors",
            "ming_image_0.1_ling_mini_2.0_w4a8.safetensors",
        ]);
        assert_eq!(
            pick_companion(&encoders, &["^ming_image.*ling.*w4a8", "^ming_image.*ling"]).as_deref(),
            Some("ming_image_0.1_ling_mini_2.0_w4a8.safetensors")
        );
        let no_w4: Vec<String> = encoders
            .iter()
            .filter(|e| !e.contains("w4a8"))
            .cloned()
            .collect();
        assert_eq!(
            pick_companion(
                &no_w4,
                &["^ming_image.*ling.*w4a8", "^ming_image.*ling.*int8"]
            )
            .as_deref(),
            Some("ming_image_0.1_ling_mini_2.0_int8_convrot.safetensors")
        );
        // Same prefix, different model.
        assert_eq!(
            pick_companion(
                &names(&["ming_image_0.1_ling_mini_2.0_layer_int8_convrot.safetensors"]),
                &["^ming_image"]
            ),
            None
        );
        assert_eq!(
            pick_companion(
                &names(&[
                    "qwen3vl_8b_pe_t2i.safetensors",
                    "qwen3vl_8b_int8.safetensors"
                ]),
                &["^qwen3vl_8b"]
            )
            .as_deref(),
            Some("qwen3vl_8b_int8.safetensors")
        );
        assert_eq!(
            pick_companion(&names(&["clip_l.safetensors"]), &["^ming"]),
            None
        );
    }

    #[test]
    fn ming_release_from_every_name_the_files_ship_under() {
        let v = |n: &str| ming_version(n);
        assert_eq!(
            v("ming_image_0.2_design_int8_convrot.safetensors").as_deref(),
            Some("0.2")
        );
        assert_eq!(
            v("ming_image_0.2_ling_mini_2.0_w4a8.safetensors").as_deref(),
            Some("0.2")
        );
        assert_eq!(
            v("ming/ming_image_0.1_design_bf16.safetensors").as_deref(),
            Some("0.1")
        );
        assert_eq!(v("Ming-Image-0.2-Design-Q8_0.gguf").as_deref(), Some("0.2"));
        assert_eq!(v("mingimage12.5x").as_deref(), Some("12.5"));
        assert_eq!(v("ming_image_vae_bf16.safetensors"), None);
        assert!(same_release(
            "ming_image_vae_bf16.safetensors",
            Some("ming_image_0.2_design.gguf")
        ));
        assert!(same_release("qwen3vl_8b_int8.safetensors", None));
        assert!(!same_release(
            "ming_image_0.1_ling.safetensors",
            Some("ming_image_0.2_design.gguf")
        ));
    }

    // ---- The server's lists ----

    /// A server's loader lists, by class: the input name and its files.
    /// A class it doesn't list answers `{}`; `broken` makes every call fail.
    struct FakeServer {
        lists: HashMap<&'static str, (&'static str, Vec<String>)>,
        combo: bool,
        broken: bool,
    }

    impl FakeServer {
        fn new(lists: &[(&'static str, &'static str, &[&str])]) -> Self {
            FakeServer {
                lists: lists
                    .iter()
                    .map(|(cls, input, files)| (*cls, (*input, names(files))))
                    .collect(),
                combo: false,
                broken: false,
            }
        }
    }

    #[async_trait::async_trait]
    impl ComfyLister for FakeServer {
        async fn get(&self, path: &str) -> Result<Value, String> {
            if self.broken {
                return Err("Could not reach the image backend.".to_string());
            }
            let cls = path
                .strip_prefix("/object_info/")
                .expect("an object_info call");
            Ok(match self.lists.get(cls) {
                Some((input, files)) if self.combo => {
                    json!({ cls: { "input": { "required": { *input: ["COMBO", { "options": files }] } } } })
                }
                Some((input, files)) => {
                    json!({ cls: { "input": { "required": { *input: [files] } } } })
                }
                None => json!({}),
            })
        }
    }

    const MING_02: &str = "ming_image_0.2_design_int8_convrot.safetensors";

    fn ming_server(encoders: &[&str], vaes: &[&str]) -> FakeServer {
        FakeServer::new(&[
            ("CLIPLoader", "clip_name", encoders),
            ("VAELoader", "vae_name", vaes),
            ("UNETLoader", "unet_name", &[MING_02]),
        ])
    }

    #[tokio::test]
    async fn companions_come_from_the_server_s_own_lists() {
        let server = ming_server(
            &["ming_image_0.1_ling_mini_2.0_w4a8.safetensors"],
            &["ae.safetensors", "ming_image_vae_bf16.safetensors"],
        );
        let found = resolve_companions(&server, Family::Ming, "").await.unwrap();
        assert_eq!(
            found,
            Companions {
                text_encoder: "ming_image_0.1_ling_mini_2.0_w4a8.safetensors".to_string(),
                vae: "ming_image_vae_bf16.safetensors".to_string(),
                lora: None,
            }
        );
        // The newer node API's COMBO shape reads the same.
        let mut combo = server;
        combo.combo = true;
        assert_eq!(
            resolve_companions(&combo, Family::Ming, "").await.unwrap(),
            found
        );
    }

    #[tokio::test]
    async fn a_missing_companion_is_named() {
        let server = ming_server(
            &["ming_image_0.1_ling_mini_2.0_w4a8.safetensors"],
            &["ae.safetensors"],
        );
        assert_eq!(
            resolve_companions(&server, Family::Ming, "").await.unwrap_err(),
            "The backend has no Ming-Image VAE in models/vae — Settings → Image generation → Install."
        );
    }

    #[tokio::test]
    async fn a_ming_model_takes_its_own_release_s_text_encoder() {
        let both = [
            "ming_image_0.1_ling_mini_2.0_w4a8.safetensors",
            "ming_image_0.2_ling_mini_2.0_w4a8.safetensors",
        ];
        let server = ming_server(&both, &["ming_image_vae_bf16.safetensors"]);
        let pick = |model: &'static str| {
            let server = &server;
            async move {
                resolve_companions(server, Family::Ming, model)
                    .await
                    .unwrap()
                    .text_encoder
            }
        };
        assert_eq!(pick(MING_02).await, both[1]);
        assert_eq!(
            pick("ming_image_0.1_design_int8_convrot.safetensors").await,
            both[0]
        );
        // A model under a name of the user's takes the best of any release.
        assert_eq!(pick("my_ming.safetensors").await, both[0]);

        let old_only = ming_server(&both[..1], &["ming_image_vae_bf16.safetensors"]);
        assert_eq!(
            resolve_companions(&old_only, Family::Ming, MING_02).await.unwrap_err(),
            "The backend has no Ming-Image 0.2 text encoder in models/text_encoders — Settings → Image generation → Install."
        );
    }

    #[tokio::test]
    async fn qwen_edit_2511_also_needs_its_lightning_lora() {
        let lora = "Qwen-Image-Edit-2511-Lightning-4steps-V1.0-bf16.safetensors";
        let mut server = FakeServer::new(&[
            (
                "CLIPLoader",
                "clip_name",
                &[
                    "qwen_2.5_vl_7b.safetensors",
                    "qwen_2.5_vl_7b_fp8_scaled.safetensors",
                ],
            ),
            ("VAELoader", "vae_name", &["qwen_image_vae.safetensors"]),
            ("LoraLoaderModelOnly", "lora_name", &[lora]),
        ]);
        let found = resolve_companions(&server, Family::QwenEdit2511, "q.gguf")
            .await
            .unwrap();
        assert_eq!(found.text_encoder, "qwen_2.5_vl_7b_fp8_scaled.safetensors");
        assert_eq!(found.lora.as_deref(), Some(lora));
        server.lists.remove("LoraLoaderModelOnly");
        assert_eq!(
            resolve_companions(&server, Family::QwenEdit2511, "q.gguf").await.unwrap_err(),
            "The backend has no Qwen-Image-Edit-2511 Lightning LoRA in models/loras — Settings → Image generation → Install."
        );
    }

    #[tokio::test]
    async fn a_server_that_will_not_answer_says_so() {
        let mut server = ming_server(&[], &[]);
        server.broken = true;
        assert_eq!(
            resolve_companions(&server, Family::Ming, "")
                .await
                .unwrap_err(),
            "Could not reach the image backend."
        );
        assert!(resolve_companions(&ming_server(&[], &[]), Family::Sd, "")
            .await
            .is_err());
    }

    #[tokio::test]
    async fn model_problems_in_the_window_s_words() {
        let full = ming_server(
            &["ming_image_0.2_ling_mini_2.0_w4a8.safetensors"],
            &["ming_image_vae_bf16.safetensors"],
        );
        assert_eq!(model_problem(&full, Family::Ming, MING_02).await, None);
        assert_eq!(
            model_problem(&full, Family::Ming, "").await.as_deref(),
            Some("No model is set — Settings → Image generation.")
        );
        assert_eq!(
            model_problem(&full, Family::Ming, "ming_image_0.1_design.safetensors").await.as_deref(),
            Some("The backend does not have a diffusion model called \"ming_image_0.1_design.safetensors\" in models/diffusion_models — Settings → Image generation → Install.")
        );
        assert_eq!(
            model_problem(&full, Family::Sd, "sd15.safetensors").await.as_deref(),
            // No CheckpointLoaderSimple list: an answer with none is "no".
            Some("The backend does not have a checkpoint called \"sd15.safetensors\" — pick one it has in Settings → Image generation.")
        );
        let no_vae = ming_server(&["ming_image_0.2_ling_mini_2.0_w4a8.safetensors"], &[]);
        assert_eq!(
            model_problem(&no_vae, Family::Ming, MING_02).await.as_deref(),
            Some("The backend has no Ming-Image VAE in models/vae — Settings → Image generation → Install.")
        );
        // A server that won't list its models is not held against it.
        let mut broken = ming_server(&[], &[]);
        broken.broken = true;
        assert_eq!(
            model_problem(&broken, Family::Sd, "sd15.safetensors").await,
            None
        );
        assert_eq!(has_model(&broken, Family::Ming, MING_02).await, None);
        // An empty list is "no", not "would not say".
        let empty = FakeServer::new(&[("UNETLoader", "unet_name", &[])]);
        assert_eq!(has_model(&empty, Family::Ming, MING_02).await, Some(false));
    }

    // ---- Templates ----

    const FAMILIES: [Family; 6] = [
        Family::Sd,
        Family::Ming,
        Family::Qwen21,
        Family::Qwen21Turbo,
        Family::Flux2Klein,
        Family::QwenEdit2511,
    ];

    fn template(id: &str) -> Template {
        bundled().iter().find(|t| t.id == id).cloned().expect(id)
    }

    #[test]
    fn every_bundled_map_matches_its_graph() {
        for t in bundled() {
            assert_eq!(
                validate_field_map(&t.graph, &t.map),
                Vec::<String>::new(),
                "{}",
                t.id
            );
            assert_eq!(template_problem(t), None, "{}", t.id);
        }
        assert_eq!(bundled().len(), 15);
    }

    #[test]
    fn every_workflow_binds_a_size_seed_prompt_and_model() {
        for t in bundled() {
            for key in ["seed", "prompt", "model"] {
                assert!(truthy(t.map.get(key)), "{} binds no {key}", t.id);
            }
            // An edit is sized from its first picture; a drawing from the request.
            for key in ["width", "height"] {
                assert_eq!(truthy(t.map.get(key)), !t.edit, "{} {key}", t.id);
            }
            let pictures = truthy(t.map.get("editImages")) || truthy(t.map.get("referenceLatents"));
            assert_eq!(pictures, t.edit, "{}", t.id);
        }
    }

    #[test]
    fn the_edit_workflows_are_the_window_s() {
        let edits: Vec<(&str, Family)> = bundled()
            .iter()
            .filter(|t| t.edit)
            .map(|t| (t.id.as_str(), t.family))
            .collect();
        assert_eq!(
            edits,
            [
                ("qwen21_edit", Family::Qwen21),
                ("qwen21_turbo_edit", Family::Qwen21Turbo),
                ("flux2_klein_edit", Family::Flux2Klein),
                ("qwen_edit_2511_edit", Family::QwenEdit2511),
            ]
        );
        for family in FAMILIES {
            let all = templates_for(family);
            let picked = select_edit_template(&all).map(Template::id);
            let want = edits.iter().find(|(_, f)| *f == family).map(|(id, _)| *id);
            assert_eq!(picked, want, "{family:?}");
        }
        assert_eq!(
            FAMILIES.map(max_edit_images),
            [1, 1, 3, 3, 4, 3],
            "SD and Ming have no edit workflow; the rest as MAX_EDIT_IMAGES"
        );
        assert!(bundled()
            .iter()
            .filter(|t| t.edit)
            .all(|t| !t.transparent && !t.seamless));
    }

    #[test]
    fn every_dit_workflow_binds_its_text_encoder_and_vae() {
        for t in bundled() {
            assert_eq!(needs_companions(t), t.family != Family::Sd, "{}", t.id);
            if t.family != Family::Sd {
                assert!(
                    truthy(t.map.get("textEncoder")) && truthy(t.map.get("vae")),
                    "{}",
                    t.id
                );
            }
        }
    }

    #[test]
    fn seamless_is_claimed_for_sd_and_ming_only() {
        let claimed: Vec<Family> = bundled()
            .iter()
            .filter(|t| t.seamless)
            .map(|t| t.family)
            .collect();
        assert_eq!(claimed, vec![Family::Sd, Family::Ming]);
        // SD tiles only with BOTH halves of circular padding.
        let seamless = template("seamless");
        let classes: Vec<&str> = seamless
            .graph
            .as_object()
            .unwrap()
            .values()
            .map(|n| n["class_type"].as_str().unwrap())
            .collect();
        assert!(classes.contains(&"SeamlessTile"));
        assert!(classes.contains(&"CircularVAEDecode"));
        assert!(!classes.contains(&"VAEDecode"));
    }

    #[test]
    fn turbo_samples_on_its_own_schedule() {
        for t in templates_for(Family::Qwen21Turbo) {
            assert!(t.map.get("samplerSteps").is_none());
            assert_eq!(t.graph["7"]["inputs"]["sigmas"], json!(["11", 0]));
        }
    }

    #[test]
    fn template_choice_for_every_family_and_request() {
        let pick = |family: Family, transparent: bool, seamless: bool| {
            select_template(&templates_for(family), transparent, seamless)
                .map(|t| t.id.clone())
                .unwrap_or_default()
        };
        let cases = [
            (Family::Sd, false, false, "txt2img"),
            (Family::Sd, true, false, "txt2img"),
            (Family::Sd, false, true, "seamless"),
            (Family::Sd, true, true, "seamless"),
            (Family::Ming, false, false, "ming_t2i"),
            (Family::Ming, true, false, "ming_t2i_rgba"),
            (Family::Ming, false, true, "ming_t2i_seamless"),
            // Keeps transparency and drops seamless.
            (Family::Ming, true, true, "ming_t2i_rgba"),
            (Family::Qwen21, false, false, "qwen21_t2i"),
            (Family::Qwen21, true, false, "qwen21_t2i_rgba"),
            (Family::Qwen21Turbo, false, false, "qwen21_turbo_t2i"),
            (Family::Qwen21Turbo, true, false, "qwen21_turbo_t2i_rgba"),
            (Family::Flux2Klein, false, false, "flux2_klein_t2i"),
            (Family::Flux2Klein, true, false, "flux2_klein_t2i"),
            (Family::QwenEdit2511, false, false, "qwen_edit_2511_t2i"),
            (Family::QwenEdit2511, true, false, "qwen_edit_2511_t2i"),
        ];
        for (family, transparent, seamless, id) in cases {
            assert_eq!(
                pick(family, transparent, seamless),
                id,
                "{family:?} {transparent} {seamless}"
            );
        }
        for family in FAMILIES {
            for (transparent, seamless) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                assert!(!pick(family, transparent, seamless).ends_with("_edit"));
            }
        }
        assert!(select_template(&[], false, false).is_none());
    }

    #[test]
    fn wrappers_are_the_window_s() {
        assert_eq!(
            ming_transparent(" a sword "),
            "RGBA, 4-channel, transparent background. a sword"
        );
        assert_eq!(
            qwen21_transparent("a sword"),
            "This is an RGBA format image with transparency. a sword The image has an alpha channel and a transparent background."
        );
        assert!(template("ming_t2i").wrap_prompt.is_none());
        assert!(template("qwen21_t2i").wrap_prompt.is_none());
    }

    // ---- Filled graphs, pinned against the window's ----

    fn companions(te: &str, vae: &str, lora: Option<&str>) -> Companions {
        Companions {
            text_encoder: te.to_string(),
            vae: vae.to_string(),
            lora: lora.map(str::to_string),
        }
    }

    /// `id`'s graph with `removed` nodes gone and `set` inputs written.
    fn expected(id: &str, removed: &[&str], set: &[(&str, &str, Value)]) -> Value {
        let mut g = template(id).graph;
        for n in removed {
            g.as_object_mut().unwrap().remove(*n);
        }
        for (n, input, v) in set {
            g[*n]["inputs"][*input] = v.clone();
        }
        g
    }

    fn drawn(id: &str, transparent: bool, model: &str, c: Option<&Companions>) -> Value {
        let draw = Draw {
            prompt: "  a tin can ",
            negative_prompt: "",
            seed: 1_234_567,
            width: 768,
            height: 512,
            transparent,
            pictures: &[],
        };
        build_graph(&template(id), &draw, model, c, "haruspex/cid").unwrap()
    }

    /// Each case's `set` is the difference between the template and what
    /// `applyFieldMap` gave for the same request under tsx (768×512, seed
    /// 1234567, the default sampler, no LoRAs, prefix `haruspex/cid`).
    #[test]
    fn filled_graphs_match_the_window_s_node_by_node() {
        let prefix = ("9", "filename_prefix", json!("haruspex/cid"));
        let tin = json!("  a tin can ");

        let sd = |id: &str, model_node: (&str, &str)| {
            assert_eq!(
                drawn(id, false, "sd15.safetensors", None),
                expected(
                    id,
                    &["2", "3"],
                    &[
                        ("1", "ckpt_name", json!("sd15.safetensors")),
                        ("4", "text", tin.clone()),
                        ("4", "clip", json!(["1", 1])),
                        ("5", "clip", json!(["1", 1])),
                        ("6", "width", json!(768)),
                        ("7", "seed", json!(1_234_567)),
                        (model_node.0, model_node.1, json!(["1", 0])),
                        prefix.clone(),
                    ]
                ),
                "{id}"
            );
        };
        sd("txt2img", ("7", "model"));
        sd("seamless", ("11", "model"));

        let ming = companions("ming_te.safetensors", "ming_vae.safetensors", None);
        let ming_loaders = |text: Value| {
            vec![
                ("1", "unet_name", json!(MING_02)),
                ("2", "clip_name", json!("ming_te.safetensors")),
                ("3", "vae_name", json!("ming_vae.safetensors")),
                ("4", "text", text),
                ("7", "noise_seed", json!(1_234_567)),
                prefix.clone(),
            ]
        };
        let mut plain = ming_loaders(tin.clone());
        plain.extend([("6", "width", json!(768)), ("6", "height", json!(512))]);
        assert_eq!(
            drawn("ming_t2i", false, MING_02, Some(&ming)),
            expected("ming_t2i", &[], &plain)
        );
        // Not wrapped: this template makes no alpha.
        assert_eq!(
            drawn("ming_t2i", true, MING_02, Some(&ming)),
            expected("ming_t2i", &[], &plain)
        );

        let mut rgba = ming_loaders(json!("RGBA, 4-channel, transparent background. a tin can"));
        rgba.extend([
            ("14", "width", json!(768)),
            ("14", "height", json!(512)),
            ("15", "width", json!(768)),
            ("15", "height", json!(512)),
        ]);
        assert_eq!(
            drawn("ming_t2i_rgba", true, MING_02, Some(&ming)),
            expected("ming_t2i_rgba", &[], &rgba)
        );

        let mut seamless = plain.clone();
        let scaled: &[(&str, &str, i64)] = &[
            ("20", "width", 384),
            ("20", "height", 256),
            ("21", "width", 384),
            ("21", "height", 256),
            ("21", "x", 384),
            ("22", "width", 384),
            ("22", "height", 256),
            ("22", "y", 256),
            ("23", "width", 384),
            ("23", "height", 256),
            ("23", "x", 384),
            ("23", "y", 256),
            ("25", "x", 384),
            ("26", "y", 256),
            ("27", "x", 384),
            ("27", "y", 256),
            ("30", "width", 96),
            ("30", "height", 64),
            ("31", "width", 24),
            ("31", "height", 64),
            ("32", "width", 96),
            ("32", "height", 16),
            ("33", "x", 36),
            ("34", "y", 24),
            ("37", "width", 768),
            ("37", "height", 512),
            ("60", "width", 576),
            ("60", "height", 384),
            ("61", "width", 192),
            ("61", "height", 384),
            ("61", "x", 576),
            ("62", "width", 576),
            ("62", "height", 128),
            ("62", "y", 384),
            ("63", "width", 192),
            ("63", "height", 128),
            ("63", "x", 576),
            ("63", "y", 384),
            ("64", "x", 192),
            ("64", "y", 128),
            ("65", "y", 128),
            ("66", "x", 192),
            ("70", "width", 96),
            ("70", "height", 64),
            ("71", "width", 36),
            ("71", "height", 24),
            ("72", "x", 54),
            ("72", "y", 4),
            ("73", "x", 6),
            ("73", "y", 36),
            ("76", "width", 768),
            ("76", "height", 512),
        ];
        seamless.extend(scaled.iter().map(|(n, i, v)| (*n, *i, json!(v))));
        assert_eq!(
            drawn("ming_t2i_seamless", false, MING_02, Some(&ming)),
            expected("ming_t2i_seamless", &[], &seamless)
        );

        let qwen = companions(
            "qwen3vl_8b_int8.safetensors",
            "qwen_image_2.1_vae.safetensors",
            None,
        );
        let wrapped = json!("This is an RGBA format image with transparency. a tin can The image has an alpha channel and a transparent background.");
        let qwen_set = |model: &str, prompt: Value, seed_input: &'static str| {
            vec![
                ("1", "unet_name", json!(model)),
                ("2", "clip_name", json!("qwen3vl_8b_int8.safetensors")),
                ("3", "vae_name", json!("qwen_image_2.1_vae.safetensors")),
                ("4", "prompt", prompt),
                ("6", "width", json!(768)),
                ("6", "height", json!(512)),
                ("7", seed_input, json!(1_234_567)),
                prefix.clone(),
            ]
        };
        let q = "qwen_image_2.1_int8.safetensors";
        assert_eq!(
            drawn("qwen21_t2i", false, q, Some(&qwen)),
            expected("qwen21_t2i", &[], &qwen_set(q, tin.clone(), "seed"))
        );
        assert_eq!(
            drawn("qwen21_t2i_rgba", true, q, Some(&qwen)),
            expected(
                "qwen21_t2i_rgba",
                &[],
                &qwen_set(q, wrapped.clone(), "seed")
            )
        );
        // Opaque on the rgba template: not wrapped.
        assert_eq!(
            drawn("qwen21_t2i_rgba", false, q, Some(&qwen)),
            expected("qwen21_t2i_rgba", &[], &qwen_set(q, tin.clone(), "seed"))
        );
        let turbo = "qwen_image_2.1_turbo.safetensors";
        assert_eq!(
            drawn("qwen21_turbo_t2i_rgba", true, turbo, Some(&qwen)),
            expected(
                "qwen21_turbo_t2i_rgba",
                &[],
                &qwen_set(turbo, wrapped, "noise_seed")
            )
        );

        let klein = "flux-2-klein-4b-fp8.safetensors";
        assert_eq!(
            drawn(
                "flux2_klein_t2i",
                false,
                klein,
                Some(&companions(
                    "qwen_3_4b.safetensors",
                    "flux2-vae.safetensors",
                    None
                ))
            ),
            expected(
                "flux2_klein_t2i",
                &[],
                &[
                    ("1", "unet_name", json!(klein)),
                    ("2", "clip_name", json!("qwen_3_4b.safetensors")),
                    ("3", "vae_name", json!("flux2-vae.safetensors")),
                    ("4", "text", tin.clone()),
                    ("6", "width", json!(768)),
                    ("6", "height", json!(512)),
                    ("7", "noise_seed", json!(1_234_567)),
                    prefix.clone(),
                    ("10", "width", json!(768)),
                    ("10", "height", json!(512)),
                ]
            )
        );

        let lora = "Qwen-Image-Edit-2511-Lightning-4steps-V1.0-bf16.safetensors";
        let edit = "qwen_image_edit_2511.safetensors";
        assert_eq!(
            drawn(
                "qwen_edit_2511_t2i",
                false,
                edit,
                Some(&companions(
                    "qwen_2.5_vl_7b_fp8.safetensors",
                    "qwen_image_vae.safetensors",
                    Some(lora)
                ))
            ),
            expected(
                "qwen_edit_2511_t2i",
                &[],
                &[
                    ("1", "unet_name", json!(edit)),
                    ("2", "clip_name", json!("qwen_2.5_vl_7b_fp8.safetensors")),
                    ("3", "vae_name", json!("qwen_image_vae.safetensors")),
                    ("4", "prompt", tin),
                    prefix,
                    ("12", "width", json!(768)),
                    ("12", "height", json!(512)),
                    ("13", "seed", json!(1_234_567)),
                    ("15", "lora_name", json!(lora)),
                ]
            )
        );
    }

    #[test]
    fn a_negative_prompt_lands_when_given() {
        let draw = Draw {
            prompt: "x",
            negative_prompt: "blurry",
            seed: 1,
            width: 512,
            height: 512,
            transparent: false,
            pictures: &[],
        };
        let g = build_graph(&template("qwen21_t2i"), &draw, "q", None, "p").unwrap();
        assert_eq!(g["4"]["inputs"]["negative_prompt"], "blurry");
        // No companions given: the template's own (empty) names stay.
        assert_eq!(g["2"]["inputs"]["clip_name"], "");
    }

    // ---- Field maps, on the window's test graph ----

    fn test_graph() -> Value {
        json!({
            "1": { "class_type": "CheckpointLoaderSimple", "inputs": { "ckpt_name": "old.safetensors" } },
            "2": { "class_type": "LoraLoader", "inputs": { "lora_name": "shipped", "strength_model": 0.9, "strength_clip": 0.9 } },
            "3": { "class_type": "LoraLoader", "inputs": { "lora_name": "shipped2", "strength_model": 0.9, "strength_clip": 0.9 } },
            "4": { "class_type": "CLIPTextEncode", "inputs": { "text": "" } },
            "5": { "class_type": "CLIPLoader", "inputs": { "clip_name": "" } },
            "6": { "class_type": "EmptyImage", "inputs": { "width": 1024, "height": 1024 } },
            "7": { "class_type": "KSampler", "inputs": { "seed": 0, "steps": 20, "cfg": 7 } },
            "8": { "class_type": "SolidMask", "inputs": { "width": 1024, "height": 1024 } },
            "9": { "class_type": "SaveImage", "inputs": { "filename_prefix": "x" } }
        })
    }

    fn test_map() -> Value {
        json!({
            "outputNode": "9",
            "prompt": { "kind": "scalar", "node": "4", "input": "text" },
            "seed": { "kind": "scalar", "node": "7", "input": "seed" },
            "model": { "kind": "scalar", "node": "1", "input": "ckpt_name" },
            "textEncoder": { "kind": "scalar", "node": "5", "input": "clip_name" },
            "width": [
                { "kind": "scalar", "node": "6", "input": "width" },
                { "kind": "scalar", "node": "8", "input": "width" }
            ],
            "height": [
                { "kind": "scalar", "node": "6", "input": "height" },
                { "kind": "scalar", "node": "8", "input": "height" }
            ],
            "loras": { "kind": "loraSlots", "nodes": ["2", "3"], "source": "1" }
        })
    }

    fn fill(graph: Value, map: Value, width: u32) -> Result<Value, String> {
        let t = custom_template(Family::Sd, graph, map, "/tmp/w.json")?;
        let draw = Draw {
            prompt: "a tin can",
            negative_prompt: "",
            seed: 42,
            width,
            height: 384,
            transparent: false,
            pictures: &[],
        };
        build_graph(&t, &draw, "resolved", None, "haruspex/cid")
    }

    #[test]
    fn scalars_land_in_every_bound_slot_and_the_source_is_untouched() {
        let t = custom_template(Family::Sd, test_graph(), test_map(), "w").unwrap();
        let out = fill(test_graph(), test_map(), 640).unwrap();
        assert_eq!(out["4"]["inputs"]["text"], "a tin can");
        assert_eq!(out["7"]["inputs"]["seed"], 42);
        assert_eq!(out["1"]["inputs"]["ckpt_name"], "resolved");
        assert_eq!(
            [&out["6"]["inputs"]["width"], &out["8"]["inputs"]["width"]],
            [640, 640]
        );
        assert_eq!(
            [&out["6"]["inputs"]["height"], &out["8"]["inputs"]["height"]],
            [384, 384]
        );
        assert_eq!(out["9"]["inputs"]["filename_prefix"], "haruspex/cid");
        // No companions: the text encoder keeps the template's value.
        assert_eq!(out["5"]["inputs"]["clip_name"], "");
        assert_eq!(t.graph, test_graph());
    }

    #[test]
    fn a_scaled_slot_takes_a_rounded_fraction() {
        let mut map = test_map();
        map["width"] = json!([
            { "kind": "scalar", "node": "6", "input": "width" },
            { "kind": "scalar", "node": "8", "input": "width", "scale": 0.375 }
        ]);
        let out = fill(test_graph(), map, 1000).unwrap();
        assert_eq!(
            [&out["6"]["inputs"]["width"], &out["8"]["inputs"]["width"]],
            [1000, 375]
        );
        // Halves round up, as Math.round does.
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-2.5), -2.0);
    }

    #[test]
    fn unused_lora_slots_are_removed_and_the_chain_spliced_to_the_source() {
        let mut g = test_graph();
        g["4"]["inputs"]["clip"] = json!(["3", 1]);
        g["7"]["inputs"]["model"] = json!(["3", 0]);
        let out = fill(g, test_map(), 512).unwrap();
        assert!(out.get("2").is_none());
        assert!(out.get("3").is_none());
        assert_eq!(out["4"]["inputs"]["clip"], json!(["1", 1]));
        assert_eq!(out["7"]["inputs"]["model"], json!(["1", 0]));
    }

    #[test]
    fn a_binding_to_nothing_is_an_error_not_a_default() {
        let mut no_source = test_map();
        no_source["loras"]["source"] = json!("99");
        assert!(fill(test_graph(), no_source, 512)
            .unwrap_err()
            .contains("\"99\""));
        let mut no_node = test_map();
        no_node["prompt"]["node"] = json!("99");
        assert_eq!(
            fill(test_graph(), no_node, 512).unwrap_err(),
            "Workflow has no input \"text\" on node \"99\"."
        );
        let mut no_input = test_map();
        no_input["prompt"]["input"] = json!("nope");
        assert!(fill(test_graph(), no_input, 512)
            .unwrap_err()
            .contains("\"nope\""));
        let mut no_lora_node = test_map();
        no_lora_node["loras"]["nodes"] = json!(["2", "404"]);
        assert_eq!(
            fill(test_graph(), no_lora_node, 512).unwrap_err(),
            "Workflow has no LoRA node \"404\"."
        );
    }

    /// `id` filled as an edit of `pictures`, at 1024×768 and seed 7, as the
    /// window's `backend.edit.test.ts` asks.
    fn edited(id: &str, pictures: &[String], c: Option<&Companions>) -> Value {
        let draw = Draw {
            prompt: "make it night",
            negative_prompt: "",
            seed: 7,
            width: 1024,
            height: 768,
            transparent: false,
            pictures,
        };
        build_graph(&template(id), &draw, "m.safetensors", c, "haruspex/cid").unwrap()
    }

    #[test]
    fn a_qwen_image_2_1_edit_wires_one_load_image_per_picture_into_the_encoder() {
        let two = names(&["a.png", "sub/b.png"]);
        for id in ["qwen21_edit", "qwen21_turbo_edit"] {
            let g = edited(id, &two, None);
            assert_eq!(g["4"]["class_type"], "TextEncodeQwenImage21");
            assert_eq!(
                g["4"]["inputs"]["images.image_1"],
                json!(["edit_image_1", 0])
            );
            assert_eq!(
                g["4"]["inputs"]["images.image_2"],
                json!(["edit_image_2", 0])
            );
            assert_eq!(
                g["edit_image_2"],
                json!({ "class_type": "LoadImage", "inputs": { "image": "sub/b.png" } })
            );
            assert_eq!(g["4"]["inputs"]["vae"], json!(["3", 0]));
            // Sampling starts from the encoder's latent, sized from the first picture.
            assert_eq!(g["7"]["inputs"]["latent_image"], json!(["4", 2]));
            assert_eq!(g["4"]["inputs"]["resolution"], 896);
            assert_eq!(g["4"]["inputs"]["prompt"], "make it night");
            assert_eq!(g["9"]["inputs"]["filename_prefix"], "haruspex/cid");
        }
        assert_eq!(
            edited("qwen21_turbo_edit", &two, None)["11"]["class_type"],
            "ManualSigmas"
        );
    }

    #[test]
    fn a_klein_edit_chains_each_picture_onto_both_conditionings() {
        let c = companions("qwen_3_4b.safetensors", "flux2-vae.safetensors", None);
        let g = edited("flux2_klein_edit", &names(&["a.png", "b.png"]), Some(&c));
        assert_eq!(
            g["edit_scale_1"]["inputs"],
            json!({ "image": ["edit_image_1", 0], "upscale_method": "nearest-exact",
                "megapixels": 0.75, "resolution_steps": 1 })
        );
        assert_eq!(
            g["edit_latent_2"]["inputs"],
            json!({ "pixels": ["edit_scale_2", 0], "vae": ["3", 0] })
        );
        assert_eq!(
            g["edit_positive_1"]["inputs"]["conditioning"],
            json!(["4", 0])
        );
        assert_eq!(
            g["edit_positive_2"]["inputs"]["conditioning"],
            json!(["edit_positive_1", 0])
        );
        assert_eq!(
            g["edit_negative_1"]["inputs"]["conditioning"],
            json!(["5", 0])
        );
        assert_eq!(g["11"]["inputs"]["positive"], json!(["edit_positive_2", 0]));
        assert_eq!(g["11"]["inputs"]["negative"], json!(["edit_negative_2", 0]));
        assert_eq!(g["14"]["inputs"]["image"], json!(["edit_scale_1", 0]));
        assert_eq!(g["6"]["inputs"]["width"], json!(["14", 0]));
        assert_eq!(g["10"]["inputs"]["height"], json!(["14", 1]));
        assert_eq!(g["10"]["inputs"]["steps"], 4);
        assert_eq!(g["2"]["inputs"]["clip_name"], "qwen_3_4b.safetensors");
        assert_eq!(g["3"]["inputs"]["vae_name"], "flux2-vae.safetensors");
    }

    #[test]
    fn a_2511_edit_takes_the_first_picture_through_the_scaler() {
        let lora = "Qwen-Image-Edit-2511-Lightning-4steps-V1.0-bf16.safetensors";
        let c = companions(
            "qwen_2.5_vl_7b_fp8_scaled.safetensors",
            "qwen_image_vae.safetensors",
            Some(lora),
        );
        let g = edited("qwen_edit_2511_edit", &names(&["a.png", "b.png"]), Some(&c));
        assert_eq!(g["6"]["inputs"]["image"], json!(["edit_image_1", 0]));
        for node in ["4", "5"] {
            assert_eq!(g[node]["inputs"]["image1"], json!(["6", 0]), "{node}");
            assert_eq!(
                g[node]["inputs"]["image2"],
                json!(["edit_image_2", 0]),
                "{node}"
            );
            assert!(g[node]["inputs"].get("image3").is_none(), "{node}");
        }
        assert_eq!(g["4"]["inputs"]["prompt"], "make it night");
        assert_eq!(g["5"]["inputs"]["prompt"], "");
        assert_eq!(
            g["12"],
            json!({ "class_type": "VAEEncode", "inputs": { "pixels": ["6", 0], "vae": ["3", 0] } })
        );
        assert_eq!(g["13"]["inputs"]["model"], json!(["15", 0]));
        assert_eq!(
            (
                &g["13"]["inputs"]["steps"],
                &g["13"]["inputs"]["cfg"],
                &g["13"]["inputs"]["seed"]
            ),
            (&json!(4), &json!(1), &json!(7))
        );
        assert_eq!(g["15"]["inputs"]["lora_name"], lora);
    }

    #[test]
    fn an_edit_workflow_without_pictures_is_refused() {
        for id in ["qwen21_edit", "flux2_klein_edit", "qwen_edit_2511_edit"] {
            let draw = Draw {
                prompt: "x",
                negative_prompt: "",
                seed: 1,
                width: 512,
                height: 512,
                transparent: false,
                pictures: &[],
            };
            assert_eq!(
                build_graph(&template(id), &draw, "m", None, "p").unwrap_err(),
                "An edit workflow needs at least one picture.",
                "{id}"
            );
        }
    }

    /// A server whose `/object_info/<class>` answers `info` for every class.
    struct Info(Value);

    #[async_trait::async_trait]
    impl ComfyLister for Info {
        async fn get(&self, path: &str) -> Result<Value, String> {
            let cls = path.strip_prefix("/object_info/").unwrap();
            Ok(self
                .0
                .get(cls)
                .map_or_else(|| json!({}), |n| json!({ cls: n })))
        }
    }

    #[tokio::test]
    async fn the_server_check_for_each_family_is_the_window_s() {
        let old = Info(json!({
            "TextEncodeQwenImage21": { "input": { "required": { "clip": ["CLIP"] }, "optional": {} } }
        }));
        let new = Info(json!({
            "TextEncodeQwenImage21": { "input": { "required": { "clip": ["CLIP"] },
                "optional": { "vae": ["VAE"], "images": ["AUTOGROW"] } } },
            "ReferenceLatent": { "input": { "required": { "conditioning": ["CONDITIONING"] } } },
            "TextEncodeQwenImageEditPlus": { "input": { "required": { "clip": ["CLIP"] } } }
        }));
        for family in [
            Family::Qwen21,
            Family::Qwen21Turbo,
            Family::Flux2Klein,
            Family::QwenEdit2511,
        ] {
            assert!(server_edits(&new, family).await, "{family:?}");
            assert!(!server_edits(&old, family).await, "{family:?}");
        }
        for family in [Family::Sd, Family::Ming] {
            assert!(!server_edits(&new, family).await, "{family:?}");
        }
        let broken = FakeServer {
            broken: true,
            ..FakeServer::new(&[])
        };
        assert!(!server_edits(&broken, Family::Flux2Klein).await);
    }

    #[test]
    fn a_map_that_wants_pictures_cannot_draw() {
        let mut map = test_map();
        map["editImages"] = json!({ "kind": "editImages", "node": "4", "prefix": "images.image_" });
        assert_eq!(
            fill(test_graph(), map.clone(), 512).unwrap_err(),
            "An edit workflow needs at least one picture."
        );
        map["editImages"]["node"] = json!("99");
        assert_eq!(
            fill(test_graph(), map, 512).unwrap_err(),
            "Workflow has no node \"99\" for the edit's pictures."
        );
    }

    #[test]
    fn a_custom_workflow_is_one_template_that_never_claims_alpha() {
        let t = custom_template(Family::Ming, test_graph(), test_map(), "/w.json").unwrap();
        assert_eq!((t.id(), t.output_node()), ("custom", "9"));
        assert!(!t.supports_transparent() && t.seamless);
        assert_eq!(t.default_sampler, SD_SAMPLER);
        // It serves every drawing, transparent or not.
        let all = [t];
        for (transparent, seamless) in [(false, false), (true, false), (false, true)] {
            assert_eq!(
                select_template(&all, transparent, seamless).map(Template::id),
                Some("custom")
            );
        }
        // Its family is the model's; it binds a text encoder, so a DiT needs companions.
        assert!(needs_companions(&all[0]));
        assert!(custom_template(Family::Sd, json!([]), test_map(), "w").is_err());
        assert!(custom_template(Family::Sd, test_graph(), json!("x"), "w").is_err());
    }

    #[test]
    fn validate_field_map_reports_each_problem() {
        let g = test_graph();
        assert_eq!(validate_field_map(&g, &test_map()), Vec::<String>::new());

        let mut m = test_map();
        m["outputNode"] = json!("99");
        assert_eq!(
            validate_field_map(&g, &m),
            vec!["The output node \"99\" is not in the workflow."]
        );

        let mut m = test_map();
        m["seed"]["input"] = json!("missing");
        assert_eq!(
            validate_field_map(&g, &m),
            vec!["seed binds input \"missing\" of node \"7\", which does not exist."]
        );

        let mut m = test_map();
        m["loras"]["nodes"] = json!(["2", "404"]);
        assert_eq!(
            validate_field_map(&g, &m),
            vec!["LoRA slot 1 binds node \"404\", which the workflow does not contain."]
        );

        let mut m = test_map();
        m["width"][1]["node"] = json!("404");
        assert_eq!(
            validate_field_map(&g, &m),
            vec!["width [1] binds node \"404\", which the workflow does not contain."]
        );

        let mut m = test_map();
        m["loras"]["nodes"] = json!([]);
        assert_eq!(
            validate_field_map(&g, &m),
            vec!["The LoRA binding declares no slots; omit it instead."]
        );

        let mut m = test_map();
        m["width"] = json!([]);
        assert_eq!(
            validate_field_map(&g, &m),
            vec!["width binds no slots; omit it instead."]
        );

        let m = json!({
            "outputNode": "99",
            "prompt": { "kind": "scalar", "node": "98", "input": "text" },
            "seed": { "kind": "scalar", "node": "7", "input": "nope" }
        });
        assert_eq!(validate_field_map(&g, &m).len(), 3);

        let mut m = test_map();
        m["editImages"] = json!({ "kind": "editImages", "node": "99", "prefix": "x" });
        assert_eq!(
            validate_field_map(&g, &m),
            vec!["editImages binds node \"99\", which the workflow does not contain."]
        );

        let mut m = test_map();
        m["inpaint"] = json!({ "kind": "inpaint", "node": "7", "input": "seed", "vae": ["77", 0] });
        assert_eq!(
            validate_field_map(&g, &m),
            vec!["inpaint binds node \"77\", which the workflow does not contain."]
        );

        let t = custom_template(
            Family::Sd,
            g,
            json!({ "prompt": { "node": "4", "input": "text" } }),
            "w",
        )
        .unwrap();
        assert_eq!(t.output_node(), "");
        assert_eq!(
            template_problem(&t).as_deref(),
            Some("The output node \"undefined\" is not in the workflow.")
        );
    }

    // ---- Answers ----

    #[test]
    fn rejection_names_the_node_and_value_refused() {
        let body = json!({
            "error": { "type": "prompt_outputs_failed_validation", "message": "Prompt outputs failed validation" },
            "node_errors": {
                "1": {
                    "class_type": "UNETLoader",
                    "errors": [{
                        "type": "value_not_in_list",
                        "message": "Value not in list",
                        "details": "unet_name: 'ming.safetensors' not in []"
                    }]
                }
            }
        })
        .to_string();
        assert_eq!(
            rejection_message("/prompt", 400, &body),
            "The image backend refused /prompt: UNETLoader — unet_name: 'ming.safetensors' not in [] — a file the workflow needs is not on the server (Settings → Image generation)."
        );
    }

    #[test]
    fn rejection_falls_back_to_comfyui_s_summary_then_the_bare_refusal() {
        assert_eq!(
            rejection_message("/prompt", 400, r#"{"error":{"message":"Bad graph"}}"#),
            "The image backend refused /prompt: Bad graph."
        );
        assert_eq!(
            rejection_message("/view", 404, "Not Found"),
            "The image backend refused /view."
        );
        // The first node with errors, in JavaScript's key order.
        let body = json!({ "node_errors": {
            "10": { "class_type": "B", "errors": [{ "message": "second" }] },
            "2": { "class_type": "A", "errors": [] },
            "3": { "errors": [{ "type": "required_input_missing" }] }
        }})
        .to_string();
        assert_eq!(
            rejection_message("/prompt", 400, &body),
            "The image backend refused /prompt: a node — required_input_missing."
        );
    }

    /// A `/history` entry for a prompt whose sampler raised, as ComfyUI records it.
    fn failed_run(exception: &str) -> Value {
        json!({ "p1": { "outputs": {}, "status": {
            "status_str": "error",
            "completed": false,
            "messages": [
                ["execution_start", { "prompt_id": "p1", "timestamp": 1 }],
                ["execution_cached", { "nodes": [], "prompt_id": "p1", "timestamp": 2 }],
                ["execution_error", {
                    "prompt_id": "p1",
                    "node_id": "3",
                    "node_type": "KSampler",
                    "exception_message": exception,
                    "exception_type": "torch.OutOfMemoryError",
                    "traceback": ["  File \"execution.py\", line 1\n"]
                }]
            ]
        }}})
    }

    #[test]
    fn history_while_running_and_once_done() {
        assert_eq!(read_history(&json!({}), "p1", "9"), Ok(None));
        assert_eq!(read_history(&Value::Null, "p1", "9"), Ok(None));
        let done = json!({ "p1": { "outputs": { "9": { "images": [
            { "filename": "a.png", "subfolder": "haruspex", "type": "output" },
            { "filename": "b.png" }
        ] } } } });
        assert_eq!(
            read_history(&done, "p1", "9"),
            Ok(Some(vec![
                OutputImage {
                    filename: "a.png".into(),
                    subfolder: "haruspex".into(),
                    kind: "output".into()
                },
                OutputImage {
                    filename: "b.png".into(),
                    subfolder: String::new(),
                    kind: "output".into()
                },
            ]))
        );
        assert_eq!(
            read_history(&json!({ "p1": { "outputs": { "8": {} } } }), "p1", "9"),
            Err("The workflow finished but node \"9\" produced no images — is it the SaveImage node?".into())
        );
    }

    #[test]
    fn history_of_a_failed_run_says_why() {
        assert_eq!(
            read_history(&failed_run("CUDA out of memory"), "p1", "9").unwrap_err(),
            "KSampler failed: CUDA out of memory The GPU ran out of memory: a smaller size or a shorter clip needs less."
        );
        assert_eq!(
            read_history(&failed_run("HIP out of memory. Tried to allocate 18.56 GiB.\nTraceback (most recent call last): …"), "p1", "9").unwrap_err(),
            "KSampler failed: HIP out of memory. Tried to allocate 18.56 GiB. The GPU ran out of memory: a smaller size or a shorter clip needs less."
        );
        assert_eq!(
            read_history(
                &failed_run("Allocation on device would exceed allowed memory."),
                "p1",
                "9"
            )
            .unwrap_err(),
            "KSampler failed: Allocation on device would exceed allowed memory."
        );
        let long = read_history(&failed_run(&"x".repeat(2000)), "p1", "9").unwrap_err();
        assert_eq!(long, format!("KSampler failed: {}…", "x".repeat(300)));
        assert_eq!(
            read_history(
                &json!({ "p1": { "outputs": {}, "status": { "status_str": "error" } } }),
                "p1",
                "9"
            )
            .unwrap_err(),
            "The workflow failed on the ComfyUI server."
        );
        let by_id = json!({ "p1": { "status": { "status_str": "error", "messages": [
            ["execution_error", { "node_id": "12", "exception_message": "" }]
        ] } } });
        assert_eq!(
            read_history(&by_id, "p1", "9").unwrap_err(),
            "Node 12 failed on the ComfyUI server."
        );
        let stopped = json!({ "p1": { "outputs": {}, "status": {
            "status_str": "error",
            "messages": [["execution_interrupted", { "prompt_id": "p1" }]]
        } } });
        assert_eq!(
            read_history(&stopped, "p1", "9").unwrap_err(),
            "ComfyUI stopped the job before it finished."
        );
    }

    #[test]
    fn an_extend_encodes_the_canvas_under_a_noise_mask_as_the_samplers_latent() {
        for family in [Family::Sd, Family::Ming, Family::Qwen21, Family::Flux2Klein] {
            let template = templates_for(family)
                .into_iter()
                .find(Template::supports_inpaint)
                .unwrap_or_else(|| panic!("{family:?} has no inpaint workflow"));
            let binding = template.map["inpaint"].clone();
            let (node, input) = (js_str(binding.get("node")), js_str(binding.get("input")));
            let mut graph = template.graph.clone();
            template
                .apply_inpaint(&mut graph, ("canvas.png", "mask.png"), (1456, 720))
                .unwrap();
            assert_eq!(
                graph[&node]["inputs"][&input],
                json!(["inpaint_noise_mask", 0])
            );
            assert_eq!(
                graph["inpaint_canvas_image"]["inputs"]["image"],
                "canvas.png"
            );
            assert_eq!(graph["inpaint_mask_image"]["inputs"]["image"], "mask.png");
            assert_eq!(graph["inpaint_canvas_scaled"]["inputs"]["width"], 1456);
            assert_eq!(graph["inpaint_mask"]["inputs"]["channel"], "red");
            assert_eq!(graph["inpaint_latent"]["inputs"]["vae"], binding["vae"]);
        }
        // An edit workflow has none.
        let edit = templates_for(Family::QwenEdit2511)
            .into_iter()
            .find(|t| t.supports_edit())
            .unwrap();
        assert!(!edit.supports_inpaint());
        let mut graph = edit.graph.clone();
        assert!(edit
            .apply_inpaint(&mut graph, ("c", "m"), (8, 8))
            .unwrap_err()
            .contains("can't extend"));
    }
}
