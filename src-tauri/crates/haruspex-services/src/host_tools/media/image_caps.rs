//! What an image model can do, kept on its entry in Settings → Image
//! generation when an image tool runs with no window.
//!
//! The window asks a model what it can do each time it is used, once its
//! probe answers, and keeps the answer (`saveImageCaps` in `route.ts`'s
//! `ready`). The prompt's list of models, the order the tools try them in
//! and Settings' own line read it from there. Here a model is asked once it
//! has answered a call, which is when the window's probe would have passed,
//! and the answer is kept the same way: the window's whole
//! `ImageBackendCapabilities` for that backend, `upscale` and `inpaint`
//! included, so nothing the window would write is lost.

use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::ImageCapabilities;
use serde_json::{json, Map, Value};

use super::image::{Entry, Env, TOOLCHEST};
use super::music::Server;

/// The window's `ImageBackendCapabilities` for `caps`, with `upscale` and
/// `inpaint` where the backend's answer has them.
pub fn caps_json(caps: &ImageCapabilities, upscale: Option<bool>, inpaint: Option<bool>) -> Value {
    let mut out = Map::new();
    out.insert("transparency".into(), json!(caps.transparency));
    out.insert("seamlessTiling".into(), json!(caps.seamless_tiling));
    out.insert("loras".into(), json!(caps.loras));
    out.insert("maxLoras".into(), json!(caps.max_loras));
    out.insert("edit".into(), json!(caps.edit));
    out.insert("maxEditImages".into(), json!(caps.max_edit_images));
    if let Some(upscale) = upscale {
        out.insert("upscale".into(), json!(upscale));
    }
    if let Some(inpaint) = inpaint {
        out.insert("inpaint".into(), json!(inpaint));
    }
    Value::Object(out)
}

/// What `entry`'s backend says it can do now, as the window's backend
/// answers `capabilities()`; `None` for a backend that isn't run here.
pub async fn current(entry: &Entry, env: &Env) -> Option<Value> {
    let cancel = CancellationToken::new();
    let caps = match entry.backend.as_str() {
        TOOLCHEST => {
            let caps = super::image::toolchest_capabilities(entry).await;
            caps_json(&caps, Some(false), None)
        }
        super::image_openrouter::OPENROUTER => {
            let caps = super::image_openrouter::capabilities_of(entry, env).await;
            caps_json(&caps, Some(false), Some(false))
        }
        super::image_lemonade::LEMONADE => {
            let caps = super::image_lemonade::capabilities_of(entry).await;
            let server = Server {
                base_url: entry.url.trim().to_string(),
                api_key: entry.api_key.clone(),
            };
            let upscaler = !server.base_url.is_empty()
                && super::image_lemonade::server_state(&server, &cancel)
                    .await
                    .is_ok_and(|state| {
                        state
                            .downloaded
                            .contains(super::image_upscale::LEMONADE_UPSCALER)
                    });
            caps_json(&caps, Some(upscaler), None)
        }
        super::image_local::LOCAL => {
            let engine = env.local.as_ref();
            let caps = super::image_local::capabilities_of(entry, engine);
            let upscale = engine.is_some_and(|e| e.can_upscale());
            caps_json(
                &caps,
                Some(upscale),
                Some(super::image_local::inpaints(entry)),
            )
        }
        super::image_comfy::COMFYUI => comfy(entry).await,
        _ => return None,
    };
    Some(caps)
}

/// A ComfyUI entry's: its workflows, edits only where the server has the
/// nodes they need (`serverEdits`), and upscaling where it has Real-ESRGAN
/// (`upscalerOf`).
async fn comfy(entry: &Entry) -> Value {
    use super::comfy_graph::{family_of, options_of, server_edits};
    let server = Server {
        base_url: entry.url.trim().to_string(),
        api_key: entry.api_key.clone(),
    };
    let lister = super::image_comfy::Lister(&server);
    let mut caps = super::image_comfy::capabilities_of(entry);
    if caps.edit && !server_edits(&lister, family_of(entry.model.trim())).await {
        caps.edit = false;
        caps.max_edit_images = 0;
    }
    // A server that won't say has none.
    let names = options_of(&lister, "UpscaleModelLoader", "model_name")
        .await
        .unwrap_or_default();
    let upscale = super::image_upscale::comfy_upscaler(&names).is_some();
    caps_json(
        &caps,
        Some(upscale),
        Some(super::image_comfy::inpaints(entry)),
    )
}

/// Ask `entry` what it can do and keep the answer on it (`saveImageCaps`),
/// unless it is what it has. Nothing is kept with no database (a test) or
/// for an entry with no id.
pub async fn keep(entry: &Entry, env: &Env) {
    let Some(db) = env.db.as_ref() else {
        return;
    };
    if entry.id.is_empty() {
        return;
    }
    let Some(caps) = current(entry, env).await else {
        return;
    };
    super::save_caps(
        db,
        env.events.as_ref(),
        ("imageModels", &entry.id),
        caps.clone(),
        |kept| *kept == caps,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_has_the_windows_shape() {
        let caps = ImageCapabilities {
            transparency: true,
            seamless_tiling: true,
            loras: false,
            max_loras: 0,
            edit: true,
            max_edit_images: 3,
        };
        assert_eq!(
            caps_json(&caps, Some(true), Some(true)),
            json!({
                "transparency": true, "seamlessTiling": true, "loras": false,
                "maxLoras": 0, "edit": true, "maxEditImages": 3,
                "upscale": true, "inpaint": true
            })
        );
        // The toolchest backend says nothing of inpainting, so neither does this.
        let toolchest = caps_json(&ImageCapabilities::default(), Some(false), None);
        assert!(toolchest.get("inpaint").is_none());
        assert_eq!(toolchest["upscale"], json!(false));
    }
}
