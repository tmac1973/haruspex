//! The resolution a checkpoint was trained at, and the upscale that follows.
//! Ports the pure part of `src/lib/agent/jobs/types/asset-generation/nativeEdge.ts`.
//!
//! Generation happens at `target_size * upscale`, so `upscale` only means
//! something next to the model: SD1.5 degrades above 512 and SDXL draws
//! artefacts below 1024. The catalogue's `native_edge` is what the upscale is
//! derived from.
//!
//! The TypeScript reads the drawing model and the catalogue itself. Here the
//! caller passes them in: the drawing model from `JobImageHost`, the
//! llama-toolchest family the host knows, and the catalogue the app owns.

use super::config::MAX_GENERATION_EDGE;
use super::spec::AssetSpec;
use crate::job_images::DrawingModel;

/// What a catalogue entry says about the model it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogueEntry {
    pub id: String,
    pub filename: String,
    pub native_edge: u32,
}

/// The native edge of the checkpoint this run will use, or `None`.
///
/// `None` rather than a guess: the checkpoint may be any file, and guessing
/// "xl" from a name is wrong exactly when it matters. `toolchest_family` is
/// the catalogue id of a llama-toolchest instance's recipe (`ming`,
/// `qwen21`), when the drawing model is one. Pass an empty catalogue when it
/// could not be read.
pub fn native_edge_for(
    spec_model: Option<&str>,
    drawing: Option<&DrawingModel>,
    toolchest_family: Option<&str>,
    catalogue: &[CatalogueEntry],
) -> Option<u32> {
    let backend = drawing.map(|d| d.backend.as_str());
    // The spec pins the model for the whole set; the drawing model's own is
    // the fallback. Same precedence the request uses.
    let pinned = spec_model.unwrap_or("").trim();
    let name = if !pinned.is_empty() {
        pinned
    } else if backend == Some("comfyui") {
        drawing.map(|d| d.model.as_str()).unwrap_or("")
    } else {
        ""
    };
    let id = match backend {
        Some("llama-toolchest") => toolchest_family.unwrap_or(""),
        Some("local") | Some("lemonade") => drawing.map(|d| d.model.as_str()).unwrap_or(""),
        _ => "",
    };
    catalogue
        .iter()
        .find(|m| {
            (!id.is_empty() && m.id == id)
                || (!name.is_empty()
                    && (m.id == name
                        || (!m.filename.is_empty()
                            && (m.filename == name || name.ends_with(&m.filename)))))
        })
        .map(|m| m.native_edge)
}

/// The upscale that puts generation at the model's native edge.
///
/// Clamped at both ends: below 1 there is no generation, and above the
/// pipeline's ceiling is an allocation no consumer GPU survives. A target
/// larger than the native edge gives 1, since drawing below native is the
/// artefact case.
pub fn upscale_for_edge(target_size: u32, native_edge: u32) -> u32 {
    let target = target_size.max(1) as f64;
    let edge = native_edge.clamp(1, MAX_GENERATION_EDGE) as f64;
    ((edge / target + 0.5).floor() as u32).max(1)
}

/// Bring a spec's asset size into line with the job's.
///
/// The job decides. The upscale is set so `target_size * upscale` lands on
/// `native_edge` when that is known, and left alone when it is not. Returns
/// the spec's old size, or `None` when the sizes already agree and nothing
/// changed.
pub fn apply_job_size(
    spec: &mut AssetSpec,
    target_size: u32,
    native_edge: Option<u32>,
) -> Option<u32> {
    let from = spec.normalize.target_size;
    if from == target_size {
        return None;
    }
    if let Some(edge) = native_edge {
        spec.normalize.upscale = upscale_for_edge(target_size, edge);
    }
    spec.normalize.target_size = target_size;
    Some(from)
}

#[cfg(test)]
mod tests {
    use super::super::spec::fixtures::spec;
    use super::*;

    fn catalogue() -> Vec<CatalogueEntry> {
        let e = |id: &str, filename: &str, native_edge| CatalogueEntry {
            id: id.into(),
            filename: filename.into(),
            native_edge,
        };
        vec![
            e("sd15", "v1-5-pruned-emaonly-fp16.safetensors", 512),
            e("sdxl", "sd_xl_base_1.0.safetensors", 1024),
        ]
    }

    fn drawing(backend: &str, model: &str) -> DrawingModel {
        DrawingModel {
            name: "Image".into(),
            backend: backend.into(),
            model: model.into(),
        }
    }

