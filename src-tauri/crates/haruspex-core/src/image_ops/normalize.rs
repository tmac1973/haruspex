//! The mechanical coherence pass: key, crop, quantize, downscale, outline.
//!
//! The order is load-bearing and asserted by tests.
//!
//! An image that arrives with real alpha — a model asked for transparency —
//! skips the key entirely: there is no backdrop to remove, and what sits under
//! its transparent pixels is arbitrary colour a key could mistake for one.
//!
//! Keying comes first: keying after quantizing would snap the background into
//! the palette, where it can never be removed. Outlining comes last:
//! outlining before downscaling would give a border a fraction of a pixel
//! wide.
//!
//! Quantizing BEFORE downscaling is the non-obvious one, and it is what makes
//! the output legible. `downscale_integer` takes the modal colour of each
//! source cell, which is exactly right for pixel art and degenerates on a
//! photograph: every one of a cell's thousand pixels is a slightly different
//! colour, so there is no mode and the "most common" colour is whichever
//! happened to be scanned first. Quantizing at full resolution first leaves at
//! most `palette_size` distinct colours per cell, so the mode is real and the
//! downscale picks what actually dominates. Measured on SDXL output: crossed
//! swords went from a broken X to legible, and an apple from two stray dots to
//! an apple.

use image::{Rgba, RgbaImage};

use super::palette::{extract_palette, quantize_to};
use super::profile::{
    effective_profile, is_background, pack, rgba, AssetKind, Background, NormalizeProfile,
    BORDER_DOMINANCE,
};
use super::stats::{entropy_bits, ImageStats};
use super::tiling::seam_ratio;

/// Remove the background: every pixel within `tolerance` of the key colour
/// that is CONNECTED TO THE BORDER.
///
/// A threshold, not a matte. The prompt asks the model for a flat background
/// of exactly this colour, which makes removal deterministic, fast, and
/// testable against a fixture — none of which is true of a segmentation model.
///
/// The connectivity is the part that was learned the hard way. Keying every
/// matching pixel globally punches holes through the subject whenever the
/// model uses the key colour as a DESIGN colour, and it does: the isolation
/// prompt names the colour three times to get a flat backdrop, and SDXL
/// duly rendered a magenta symbol on the face of a gold coin. Globally keyed,
/// that asset ships with a hole through the middle of it.
///
/// A background is the region the subject sits ON, which is reachable from
/// the edge of the frame. So this floods inward from the border and stops at
/// the subject's outline.
///
/// The deliberate trade-off: a key-coloured region fully ENCLOSED by the
/// subject is kept. At these sizes a design detail in the key colour is far
/// more likely than a genuine see-through hole, and the failure modes are not
/// symmetric — a kept detail is quantized into the palette and looks like the
/// art, while a wrongly removed one is a hole nothing can repair later.
pub fn chroma_key(img: &mut RgbaImage, key: u32, bg: &Background) {
    let k = rgba(key);
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return;
    }
    let idx = |x: u32, y: u32| (y * w + x) as usize;
    let mut seen = vec![false; (w * h) as usize];
    let mut stack: Vec<(u32, u32)> = Vec::new();

    // Seed from every border pixel that is already background-coloured.
    let seed = |x: u32, y: u32, seen: &mut Vec<bool>, stack: &mut Vec<(u32, u32)>| {
        if seen[idx(x, y)] {
            return;
        }
        let px = img.get_pixel(x, y).0;
        if px[3] != 0 && is_background(px, k, bg) {
            seen[idx(x, y)] = true;
            stack.push((x, y));
        }
    };
    for x in 0..w {
        seed(x, 0, &mut seen, &mut stack);
        seed(x, h - 1, &mut seen, &mut stack);
    }
    for y in 0..h {
        seed(0, y, &mut seen, &mut stack);
        seed(w - 1, y, &mut seen, &mut stack);
    }

    // Flood inward. Four-connected: a diagonal leak would let the background
    // slip through a one-pixel gap in an outline, which at 32px is most of
    // them.
    while let Some((x, y)) = stack.pop() {
        img.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
        let visit = |nx: u32, ny: u32, seen: &mut Vec<bool>, stack: &mut Vec<(u32, u32)>| {
            if seen[idx(nx, ny)] {
                return;
            }
            let px = img.get_pixel(nx, ny).0;
            if px[3] != 0 && is_background(px, k, bg) {
                seen[idx(nx, ny)] = true;
                stack.push((nx, ny));
            }
        };
        if x > 0 {
            visit(x - 1, y, &mut seen, &mut stack);
        }
        if x + 1 < w {
            visit(x + 1, y, &mut seen, &mut stack);
        }
        if y > 0 {
            visit(x, y - 1, &mut seen, &mut stack);
        }
        if y + 1 < h {
            visit(x, y + 1, &mut seen, &mut stack);
        }
    }
}

/// Fraction of pixels that are not fully transparent.
fn opaque_fraction(img: &RgbaImage) -> f32 {
    let total = (img.width() * img.height()) as f32;
    if total == 0.0 {
        return 0.0;
    }
    img.pixels().filter(|p| p.0[3] != 0).count() as f32 / total
}

