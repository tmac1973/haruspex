//! `edit_image` with no window.
//!
//! The window's tool (`src/lib/agent/tools/image-edit.ts`): a prompt changes
//! a picture, or combines several into one, on the first image model in
//! Settings → Image generation that can edit that many. The result keeps the
//! first picture's shape and is answered like `generate_image`'s: kept in the
//! image cache, shown to a model that sees, and saved to `path` if asked.
//!
//! `area` changes only a rectangle of the picture and `extend` grows it past
//! its edges (`_imageMask.ts`): the canvas and mask are made here
//! ([`haruspex_core::image_ops::mask`]), an area is an edit of the canvas
//! with the mask and an extend an inpaint of it, and the result is pasted
//! back through the mask, so outside it the picture is the original's on
//! every backend.
//!
//! What differs, because nobody is there:
//!
//! - the call waits for its picture, as `generate_image`'s does here.

use haruspex_core::image_ops::mask::{MaskArea, MaskExtend};
use haruspex_core::job_images::EditPicture;
use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::{json, Value};

use super::image::{
    app_env, deliver, entries_with_keys, random_seed, runs_here, Entry, ImageArgs, Inpaint, Made,
};
use super::job_images::route_drawn;
use super::{failed, prepare_save, read_picture, trimmed, HeadlessMedia};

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

/// `area` and `extend` from the call (`maskRequest`).
#[derive(Clone, Copy, Debug, Default)]
pub struct MaskRequest {
    pub area: Option<MaskArea>,
    pub extend: Option<MaskExtend>,
}

impl MaskRequest {
    fn any(&self) -> bool {
        self.area.is_some() || self.extend.is_some()
    }
}

/// Below this mean difference (0–255) where the mask allowed change, the
/// backend left that part nearly as it was (`UNCHANGED`).
const UNCHANGED: f32 = 8.0;

/// Said when the masked part came back nearly unchanged (`UNCHANGED_NOTE`).
pub const UNCHANGED_NOTE: &str = "The part that was to change came back nearly as it was, so the backend may not have made the change. Check the picture, and if so tell the user it didn’t work rather than describing what was asked for.";

/// The fractions `keys` of an object argument (`fractions`): `None` when it
/// is not given, each key 0 when missing; or why it can't be read.
fn fractions<const N: usize>(
    raw: Option<&Value>,
    keys: [&str; N],
    what: &str,
) -> Result<Option<[f32; N]>, String> {
    let raw = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) if s.is_empty() => return Ok(None),
        Some(Value::Object(o)) => o,
        Some(_) => return Err(format!("{what} must be an object.")),
    };
    let mut out = [0f32; N];
    for (slot, key) in out.iter_mut().zip(keys) {
        let n = match raw.get(key) {
            None => Some(0.0),
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
            Some(Value::Bool(b)) => Some(f64::from(u8::from(*b))),
            Some(Value::Null) => Some(0.0),
            Some(_) => None,
        };
        match n {
            Some(n) if n.is_finite() && (0.0..=1.0).contains(&n) => *slot = n as f32,
            _ => return Err(format!("{what}.{key} must be a fraction from 0 to 1.")),
        }
    }
    Ok(Some(out))
}

/// `area` and `extend` from the tool's arguments; or what's wrong with them.
pub fn mask_request(args: &Value) -> Result<MaskRequest, String> {
    let area = fractions(args.get("area"), ["x", "y", "width", "height"], "area")?;
    if area.is_some_and(|[_, _, w, h]| w == 0.0 || h == 0.0) {
        return Err("area needs a width and a height.".into());
    }
    let extend = fractions(
        args.get("extend"),
        ["left", "right", "top", "bottom"],
        "extend",
    )?;
    if extend.is_some_and(|sides| sides.iter().all(|v| *v == 0.0)) {
        return Err("extend needs at least one side greater than 0.".into());
    }
    Ok(MaskRequest {
        area: area.map(|[x, y, width, height]| MaskArea {
            x,
            y,
            width,
            height,
        }),
        extend: extend.map(|[left, right, top, bottom]| MaskExtend {
            left,
            right,
            top,
            bottom,
        }),
    })
}

