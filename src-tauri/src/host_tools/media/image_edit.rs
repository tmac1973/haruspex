//! `edit_image` with no window.
//!
//! The window's tool (`src/lib/agent/tools/image-edit.ts`): a prompt changes
//! a picture, or combines several into one, on the first image model in
//! Settings → Image generation that can edit that many. The result keeps the
//! first picture's shape and is answered like `generate_image`'s: kept in the
//! image cache, shown to a model that sees, and saved to `path` if asked.
//!
//! What differs, because nobody is there:
//!
//! - a picture is named by its `haruspex-img:` URL or a file in the working
//!   folder: "attached" pictures are the window's;
//! - `area` and `extend` (only part of the picture changes, or it grows past
//!   its edges) need the window, which holds the mask step;
//! - the call waits for its picture, as `generate_image`'s does here.

use haruspex_core::job_images::EditPicture;
use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::Value;

use super::image::{
    app_env, deliver, entries_with_keys, random_seed, runs_here, Entry, ImageArgs, Made,
};
use super::job_images::route_drawn;
use super::{failed, prepare_save, read_picture, trimmed, HeadlessMedia, NEEDS_WINDOW};

/// A model no probe has answered for counts as taking this many pictures
/// (`UNPROBED_EDIT_PICTURES`), so a list nobody has probed still offers editing.
const UNPROBED_EDIT_PICTURES: u32 = 4;

/// About a megapixel, the size the edit models were trained at.
const EDIT_AREA: f64 = 1024.0 * 1024.0;

/// The most pictures one edit can combine on any image model that is on and
/// runs here; 0 when none can edit (`maxEditPictures`).
pub fn max_edit_pictures(all: &[Entry]) -> u32 {
    all.iter()
        .filter(|e| !e.disabled && runs_here(&e.backend))
        .map(|e| match &e.caps {
            None => UNPROBED_EDIT_PICTURES,
            Some(caps) if caps.edit => caps.max_edit_images.max(1),
            Some(_) => 0,
        })
        .max()
        .unwrap_or(0)
}

/// The size to edit a `width`×`height` picture at (`editSize`): its shape, at
/// most about a megapixel and never larger than it is, in multiples of 16.
pub fn edit_size(width: u32, height: u32) -> (u32, u32) {
    let (w, h) = (f64::from(width), f64::from(height));
    let scale = (EDIT_AREA / (w * h)).sqrt().min(1.0);
    let fit = |n: f64| (((n * scale) / 16.0).round() * 16.0).max(256.0) as u32;
    (fit(w), fit(h))
}

/// The picture references asked for: `image`, then `also` (`refsOf`).
fn refs_of(args: &Value) -> Vec<String> {
    let also: Vec<String> = match args.get("also") {
        Some(Value::Array(items)) => items.iter().map(|v| trimmed(Some(v)).to_string()).collect(),
        Some(one) => vec![trimmed(Some(one)).to_string()],
        None => Vec::new(),
    };
    std::iter::once(trimmed(args.get("image")).to_string())
        .chain(also)
        .filter(|r| !r.is_empty())
        .collect()
}

/// Why `count` pictures are more than any image model combines, or `None`
/// (`tooManyPictures`). With none able to edit, the router says what can.
fn too_many(count: usize, most: u32) -> Option<String> {
    if most == 0 || u32::try_from(count).is_ok_and(|n| n <= most) {
        return None;
    }
    let s = if most == 1 { "" } else { "s" };
    Some(format!(
        "edit_image combines at most {most} picture{s} with the image models in Settings → Image generation."
    ))
}

/// A mask the call asked for, which only the window can make.
fn masked(args: &Value) -> bool {
    ["area", "extend"]
        .iter()
        .any(|k| args.get(*k).is_some_and(|v| !v.is_null()))
}

/// The prompt's first 60 characters, as the window's alt text.
fn alt_of(prompt: &str) -> String {
    prompt.chars().take(60).collect()
}