/// The colour covering most of the image border, if one clearly dominates.
///
/// Returns `None` when no colour holds at least [`BORDER_DOMINANCE`] of the
/// border — a subject that fills the frame has no background to find, and
/// keying its own edge colour would eat the subject.
pub fn dominant_border_color(img: &RgbaImage, bg: &Background) -> Option<u32> {
    let (w, h) = img.dimensions();
    if w < 2 || h < 2 {
        return None;
    }
    let mut border: Vec<[u8; 4]> = Vec::new();
    for x in 0..w {
        border.push(img.get_pixel(x, 0).0);
        border.push(img.get_pixel(x, h - 1).0);
    }
    for y in 1..h.saturating_sub(1) {
        border.push(img.get_pixel(0, y).0);
        border.push(img.get_pixel(w - 1, y).0);
    }
    let total = border.len() as f32;
    // Cluster by the SAME test the key will use, so "dominant" means "would
    // be removed together". Clustering on distance while keying on hue would
    // reject a lit backdrop as incoherent and then have been able to remove
    // it perfectly.
    let mut best: Option<(u32, f32)> = None;
    for candidate in &border {
        let n = border
            .iter()
            .filter(|c| is_background(**c, *candidate, bg))
            .count() as f32;
        if best.is_none_or(|(_, b)| n > b) {
            best = Some((pack(*candidate), n));
        }
    }
    best.filter(|(_, n)| n / total >= BORDER_DOMINANCE)
        .map(|(c, _)| c)
}

/// Fraction of fully transparent pixels above which an image is taken to carry
/// its own background.
///
/// Well below anything a real cut-out produces — the worst transparent sheet
/// measured was 53% clear — and well above what a keyed SD image has before
/// keying, which is none.
pub const CARRIES_ALPHA_FLOOR: f32 = 0.05;

/// Does this image already have a transparent background?
pub fn carries_alpha(img: &RgbaImage) -> bool {
    let total = (img.width() as usize * img.height() as usize).max(1);
    let clear = img.pixels().filter(|p| p.0[3] < 8).count();
    clear as f32 / total as f32 > CARRIES_ALPHA_FLOOR
}

/// Make every pixel fully opaque or fully transparent, and blank the colour of
/// the transparent ones.
///
/// Pixel art has no soft edge, and everything after this treats alpha 0 as
/// "not there": the modal downscale keys on it, quantization keeps alpha
/// as-is, so a pixel at alpha 60 would survive into the output as a
/// translucent fringe.
///
/// Done at full resolution, before the modal downscale rather than after: the
/// downscale votes, it does not average, so there is no blending for a later
/// threshold to tidy up — a soft pixel would simply be a vote for a colour
/// that is neither the subject nor the background.
///
/// The colour under alpha 0 is zeroed because it is not nothing: Qwen-Image
/// leaves purple there and Ming-Image grey, and anything that reads RGB
/// without checking alpha — a palette, a border-colour guess — would see it.
pub fn harden_alpha(img: &mut RgbaImage, threshold: u8) {
    for p in img.pixels_mut() {
        if p.0[3] < threshold {
            p.0 = [0, 0, 0, 0];
        } else {
            p.0[3] = 255;
        }
    }
}

/// Remove opaque islands far smaller than the largest one.
///
/// Keying is never perfect: a few pixels of background survive in the corners,
/// and a few specks of subject-coloured noise survive in the background. Those
/// specks cost nothing on their own and wreck the crop that follows — the
/// bounding box of "all opaque pixels" becomes the whole frame, so a sword
/// that should fill 32px is reduced to a smudge in one corner with the rest
/// of the image empty. Measured on real output: an SDXL sword at 8.7% alpha
/// cropped to nothing useful until the specks went.
///
/// A component survives if it is at least `min_fraction` of the largest one.
/// Relative rather than absolute, because a subject may legitimately be small
/// and still be the only thing there.
pub fn despeckle(img: &mut RgbaImage, min_fraction: f32) {
    let (w, h) = img.dimensions();
    let mut label = vec![u32::MAX; (w * h) as usize];
    let mut sizes: Vec<u32> = Vec::new();
    let idx = |x: u32, y: u32| (y * w + x) as usize;

    for y in 0..h {
        for x in 0..w {
            if img.get_pixel(x, y).0[3] == 0 || label[idx(x, y)] != u32::MAX {
                continue;
            }
            let id = sizes.len() as u32;
            let mut n = 0u32;
            let mut stack = vec![(x, y)];
            label[idx(x, y)] = id;
            while let Some((cx, cy)) = stack.pop() {
                n += 1;
                let neighbours = [
                    (cx.wrapping_sub(1), cy),
                    (cx + 1, cy),
                    (cx, cy.wrapping_sub(1)),
                    (cx, cy + 1),
                ];
                for (nx, ny) in neighbours {
                    if nx >= w || ny >= h {
                        continue;
                    }
                    if img.get_pixel(nx, ny).0[3] == 0 || label[idx(nx, ny)] != u32::MAX {
                        continue;
                    }
                    label[idx(nx, ny)] = id;
                    stack.push((nx, ny));
                }
            }
            sizes.push(n);
        }
    }

    let Some(&largest) = sizes.iter().max() else {
        return;
    };
    let floor = (largest as f32 * min_fraction).max(1.0);
    for y in 0..h {
        for x in 0..w {
            let l = label[idx(x, y)];
            if l != u32::MAX && (sizes[l as usize] as f32) < floor {
                img.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            }
        }
    }
}