/// The canvas and mask for an edit held to a mask, as PNGs, with the
/// canvas's size (`image_mask_prepare`).
pub struct Prepared {
    pub canvas: Vec<u8>,
    pub mask: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Make the canvas and mask for `source` (`prepareMasked`).
pub fn prepare(source: &[u8], mask: MaskRequest) -> Result<Prepared, String> {
    use haruspex_core::image_ops::png;
    let src = png::decode_rgba(source, "picture")?;
    let p = haruspex_core::image_ops::mask::prepare(&src, mask.area, mask.extend)?;
    let (width, height) = p.canvas.dimensions();
    let mut mask_png = Vec::new();
    ::image::DynamicImage::ImageLuma8(p.mask)
        .write_to(
            &mut std::io::Cursor::new(&mut mask_png),
            ::image::ImageFormat::Png,
        )
        .map_err(|e| format!("Could not encode the mask: {e}"))?;
    Ok(Prepared {
        canvas: png::encode_rgba(&p.canvas, "canvas")?,
        mask: mask_png,
        width,
        height,
    })
}

/// The edit pasted over the canvas through its mask (`finishMasked`), and how
/// much it changed where the mask allowed (`maskedChange`).
pub fn finish(edited: &[u8], prepared: &Prepared) -> Result<(Vec<u8>, f32), String> {
    use haruspex_core::image_ops::{mask, png};
    let canvas = png::decode_rgba(&prepared.canvas, "canvas")?;
    let held = png::decode(&prepared.mask, "mask")?.to_luma8();
    let edited = png::decode_rgba(edited, "edited picture")?;
    let change = mask::masked_change(&canvas, &edited, &held);
    let out = mask::composite(&canvas, &edited, &held);
    Ok((png::encode_rgba(&out, "edited picture")?, change))
}

/// The request for an edit held to a mask, drawn over the prepared canvas
/// (`maskedRequest`): an extend is an inpaint of the canvas, painting the new
/// strips from the prompt; an area alone is an edit of it, with the mask.
fn masked_args(mut call: ImageArgs, mask: MaskRequest, prepared: &Prepared) -> ImageArgs {
    let (width, height) = edit_size(prepared.width, prepared.height);
    call.width = width;
    call.height = height;
    if mask.extend.is_some() {
        call.edit = Vec::new();
        call.inpaint = Some(Inpaint {
            canvas: prepared.canvas.clone(),
            mask: prepared.mask.clone(),
        });
    } else {
        let others = call.edit.split_off(1.min(call.edit.len()));
        call.edit = std::iter::once(EditPicture {
            name: "canvas.png".into(),
            bytes: prepared.canvas.clone(),
        })
        .chain(others)
        .collect();
        call.mask = Some(prepared.mask.clone());
    }
    call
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
    let all = entries_with_keys(&media.db).await;
    if let Some(why) = too_many(refs.len(), max_edit_pictures(&all)) {
        return failed(why);
    }
    let mask = match mask_request(args) {
        Ok(mask) => mask,
        Err(e) => return failed(e),
    };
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

    let image_dir = match media.host.image_dir() {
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
        mask: None,
        inpaint: None,
    };
    let env = app_env(&media.host, &media.db);
    let alt = alt_of(&prompt);
    if let Some(place) = super::image_task::place(media, args, ctx) {
        if let Some(why) = super::image_task::unknown_model(media, args) {
            return failed(why);
        }
        let job = json!({
            "op": "draw",
            "request": { "prompt": prompt, "width": width, "height": height, "seed": null },
            "alt": alt,
            "verb": "Edited",
        });
        let spec = super::image_task::spec(job, target.as_ref(), ctx, &call.model);
        let label = format!("Editing: {}", prompt.chars().take(60).collect::<String>());
        return super::image_task::start(
            media,
            ctx,
            place,
            (&label, spec),
            target,
            move |run| async move {
                let (made, size) = make(call, mask, &all, &env, &run.cancel).await?;
                Ok(super::image_task::Finished::drawn(
                    made, size, &alt, "Edited",
                ))
            },
        );
    }
    let editing = make(call, mask, &all, &env, &ctx.cancel);
    match crate::host_tools::progress::ticking("Editing", editing).await {
        Ok((made, size)) => deliver(media, ctx, &made, size, &alt, "Edited", target.as_ref()).await,
        Err(e) => failed(format!("Could not edit it: {e}")),
    }
}

/// The edit, held to the mask when it has one; the picture and its size.
async fn make(
    call: ImageArgs,
    mask: MaskRequest,
    all: &[Entry],
    env: &super::image::Env,
    cancel: &haruspex_core::inference::CancellationToken,
) -> Result<(Made, (u32, u32)), String> {
    if mask.any() {
        return edit_masked(call, mask, all, env, cancel).await;
    }
    let (width, height) = (call.width, call.height);
    let made: Made = route_drawn(all, &call, random_seed(), cancel, env)
        .await
        .map_err(|e| e.message)?
        .0
        .made;
    // The size it came back at, which a backend may round.
    let size = image::ImageReader::new(std::io::Cursor::new(&made.bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .unwrap_or((width, height));
    Ok((made, size))
}

/// An edit held to a mask: only part of the picture changes (`editMasked`).
async fn edit_masked(
    call: ImageArgs,
    mask: MaskRequest,
    all: &[Entry],
    env: &super::image::Env,
    cancel: &haruspex_core::inference::CancellationToken,
) -> Result<(Made, (u32, u32)), String> {
    let source = call.edit[0].bytes.clone();
    let prepared = tokio::task::spawn_blocking(move || prepare(&source, mask))
        .await
        .map_err(|e| e.to_string())??;
    let call = masked_args(call, mask, &prepared);
    let mut made: Made = route_drawn(all, &call, random_seed(), cancel, env)
        .await
        .map_err(|e| e.message)?
        .0
        .made;
    let size = (prepared.width, prepared.height);
    let edited = std::mem::take(&mut made.bytes);
    let (bytes, change) = tokio::task::spawn_blocking(move || finish(&edited, &prepared))
        .await
        .map_err(|e| e.to_string())
        .and_then(|done| done)?;
    made.bytes = bytes;
    // A model shown a picture that didn't change still tends to describe the
    // change it asked for (#703), so say so when the masked part barely moved.
    if change < UNCHANGED {
        made.notes.push(UNCHANGED_NOTE.to_string());
    }
    Ok((made, size))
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

    #[test]
    fn says_what_is_wrong_with_an_area_before_drawing() {
        for (args, said) in [
            (
                json!({ "area": { "x": 0.5, "y": 0, "width": 2, "height": 1 } }),
                "area.width must be a fraction from 0 to 1.",
            ),
            (
                json!({ "area": { "x": 0, "y": 0, "width": 0, "height": 1 } }),
                "area needs a width and a height.",
            ),
            (json!({ "area": "top half" }), "area must be an object."),
            (
                json!({ "extend": { "left": 0 } }),
                "extend needs at least one side greater than 0.",
            ),
            (
                json!({ "extend": { "right": 3 } }),
                "extend.right must be a fraction from 0 to 1.",
            ),
        ] {
            assert_eq!(mask_request(&args).unwrap_err(), said);
        }
        let none = mask_request(&json!({ "area": null, "extend": "" })).unwrap();
        assert!(!none.any());
        let grow = mask_request(&json!({ "extend": { "left": 0.25, "right": "0.25" } })).unwrap();
        let e = grow.extend.unwrap();
        assert_eq!((e.left, e.right, e.top, e.bottom), (0.25, 0.25, 0.0, 0.0));
        assert!(grow.area.is_none());
    }

    fn call(pictures: usize) -> ImageArgs {
        ImageArgs {
            prompt: "make the sky red".into(),
            width: 0,
            height: 0,
            transparent: false,
            path: String::new(),
            overwrite: false,
            model: String::new(),
            negative_prompt: String::new(),
            checkpoint: String::new(),
            sampler: None,
            loras: Vec::new(),
            seamless: false,
            edit: (0..pictures)
                .map(|i| EditPicture {
                    name: format!("p{i}.png"),
                    bytes: vec![i as u8],
                })
                .collect(),
            mask: None,
            inpaint: None,
        }
    }

    fn prepared() -> Prepared {
        Prepared {
            canvas: vec![1],
            mask: vec![2],
            width: 2400,
            height: 1200,
        }
    }

    #[test]
    fn an_area_edits_the_canvas_with_its_mask_sized_from_the_canvas() {
        let area = mask_request(&json!({ "area": { "x": 0, "y": 0, "width": 1, "height": 0.4 } }))
            .unwrap();
        let args = masked_args(call(2), area, &prepared());
        assert_eq!((args.width, args.height), (1456, 720));
        let names: Vec<&str> = args.edit.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["canvas.png", "p1.png"]);
        assert_eq!(args.edit[0].bytes, [1]);
        assert_eq!(args.mask.as_deref(), Some(&[2u8][..]));
        assert!(args.inpaint.is_none());
    }

    #[test]
    fn an_extend_inpaints_the_canvas_rather_than_editing_it() {
        let grow = mask_request(&json!({ "extend": { "left": 0.25, "right": 0.25 } })).unwrap();
        let args = masked_args(call(1), grow, &prepared());
        assert!(args.edit.is_empty() && args.mask.is_none());
        assert_eq!(
            args.inpaint,
            Some(Inpaint {
                canvas: vec![1],
                mask: vec![2]
            })
        );
        assert_eq!((args.width, args.height), (1456, 720));
    }

    fn png(w: u32, h: u32, c: [u8; 4]) -> Vec<u8> {
        let img = ::image::RgbaImage::from_pixel(w, h, ::image::Rgba(c));
        haruspex_core::image_ops::png::encode_rgba(&img, "test").unwrap()
    }

    #[test]
    fn the_edit_is_held_to_its_mask_and_a_flat_one_is_measured_as_unchanged() {
        let source = png(64, 32, [10, 20, 30, 255]);
        let area = mask_request(&json!({ "area": { "x": 0, "y": 0, "width": 0.5, "height": 1 } }))
            .unwrap();
        let p = prepare(&source, area).unwrap();
        assert_eq!((p.width, p.height), (64, 32));

        // The same picture back: nothing changed where it might.
        let (_, change) = finish(&source, &p).unwrap();
        assert!(change < UNCHANGED);

        // A red picture back, at another size: red only in the left half.
        let (out, change) = finish(&png(32, 16, [250, 0, 0, 255]), &p).unwrap();
        assert!(change > 40.0);
        let out = haruspex_core::image_ops::png::decode_rgba(&out, "out").unwrap();
        assert_eq!(out.dimensions(), (64, 32));
        assert_eq!(out.get_pixel(1, 16).0, [250, 0, 0, 255]);
        assert_eq!(out.get_pixel(63, 16).0, [10, 20, 30, 255]);

        let grow = mask_request(&json!({ "extend": { "right": 0.5 } })).unwrap();
        assert_eq!(prepare(&source, grow).unwrap().width, 96);
    }
}