pub async fn run(media: &HeadlessMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let prompt = trimmed(args.get("prompt")).to_string();
    if prompt.is_empty() {
        return failed("edit_image needs a \"prompt\" saying what to change.");
    }
    let refs = refs_of(args);
    if refs.is_empty() {
        return failed("edit_image needs an \"image\".");
    }
    if masked(args) {
        return failed(format!(
            "Changing only part of a picture, or growing it past its edges, {NEEDS_WINDOW}. Without area and extend, the whole picture is edited."
        ));
    }
    let all = entries_with_keys(&media.db).await;
    if let Some(why) = too_many(refs.len(), max_edit_pictures(&all)) {
        return failed(why);
    }
    let path = trimmed(args.get("path"));
    if !path.is_empty() && !path.to_lowercase().ends_with(".png") {
        return failed("path must end in .png.");
    }
    let overwrite = args.get("overwrite").and_then(Value::as_bool) == Some(true);
    let target = if path.is_empty() {
        None
    } else {
        match prepare_save(ctx, path, overwrite) {
            Ok(target) => Some(target),
            Err(e) => return failed(e),
        }
    };

    let image_dir = match crate::image_cache::cache_dir(&media.app) {
        Ok(dir) => dir,
        Err(e) => return failed(format!("Could not edit it: {e}")),
    };
    let mut pictures = Vec::new();
    let mut first = (0, 0);
    for (i, reference) in refs.iter().enumerate() {
        let what = if i == 0 {
            "image".to_string()
        } else {
            format!("also[{}]", i - 1)
        };
        match read_picture(reference, &what, ctx, &media.db, &image_dir) {
            Ok(picture) => {
                if i == 0 {
                    first = (picture.width, picture.height);
                }
                pictures.push(EditPicture {
                    name: picture.name,
                    bytes: picture.bytes,
                });
            }
            Err(e) => return failed(e),
        }
    }

    let (width, height) = edit_size(first.0, first.1);
    let call = ImageArgs {
        prompt: prompt.clone(),
        width,
        height,
        transparent: false,
        path: path.to_string(),
        overwrite,
        model: trimmed(args.get("model")).to_string(),
        negative_prompt: String::new(),
        checkpoint: String::new(),
        sampler: None,
        loras: Vec::new(),
        seamless: false,
        edit: pictures,
    };
    let env = app_env(&media.app, &media.db);
    let made: Made = match route_drawn(&all, &call, random_seed(), &ctx.cancel, &env).await {
        Ok((drawn, _)) => drawn.made,
        Err(e) => return failed(format!("Could not edit it: {}", e.message)),
    };
    // The size it came back at, which a backend may round.
    let size = image::ImageReader::new(std::io::Cursor::new(&made.bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .unwrap_or((width, height));
    deliver(
        media,
        ctx,
        &made,
        size,
        &alt_of(&prompt),
        "Edited",
        target.as_ref(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::job_images::ImageCapabilities;
    use serde_json::json;

    #[test]
    fn an_edit_keeps_the_shape_at_about_a_megapixel() {
        assert_eq!(edit_size(1024, 1024), (1024, 1024));
        assert_eq!(edit_size(4000, 3000), (1184, 880));
        // Never larger than it is, nor smaller than 256.
        assert_eq!(edit_size(640, 480), (640, 480));
        assert_eq!(edit_size(100, 100), (256, 256));
    }

    #[test]
    fn the_pictures_are_the_image_then_also() {
        assert_eq!(
            refs_of(&json!({ "image": " a.png ", "also": ["b.png", ""] })),
            ["a.png", "b.png"]
        );
        assert_eq!(
            refs_of(&json!({ "image": "a.png", "also": "b.png" })),
            ["a.png", "b.png"]
        );
        assert!(refs_of(&json!({})).is_empty());
        assert!(masked(&json!({ "area": { "x": 0 } })));
        assert!(!masked(&json!({ "area": null })));
    }

    #[test]
    fn the_most_pictures_is_the_ablest_models() {
        let with = |backend: &str, caps: Option<(bool, u32)>| Entry {
            name: "M".into(),
            backend: backend.into(),
            caps: caps.map(|(edit, max_edit_images)| ImageCapabilities {
                edit,
                max_edit_images,
                ..ImageCapabilities::default()
            }),
            ..Entry::default()
        };
        assert_eq!(max_edit_pictures(&[]), 0);
        assert_eq!(max_edit_pictures(&[with("comfyui", Some((false, 0)))]), 0);
        assert_eq!(
            max_edit_pictures(&[
                with("comfyui", Some((true, 3))),
                with("local", Some((true, 1)))
            ]),
            3
        );
        // One no probe has answered for may take four.
        assert_eq!(max_edit_pictures(&[with("comfyui", None)]), 4);
        // A model only the window runs doesn't count here.
        assert_eq!(max_edit_pictures(&[with("forge", None)]), 0);
        assert_eq!(too_many(2, 1).unwrap(), "edit_image combines at most 1 picture with the image models in Settings → Image generation.");
        assert!(too_many(3, 3).is_none() && too_many(5, 0).is_none());
    }
}