/// Tightest box around the opaque pixels, expanded by `margin`.
pub fn crop_to_content(img: &RgbaImage, margin: u32) -> Result<RgbaImage, String> {
    let (w, h) = img.dimensions();
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for (x, y, p) in img.enumerate_pixels() {
        if p.0[3] == 0 {
            continue;
        }
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    if min_x > max_x {
        // Every pixel was keyed out. An error, not a zero-size crop: the
        // caller needs to know it has a blank image, not a malformed one.
        return Err("Nothing left after removing the background — the image is empty.".into());
    }
    let x0 = min_x.saturating_sub(margin);
    let y0 = min_y.saturating_sub(margin);
    let x1 = (max_x + margin).min(w - 1);
    let y1 = (max_y + margin).min(h - 1);
    Ok(image::imageops::crop_imm(img, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image())
}

/// Centre `img` on a transparent square whose side is a multiple of `target`.
///
/// A square so one downscale factor serves both axes — padding each axis to
/// its own multiple would give different factors and silently change the
/// aspect ratio of anything not already square.
fn pad_to_square_multiple(img: &RgbaImage, target: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let longest = w.max(h).max(1);
    let side = longest.div_ceil(target.max(1)) * target.max(1);
    let mut out = RgbaImage::from_pixel(side, side, Rgba([0, 0, 0, 0]));
    let ox = (side - w) / 2;
    let oy = (side - h) / 2;
    for (x, y, p) in img.enumerate_pixels() {
        out.put_pixel(x + ox, y + oy, *p);
    }
    out
}

/// Downscale to `target` square by an exact integer factor, taking the MODAL
/// colour of each cell.
///
/// Modal, not mean. Averaging is what turns pixel art into mush: it invents
/// colours that are in no palette and blurs every hard edge the outline pass
/// is about to try to find.
///
/// This assumes its input is already blocky, which is why `normalize`
/// quantizes before calling it. Given continuous-tone input there is no mode
/// to find and the result is arbitrary point-sampling.
pub fn downscale_integer(img: &RgbaImage, target: u32) -> RgbaImage {
    let target = target.max(1);
    let padded = pad_to_square_multiple(img, target);
    let side = padded.width();
    let factor = (side / target).max(1);
    let mut out = RgbaImage::from_pixel(target, target, Rgba([0, 0, 0, 0]));
    let mut counts: Vec<(u32, u32)> = Vec::with_capacity((factor * factor) as usize);
    for cy in 0..target {
        for cx in 0..target {
            counts.clear();
            for y in 0..factor {
                for x in 0..factor {
                    let p = padded.get_pixel(cx * factor + x, cy * factor + y);
                    // Fully transparent pixels collapse to one key, so a mostly
                    // empty cell resolves to empty rather than to whatever
                    // colour happened to sit behind the alpha.
                    let key = if p.0[3] == 0 { 0 } else { pack(p.0) };
                    match counts.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, n)) => *n += 1,
                        None => counts.push((key, 1)),
                    }
                }
            }
            if let Some((key, _)) = counts.iter().copied().max_by_key(|(_, n)| *n) {
                out.put_pixel(
                    cx,
                    cy,
                    Rgba(if key == 0 { [0, 0, 0, 0] } else { rgba(key) }),
                );
            }
        }
    }
    out
}

/// Dilate the silhouette into a border of exactly `width` pixels.
///
/// The cheapest art direction available, and it does more for making unrelated
/// sprites look like one set than anything else in this file.
pub fn normalize_outline(img: &mut RgbaImage, color: u32, width: u32) {
    let c = rgba(color);
    let (w, h) = img.dimensions();
    for _ in 0..width {
        let mut edges: Vec<(u32, u32)> = Vec::new();
        for y in 0..h {
            for x in 0..w {
                if img.get_pixel(x, y).0[3] != 0 {
                    continue;
                }
                let touching = [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ]
                .iter()
                .any(|&(nx, ny)| nx < w && ny < h && img.get_pixel(nx, ny).0[3] != 0);
                if touching {
                    edges.push((x, y));
                }
            }
        }
        if edges.is_empty() {
            break;
        }
        for (x, y) in edges {
            img.put_pixel(x, y, Rgba(c));
        }
    }
}

/// Run the whole pass for one asset kind.
///
/// Returns the normalized image and the statistics the quality gate needs.
/// The stats come from here rather than from a later re-measurement because
/// palette distance is only knowable during quantization; afterwards every
/// pixel is in the palette by construction and the evidence is gone.
pub fn normalize(
    img: &RgbaImage,
    profile: &NormalizeProfile,
    kind: AssetKind,
) -> Result<(RgbaImage, ImageStats), String> {
    let p = effective_profile(profile, kind);
    let mut work = img.clone();
    let keyed = !carries_alpha(&work);
    harden_alpha(&mut work, p.alpha_threshold());

    if keyed {
        key_background(&mut work, &p);
    }
    if p.crop.enabled {
        // Before cropping, not after: the specks are what break the crop.
        despeckle(&mut work, p.crop.min_island_fraction);
        work = crop_to_content(&work, p.crop.margin)?;
    }
    // The backdrop is gone by now, keyed or the image's own alpha, so a
    // key-coloured pixel still standing is the art's (see `chroma_key`).
    // Leaving it out of the palette snapped it to a far entry and counted it
    // off-style: a sprite with magenta in it failed `palette_distance`
    // against its own palette.
    let palette = if p.palette.is_empty() {
        extract_palette(&work, p.palette_size, None)
    } else {
        p.palette.clone()
    };
    let palette_distance = quantize_to(&mut work, &palette);
    work = downscale_integer(&work, p.target_size);

    if p.outline.enabled {
        normalize_outline(&mut work, p.outline.color, p.outline.width);
    }

    let stats = ImageStats {
        alpha: opaque_fraction(&work),
        entropy: entropy_bits(&work),
        palette_distance,
        keyed: Some(keyed),
        seam: (kind == AssetKind::Texture).then(|| seam_ratio(&work)),
    };
    Ok((work, stats))
}