    fn edge_for(spec_model: Option<&str>, d: Option<DrawingModel>) -> Option<u32> {
        native_edge_for(spec_model, d.as_ref(), None, &catalogue())
    }

    #[test]
    fn a_model_with_no_file_name_is_matched_by_id_alone() {
        let nameless = [CatalogueEntry {
            id: "ming".into(),
            filename: String::new(),
            native_edge: 1024,
        }];
        let comfy = drawing("comfyui", "mystery.safetensors");
        assert_eq!(native_edge_for(None, Some(&comfy), None, &nameless), None);
        let local = drawing("local", "ming");
        assert_eq!(
            native_edge_for(None, Some(&local), None, &nameless),
            Some(1024)
        );
    }

    #[test]
    fn puts_generation_at_the_native_resolution() {
        assert_eq!(upscale_for_edge(32, 512), 16);
        assert_eq!(upscale_for_edge(32, 1024), 32);
        assert_eq!(upscale_for_edge(64, 1024), 16);
    }

    #[test]
    fn never_returns_less_than_1() {
        assert_eq!(upscale_for_edge(2048, 512), 1);
        assert!(upscale_for_edge(0, 512) >= 1);
    }

    #[test]
    fn does_not_ask_for_more_than_the_pipeline_will_allocate() {
        assert!(upscale_for_edge(1, 999_999) <= 1024);
    }

    #[test]
    fn matches_the_checkpoint_configured_for_comfyui() {
        let d = drawing("comfyui", "sd_xl_base_1.0.safetensors");
        assert_eq!(edge_for(None, Some(d)), Some(1024));
    }

    #[test]
    fn matches_a_checkpoint_given_as_a_full_path() {
        let d = drawing("comfyui", "/models/checkpoints/sd_xl_base_1.0.safetensors");
        assert_eq!(edge_for(None, Some(d)), Some(1024));
    }

    #[test]
    fn the_spec_pinned_model_wins_over_the_configured_default() {
        let d = drawing("comfyui", "sd_xl_base_1.0.safetensors");
        let pinned = Some("v1-5-pruned-emaonly-fp16.safetensors");
        assert_eq!(edge_for(pinned, Some(d)), Some(512));
    }

    #[test]
    fn matches_a_bundled_model_by_catalogue_id() {
        assert_eq!(edge_for(None, Some(drawing("local", "sdxl"))), Some(1024));
    }

    #[test]
    fn matches_a_toolchest_instance_by_its_family() {
        let d = drawing("llama-toolchest", "whatever");
        assert_eq!(
            native_edge_for(None, Some(&d), Some("sd15"), &catalogue()),
            Some(512)
        );
    }

    #[test]
    fn returns_none_for_a_checkpoint_it_does_not_recognise() {
        let d = drawing("comfyui", "someones-pixel-mix-v4.safetensors");
        assert_eq!(edge_for(None, Some(d)), None);
    }

    #[test]
    fn returns_none_when_nothing_is_configured() {
        assert_eq!(edge_for(None, None), None);
    }

    #[test]
    fn returns_none_when_the_catalogue_is_unavailable() {
        let d = drawing("comfyui", "sd_xl_base_1.0.safetensors");
        assert_eq!(native_edge_for(None, Some(&d), None, &[]), None);
    }

    fn sized(target_size: u32, upscale: u32) -> AssetSpec {
        let mut s = spec();
        s.normalize.target_size = target_size;
        s.normalize.upscale = upscale;
        s
    }

    #[test]
    fn makes_the_spec_match_the_job_and_the_edge_follow_the_model() {
        let mut s = sized(32, 16);
        assert_eq!(apply_job_size(&mut s, 64, Some(1024)), Some(32));
        assert_eq!(s.normalize.target_size, 64);
        assert_eq!(s.normalize.upscale, 16);
    }

    #[test]
    fn keeps_the_upscale_when_the_model_is_unknown() {
        let mut s = sized(32, 16);
        apply_job_size(&mut s, 64, None);
        assert_eq!(s.normalize.upscale, 16);
    }

    #[test]
    fn changes_nothing_when_the_sizes_already_agree() {
        let mut s = sized(64, 16);
        assert_eq!(apply_job_size(&mut s, 64, Some(1024)), None);
        assert_eq!((s.normalize.target_size, s.normalize.upscale), (64, 16));
    }
}