/// Remove a backdrop the image was generated on.
fn key_background(work: &mut RgbaImage, p: &NormalizeProfile) {
    // The configured key first; the border when that did not do the job.
    //
    // "Did not do the job" is measured against the same threshold the quality
    // gate uses for "the background was never removed", not against "removed
    // nothing at all". An earlier version tried the fallback only when the key
    // matched zero pixels, and a handful of stray hits — a few background-hued
    // pixels inside the subject — were enough to suppress the border detection
    // that was doing all the actual work. Two of three SDXL sprites came out
    // fully opaque because of it.
    chroma_key(work, p.background.color, &p.background);
    if p.background.auto_detect && opaque_fraction(work) > p.checks.alpha_max {
        if let Some(found) = dominant_border_color(work, &p.background) {
            chroma_key(work, found, &p.background);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::profile::{pack, Background, Crop, Outline, DEFAULT_ALPHA_THRESHOLD};
    use super::*;

    const KEY: u32 = 0xFF_00_FF_FF;

    fn keyed(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba(rgba(KEY)))
    }

    fn block(img: &mut RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32, c: [u8; 4]) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                img.put_pixel(x, y, Rgba(c));
            }
        }
    }

    #[test]
    fn keying_keeps_a_key_coloured_detail_enclosed_by_the_subject() {
        // The bug this exists for. The isolation prompt names the key colour
        // three times to get a flat backdrop, and a model will happily use it
        // as a design colour too: SDXL put a magenta symbol on the face of a
        // gold coin. Keyed globally, that asset ships with a hole through the
        // middle of it.
        let bg = NormalizeProfile::default().background;
        let mut img = RgbaImage::from_pixel(16, 16, Rgba(rgba(bg.color)));
        // A solid subject covering the middle.
        for y in 4..12 {
            for x in 4..12 {
                img.put_pixel(x, y, Rgba([200, 170, 40, 255]));
            }
        }
        // A detail inside it, in the key colour.
        img.put_pixel(7, 7, Rgba(rgba(bg.color)));
        img.put_pixel(8, 7, Rgba(rgba(bg.color)));

        chroma_key(&mut img, bg.color, &bg);

        assert_eq!(img.get_pixel(0, 0).0[3], 0, "the backdrop must go");
        assert_eq!(img.get_pixel(5, 5).0[3], 255, "the subject must stay");
        assert_ne!(
            img.get_pixel(7, 7).0[3],
            0,
            "an enclosed detail in the key colour must not be punched out"
        );
    }

    #[test]
    fn keying_removes_a_backdrop_that_reaches_the_border_through_a_gap() {
        // Four-connected flooding, and a one-pixel channel is enough: the
        // background outside a subject is one region however narrow the route.
        let bg = NormalizeProfile::default().background;
        let mut img = RgbaImage::from_pixel(16, 16, Rgba([200, 170, 40, 255]));
        // A pocket of backdrop joined to the edge by a single-pixel channel.
        for y in 6..10 {
            for x in 6..10 {
                img.put_pixel(x, y, Rgba(rgba(bg.color)));
            }
        }
        for y in 0..6 {
            img.put_pixel(7, y, Rgba(rgba(bg.color)));
        }

        chroma_key(&mut img, bg.color, &bg);

        assert_eq!(img.get_pixel(7, 8).0[3], 0, "reachable backdrop must go");
        assert_eq!(img.get_pixel(2, 2).0[3], 255, "the subject must stay");
    }

    #[test]
    fn keying_floods_in_all_four_directions() {
        // One corridor per direction, each reachable ONLY by travelling that
        // way. Without this the flood can pass a test by reaching everything
        // via the other three, and a dropped direction leaves background
        // stranded inside real sprites.
        let bg = NormalizeProfile::default().background;
        let key = Rgba(rgba(bg.color));
        let mut img = RgbaImage::from_pixel(21, 21, Rgba([200, 170, 40, 255]));

        for x in 0..=8 {
            img.put_pixel(x, 1, key); // enters left, must travel RIGHT
        }
        for x in 12..21 {
            img.put_pixel(x, 3, key); // enters right, must travel LEFT
        }
        for y in 0..=8 {
            img.put_pixel(5, y, key); // enters top, must travel DOWN
        }
        for y in 12..21 {
            img.put_pixel(7, y, key); // enters bottom, must travel UP
        }

        chroma_key(&mut img, bg.color, &bg);

        assert_eq!(img.get_pixel(8, 1).0[3], 0, "rightward");
        assert_eq!(img.get_pixel(12, 3).0[3], 0, "leftward");
        assert_eq!(img.get_pixel(5, 8).0[3], 0, "downward");
        assert_eq!(img.get_pixel(7, 12).0[3], 0, "upward");
    }

    #[test]
    fn keying_a_frame_filling_subject_removes_nothing() {
        // No border pixel is background, so there is nothing to flood from.
        // The gate catches this as AlphaHigh; keying must not invent a result.
        let bg = NormalizeProfile::default().background;
        let mut img = RgbaImage::from_pixel(8, 8, Rgba([200, 170, 40, 255]));
        img.put_pixel(4, 4, Rgba(rgba(bg.color)));
        chroma_key(&mut img, bg.color, &bg);
        assert!(img.pixels().all(|p| p.0[3] == 255));
    }

    #[test]
    fn chroma_key_removes_the_background_and_nothing_else() {
        let mut img = keyed(4, 4);
        img.put_pixel(1, 1, Rgba([20, 90, 40, 255]));
        chroma_key(&mut img, KEY, &NormalizeProfile::default().background);
        assert_eq!(img.get_pixel(0, 0).0[3], 0);
        assert_eq!(img.get_pixel(1, 1).0, [20, 90, 40, 255]);
    }

    #[test]
    fn a_pixel_of_a_different_hue_survives() {
        let mut img = keyed(2, 2);
        img.put_pixel(0, 0, Rgba([20, 200, 60, 255]));
        chroma_key(&mut img, KEY, &NormalizeProfile::default().background);
        assert_ne!(img.get_pixel(0, 0).0[3], 0);
    }

    #[test]
    fn the_same_hue_at_a_different_brightness_is_still_background() {
        // The case that matters on real output. A studio-lit backdrop is one
        // colour with a gradient across it: measured on an SDXL generation it
        // ran from rgb(122,5,73) to rgb(204,51,142), an RGB distance of ~110,
        // while its hue moved 4 degrees. Distance alone removes a third of it
        // and leaves the rest as confetti round the subject.
        let mut img = keyed(4, 4);
        for (i, c) in [[122, 5, 73, 255], [204, 51, 142, 255], [159, 12, 101, 255]]
            .into_iter()
            .enumerate()
        {
            img.put_pixel(i as u32, 0, Rgba(c));
        }
        let mut bg = NormalizeProfile::default().background;
        // Keyed against the backdrop actually found, as auto-detection does.
        bg.color = pack([186, 2, 105, 255]);
        chroma_key(&mut img, bg.color, &bg);
        for i in 0..3u32 {
            assert_eq!(img.get_pixel(i, 0).0[3], 0, "gradient sample {i} survived");
        }
    }

    #[test]
    fn a_pale_subject_is_not_eaten_by_hue_matching() {
        // The saturation floor. A pale pink bottle shares magenta's hue and
        // must survive, or widening the net to span a gradient would start
        // removing subjects.
        let mut img = keyed(4, 4);
        img.put_pixel(0, 0, Rgba([245, 225, 238, 255]));
        chroma_key(&mut img, KEY, &NormalizeProfile::default().background);
        assert_ne!(img.get_pixel(0, 0).0[3], 0);
    }

    #[test]
    fn crop_finds_the_subject_and_honours_the_margin() {
        let mut img = RgbaImage::from_pixel(16, 16, Rgba([0, 0, 0, 0]));
        block(&mut img, 6, 6, 9, 9, [1, 2, 3, 255]);
        assert_eq!(crop_to_content(&img, 0).unwrap().dimensions(), (4, 4));
        assert_eq!(crop_to_content(&img, 2).unwrap().dimensions(), (8, 8));
    }

    #[test]
    fn crop_reports_an_empty_image_rather_than_a_zero_size_one() {
        let img = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 0]));
        assert!(crop_to_content(&img, 0).unwrap_err().contains("empty"));
    }

    #[test]
    fn downscale_picks_a_source_colour_and_never_invents_one() {
        // The test that proves MODAL selection, and it only proves it because
        // the stripes STRADDLE the cell grid: 8px stripes against a 16px cell,
        // so each cell holds two colours in equal measure. A mean would return
        // their average — a third colour in no palette, which is exactly how
        // pixel art turns to mush.
        //
        // An earlier version of this test used 16px blocks aligned to the 16px
        // cells. Every cell was uniform, mean and mode agreed, and the test
        // passed against a deliberately broken averaging implementation.
        const RED: [u8; 4] = [255, 0, 0, 255];
        const BLUE: [u8; 4] = [0, 0, 255, 255];
        let mut img = RgbaImage::from_pixel(512, 512, Rgba(RED));
        for x in 0..512u32 {
            if (x / 8) % 2 == 1 {
                for y in 0..512u32 {
                    img.put_pixel(x, y, Rgba(BLUE));
                }
            }
        }
        let out = downscale_integer(&img, 32);
        assert_eq!(out.dimensions(), (32, 32));
        for p in out.pixels() {
            assert!(
                p.0 == RED || p.0 == BLUE,
                "invented a colour that was not in the source: {:?}",
                p.0
            );
        }
    }

    #[test]
    fn downscale_reproduces_aligned_blocks_exactly() {
        let mut img = RgbaImage::from_pixel(512, 512, Rgba([0, 0, 0, 255]));
        for by in 0..32u32 {
            for bx in 0..32u32 {
                let c = if (bx + by) % 2 == 0 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                };
                block(&mut img, bx * 16, by * 16, bx * 16 + 15, by * 16 + 15, c);
            }
        }
        let out = downscale_integer(&img, 32);
        for y in 0..32u32 {
            for x in 0..32u32 {
                let want = if (x + y) % 2 == 0 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                };
                assert_eq!(out.get_pixel(x, y).0, want, "at {x},{y}");
            }
        }
    }

    #[test]
    fn downscale_keeps_the_aspect_ratio_by_padding_to_a_square() {
        // Padding each axis to its own multiple would give different factors
        // and silently squash anything not already square.
        let mut img = RgbaImage::from_pixel(100, 50, Rgba([0, 0, 0, 0]));
        block(&mut img, 0, 0, 99, 49, [9, 9, 9, 255]);
        let out = downscale_integer(&img, 32);
        assert_eq!(out.dimensions(), (32, 32));
        // The content occupies a wide band, not the whole square.
        let opaque_rows: Vec<u32> = (0..32)
            .filter(|y| (0..32).any(|x| out.get_pixel(x, *y).0[3] != 0))
            .collect();
        assert!(opaque_rows.len() < 32, "content should not fill the square");
    }

    #[test]
    fn outline_is_exactly_the_requested_width() {
        let mut img = RgbaImage::from_pixel(16, 16, Rgba([0, 0, 0, 0]));
        block(&mut img, 6, 6, 9, 9, [200, 30, 30, 255]);
        normalize_outline(&mut img, 0x1A_1A_1A_FF, 2);
        // Two rings: row 4 is the outer edge of a 2px border around y=6.
        assert_eq!(img.get_pixel(7, 4).0, rgba(0x1A_1A_1A_FF));
        assert_eq!(img.get_pixel(7, 5).0, rgba(0x1A_1A_1A_FF));
        assert_eq!(img.get_pixel(7, 3).0[3], 0, "border must not be 3px");
    }

    #[test]
    fn downscaling_takes_the_dominant_colour_not_the_first_one() {
        // Why `normalize` quantizes before it downscales. Each 8x8 cell here
        // is 1/64 a minority colour and 63/64 a majority colour — but every
        // pixel carries a little noise, so no two are identical and there is
        // no mode to find. Modal selection then falls back to whichever
        // single-count colour `max_by_key` happens to return, which for equal
        // keys is the LAST one scanned — so the minority pixel is placed at
        // the end of each cell to make the arbitrariness visible.
        //
        // This is exactly what a photographic source looks like to
        // `downscale_integer`, and it is why raw generations came out as
        // arbitrary specks until quantization moved ahead of the downscale.
        const MINORITY: [u8; 4] = [255, 0, 0, 255];
        const MAJORITY: [u8; 4] = [0, 0, 255, 255];
        let mut img = RgbaImage::new(16, 16);
        for y in 0..16u32 {
            for x in 0..16u32 {
                // A distinct value per pixel, so no two are identical and no
                // mode exists. An earlier version used `% 5`, which left five
                // repeated colours and therefore a perfectly good mode — it
                // failed against correct code.
                let n = (y * 16 + x) as u8;
                let base = if x % 8 == 7 && y % 8 == 7 {
                    MINORITY
                } else {
                    MAJORITY
                };
                img.put_pixel(x, y, Rgba([base[0], n, base[2], 255]));
            }
        }

        // Straight in: no mode exists, so one pixel in sixty-four decides.
        let raw = downscale_integer(&img, 2);
        assert_eq!(
            raw.get_pixel(0, 0).0[0],
            MINORITY[0],
            "with no mode to find, the arbitrary pick should have won"
        );

        // Quantized first: the noise collapses and the majority is a real mode.
        let mut q = img.clone();
        quantize_to(&mut q, &[pack(MINORITY), pack(MAJORITY)]);
        let good = downscale_integer(&q, 2);
        assert_eq!(
            good.get_pixel(0, 0).0,
            MAJORITY,
            "quantizing first should let the dominant colour win"
        );
    }

    #[test]
    fn normalize_quantizes_before_it_downscales() {
        // The order guard. The test above proves the property of the two
        // functions; this proves the pipeline actually composes them that way,
        // which is the thing that can silently regress.
        const MINORITY: [u8; 4] = [255, 0, 0, 255];
        const MAJORITY: [u8; 4] = [0, 0, 255, 255];
        let mut img = RgbaImage::new(16, 16);
        for y in 0..16u32 {
            for x in 0..16u32 {
                let n = (y * 16 + x) as u8;
                let base = if x % 8 == 7 && y % 8 == 7 {
                    MINORITY
                } else {
                    MAJORITY
                };
                img.put_pixel(x, y, Rgba([base[0], n, base[2], 255]));
            }
        }
        let base = NormalizeProfile::default();
        let p = NormalizeProfile {
            target_size: 2,
            palette: vec![pack(MINORITY), pack(MAJORITY)],
            crop: Crop {
                enabled: false,
                ..base.crop
            },
            outline: Outline {
                enabled: false,
                ..base.outline
            },
            // Nothing here is background; auto-detection would find the
            // majority dominating the border and key the subject away.
            background: Background {
                auto_detect: false,
                ..base.background
            },
            ..Default::default()
        };
        let (out, _) = normalize(&img, &p, AssetKind::Sprite).unwrap();
        assert_eq!(
            out.get_pixel(0, 0).0,
            MAJORITY,
            "downscaling before quantizing lets one pixel in sixty-four decide"
        );
    }

    #[test]
    fn the_key_colour_never_survives_into_the_palette() {
        // The order assertion. Keying after quantizing would snap the
        // background into the palette and then it could never be removed.
        let mut img = keyed(64, 64);
        block(&mut img, 16, 16, 47, 47, [20, 90, 40, 255]);
        let (out, _) = normalize(&img, &NormalizeProfile::default(), AssetKind::Sprite).unwrap();
        for p in out.pixels() {
            if p.0[3] == 0 {
                continue;
            }
            let [r, g, b, _] = p.0;
            assert!(!(r > 200 && g < 60 && b > 200), "key survived: {:?}", p.0);
        }
    }

    /// A 512 px sprite on its own transparent backdrop, one band per colour.
    fn banded(colours: &[[u8; 3]]) -> RgbaImage {
        let mut img = RgbaImage::new(512, 512);
        let band = 384 / colours.len() as u32;
        for (i, c) in colours.iter().enumerate() {
            let y0 = 64 + band * i as u32;
            block(
                &mut img,
                64,
                y0,
                447,
                y0 + band - 1,
                [c[0], c[1], c[2], 255],
            );
        }
        img
    }

    #[test]
    fn a_sprite_in_saturated_colours_is_on_its_own_palette() {
        // The check that failed: four saturated colours, two magentas among
        // them, measured 0.50 against an empty palette while four greens
        // passed. The image carries its own alpha, so nothing was keyed, yet
        // the key's neighbours were left out of the palette it was snapped to.
        let img = banded(&[[255, 0, 0], [255, 0, 255], [235, 15, 235], [0, 200, 255]]);
        let (out, stats) =
            normalize(&img, &NormalizeProfile::default(), AssetKind::Sprite).unwrap();
        assert_eq!(stats.keyed, Some(false));
        assert!(stats.palette_distance < 0.01, "{}", stats.palette_distance);
        let max = NormalizeProfile::default().checks.palette_distance_max;
        assert!(stats.palette_distance <= max);
        // And the magenta is still the art's, not snapped to red or blue.
        assert!(out
            .pixels()
            .any(|p| p.0[3] == 255 && p.0[0] > 200 && p.0[1] < 60 && p.0[2] > 200));
    }

    #[test]
    fn four_greens_still_pass() {
        let img = banded(&[[0, 255, 0], [0, 180, 0], [60, 220, 60], [0, 120, 0]]);
        let (_, stats) = normalize(&img, &NormalizeProfile::default(), AssetKind::Sprite).unwrap();
        assert!(stats.palette_distance < 0.01, "{}", stats.palette_distance);
    }

    #[test]
    fn a_key_coloured_detail_inside_a_keyed_sprite_is_on_the_palette() {
        // Keying keeps an enclosed detail in the key colour (see
        // `chroma_key`), so the palette has to describe it too.
        let mut img = keyed(64, 64);
        block(&mut img, 16, 16, 47, 47, [200, 170, 40, 255]);
        block(&mut img, 28, 28, 35, 35, rgba(KEY));
        let (_, stats) = normalize(&img, &NormalizeProfile::default(), AssetKind::Sprite).unwrap();
        assert_eq!(stats.keyed, Some(true));
        assert!(stats.palette_distance < 0.01, "{}", stats.palette_distance);
    }

    #[test]
    fn a_sprite_comes_out_cropped_outlined_and_the_right_size() {
        let mut img = keyed(64, 64);
        block(&mut img, 20, 20, 43, 43, [20, 90, 40, 255]);
        let (out, stats) =
            normalize(&img, &NormalizeProfile::default(), AssetKind::Sprite).unwrap();
        assert_eq!(out.dimensions(), (32, 32));
        assert!(stats.alpha > 0.0 && stats.alpha < 1.0);
        let has_outline = out.pixels().any(|p| pack(p.0) == 0x1A_1A_1A_FF);
        assert!(has_outline, "a sprite should get its border");
    }

    #[test]
    fn a_texture_is_neither_cropped_nor_outlined() {
        // Either would destroy the tiling it was generated for. This is the
        // failure that would be easiest to ship unnoticed: the output still
        // looks like a texture, and it stops tiling.
        let mut img = RgbaImage::from_pixel(64, 64, Rgba([90, 90, 90, 255]));
        block(&mut img, 0, 0, 31, 31, [120, 110, 100, 255]);
        let (out, stats) =
            normalize(&img, &NormalizeProfile::default(), AssetKind::Texture).unwrap();
        assert_eq!(out.dimensions(), (32, 32));
        assert_eq!(stats.alpha, 1.0, "a texture stays fully opaque");
        let has_outline = out.pixels().any(|p| pack(p.0) == 0x1A_1A_1A_FF);
        assert!(!has_outline, "a texture must not be outlined");
        assert!(stats.seam.is_some(), "a texture's seam is measured");
    }

    #[test]
    fn an_all_background_image_fails_rather_than_returning_a_blank() {
        let img = keyed(32, 32);
        let err = normalize(&img, &NormalizeProfile::default(), AssetKind::Sprite).unwrap_err();
        assert!(err.contains("empty"), "{err}");
    }

    /// A transparent canvas with an opaque subject on it, as a model that
    /// produces alpha draws one: the subject touching the left edge, and the
    /// colour under the transparent pixels deliberately the key colour.
    fn cut_out(subject: [u8; 4]) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(64, 64, Rgba([255, 0, 255, 0]));
        block(&mut img, 0, 20, 31, 43, subject);
        img
    }

    fn no_outline() -> NormalizeProfile {
        NormalizeProfile {
            outline: Outline {
                enabled: false,
                ..NormalizeProfile::default().outline
            },
            ..Default::default()
        }
    }

    #[test]
    fn an_image_with_its_own_alpha_is_not_keyed() {
        // A magenta subject touching the border: the key would flood in from
        // the edge and remove it. With real alpha there is no backdrop to
        // remove, so the key must not run at all.
        let img = cut_out([250, 10, 240, 255]);
        let (out, stats) = normalize(&img, &no_outline(), AssetKind::Sprite).unwrap();
        assert_eq!(stats.keyed, Some(false));
        let magenta = out
            .pixels()
            .filter(|p| p.0[3] != 0 && p.0[0] > 200 && p.0[1] < 60 && p.0[2] > 200)
            .count();
        assert!(magenta > 0, "the subject was keyed away");
    }

    #[test]
    fn an_opaque_image_is_still_keyed_and_says_so() {
        let mut img = keyed(64, 64);
        block(&mut img, 16, 16, 47, 47, [20, 90, 40, 255]);
        let (_, stats) = normalize(&img, &NormalizeProfile::default(), AssetKind::Sprite).unwrap();
        assert_eq!(stats.keyed, Some(true));
    }

    #[test]
    fn a_soft_edge_comes_out_hard() {
        // A DiT leaves a few percent of pixels partly transparent. Without
        // hardening they survive quantization (which keeps alpha) as a
        // translucent fringe in the pixel art.
        let mut img = cut_out([30, 90, 40, 255]);
        block(&mut img, 32, 20, 35, 43, [30, 90, 40, 200]);
        block(&mut img, 36, 20, 39, 43, [30, 90, 40, 60]);
        let (out, _) = normalize(&img, &no_outline(), AssetKind::Sprite).unwrap();
        for p in out.pixels() {
            assert!(
                p.0[3] == 0 || p.0[3] == 255,
                "soft pixel survived: {:?}",
                p.0
            );
        }
    }

    #[test]
    fn the_colour_under_a_soft_edge_never_reaches_the_palette() {
        // Qwen-Image leaves purple under its transparent pixels. A pixel at
        // alpha 60 still has that colour, and extracting a palette from it
        // would spend a slot on a colour no asset contains.
        let mut img = cut_out([30, 90, 40, 255]);
        block(&mut img, 32, 0, 63, 63, [160, 40, 200, 60]);
        let mut hardened = img.clone();
        harden_alpha(&mut hardened, DEFAULT_ALPHA_THRESHOLD);
        let palette = extract_palette(&hardened, 8, None);
        let purple = palette.iter().any(|&c| {
            let [r, g, b, _] = rgba(c);
            r > 120 && g < 80 && b > 160
        });
        assert!(!purple, "purple entered the palette: {palette:x?}");
        assert!(hardened
            .pixels()
            .all(|p| p.0[3] == 255 || p.0 == [0, 0, 0, 0]));
    }

    #[test]
    fn the_threshold_comes_from_the_profile() {
        let mut img = cut_out([30, 90, 40, 255]);
        block(&mut img, 32, 20, 47, 43, [30, 90, 40, 100]);
        let wide = |t: Option<u8>| {
            let p = NormalizeProfile {
                alpha_threshold: t,
                crop: Crop {
                    enabled: true,
                    ..NormalizeProfile::default().crop
                },
                ..no_outline()
            };
            let (out, _) = normalize(&img, &p, AssetKind::Sprite).unwrap();
            out.pixels().filter(|p| p.0[3] != 0).count()
        };
        // At the default 128 the alpha-100 band is cleared; at 64 it is kept,
        // so more of the frame is subject.
        assert!(wide(Some(64)) > wide(None));
    }

    #[test]
    fn a_configured_palette_is_used_verbatim() {
        let p = NormalizeProfile {
            palette: vec![0x00_00_00_FF, 0xFF_FF_FF_FF],
            outline: Outline {
                enabled: false,
                ..NormalizeProfile::default().outline
            },
            ..Default::default()
        };
        let mut img = keyed(64, 64);
        block(&mut img, 16, 16, 47, 47, [200, 200, 200, 255]);
        let (out, _) = normalize(&img, &p, AssetKind::Sprite).unwrap();
        for px in out.pixels() {
            if px.0[3] == 0 {
                continue;
            }
            assert!(p.palette.contains(&pack([px.0[0], px.0[1], px.0[2], 255])));
        }
    }
}

/// Normalize a real generated image and write the result next to it.
///
/// Fixtures prove the arithmetic; they cannot tell you whether a 512px
/// diffusion output survives the pass and still reads as the thing it was.
/// Every bug found in the ComfyUI workflows was invisible to unit tests and
/// obvious the moment real bytes went through, so this exists to make that
/// check one command rather than a scratch script.
///
///   HARUSPEX_NORM_IN=/path/a.png HARUSPEX_NORM_KIND=sprite \
///     cargo test --lib normalize_a_real_image -- --ignored --nocapture
#[cfg(test)]
mod live {
    use super::super::profile::AssetKind;
    use super::*;

    #[test]
    #[ignore = "needs a real generated PNG; set HARUSPEX_NORM_IN"]
    fn normalize_a_real_image() {
        let Ok(path) = std::env::var("HARUSPEX_NORM_IN") else {
            eprintln!("set HARUSPEX_NORM_IN to a PNG");
            return;
        };
        let kind = match std::env::var("HARUSPEX_NORM_KIND").as_deref() {
            Ok("texture") => AssetKind::Texture,
            Ok("icon") => AssetKind::Icon,
            _ => AssetKind::Sprite,
        };
        let img = image::open(&path)
            .expect("could not read the input")
            .to_rgba8();
        let (out, stats) = normalize(&img, &NormalizeProfile::default(), kind)
            .unwrap_or_else(|e| panic!("normalize failed: {e}"));
        let dest = format!("{path}.normalized.png");
        out.save(&dest).expect("could not write the output");
        println!(
            "{} {:?} -> {} {}x{}  alpha {:.3}  entropy {:.2} bits  off-palette {:.3}",
            path,
            kind,
            dest,
            out.width(),
            out.height(),
            stats.alpha,
            stats.entropy,
            stats.palette_distance
        );
    }
}
