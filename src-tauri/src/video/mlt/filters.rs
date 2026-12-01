//! Shared MLT chain/filter inspection and XML filter builders for Kdenlive and
//! Shotcut projects.
//!
//! Both editors use the same MLT services (`volume`, `crop`, `avfilter.alimiter`,
//! `timewarp`) and differ only in XML indentation, Haruspex marker property
//! names (`kdenlive:haruspex` vs `haruspex:ours`), and editor-specific UI tags.

use crate::video::mlt::fps::Fps;
use crate::video::mlt::xml::Tree;
use crate::video::timeline::{Fit, GainRange};

/// Editor-specific XML layout and marker properties for Haruspex's MLT filters.
#[derive(Clone, Copy)]
pub struct FilterStyle {
    /// Leading whitespace on `<filter ...>` and `</filter>`.
    pub indent: &'static str,
    /// Leading whitespace on `<property ...>`.
    pub prop_indent: &'static str,
    /// Marker property tagging a filter as Haruspex's.
    pub ours: &'static str,
    /// Marker property recording a non-default loudness target.
    pub ours_lufs: &'static str,
    /// Whether constant gain `level` uses a `00:00:00.000=` keyframe prefix.
    pub keyframed_gain: bool,
    /// Editor tags appended before `ours` on `volume` filters.
    pub volume_tags: &'static [(&'static str, &'static str)],
    /// Editor tags appended before `ours` on `crop` filters.
    pub crop_tags: &'static [(&'static str, &'static str)],
    /// Editor tags appended before `ours` on `avfilter.alimiter` filters.
    pub limiter_tags: &'static [(&'static str, &'static str)],
}

// --- Chain & filter inspection ----------------------------------------------

/// How fast a chain plays: its `warp_speed` when it is a timewarp, else 1.
pub fn chain_speed(tree: &Tree, chain: &str) -> f64 {
    let Some(c) = tree.by_id(chain) else {
        return 1.0;
    };
    if tree.property(c, "mlt_service") != Some("timewarp") {
        return 1.0;
    }
    tree.property(c, "warp_speed")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1.0)
}

/// The file a chain plays; for one at another speed, the file it warps.
pub fn chain_resource(tree: &Tree, chain: &str) -> String {
    let key = if chain_speed(tree, chain) != 1.0 {
        "warp_resource"
    } else {
        "resource"
    };
    tree.by_id(chain)
        .and_then(|c| tree.property(c, key))
        .unwrap_or("")
        .to_string()
}

/// A chain's stream index for `audio_index` / `video_index`; `None` when it has
/// none (`-1`).
pub fn chain_stream(tree: &Tree, chain: &str, which: &str) -> Option<u32> {
    let c = tree.by_id(chain)?;
    match tree.property(c, which) {
        Some(v) => v
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|&i| i >= 0)
            .map(|i| i as u32),
        // Not said: MLT picks the first, and a file with none has none.
        None => Some(if which == "audio_index" { 1 } else { 0 }),
    }
}

/// Haruspex's filters directly inside `parent` (an entry in Kdenlive or a chain
/// in Shotcut).
pub fn our_filters(tree: &Tree, parent: usize, ours: &str) -> Vec<usize> {
    tree.children_named(parent, "filter")
        .filter(|&f| tree.property(f, ours) == Some("1"))
        .collect()
}

/// Whether filter node `f` is one of Haruspex's gain-range filters.
pub fn is_range(tree: &Tree, f: usize) -> bool {
    crate::video::mlt::gain_range::is_range(|k| tree.property(f, k).map(str::to_string))
}

/// Haruspex's constant sound filters inside `parent`: its Volume/Gain and Limiter.
pub fn our_sound_filters(tree: &Tree, parent: usize, ours: &str) -> Vec<usize> {
    our_filters(tree, parent, ours)
        .into_iter()
        .filter(|&f| tree.property(f, "mlt_service") != Some("crop"))
        .filter(|&f| !is_range(tree, f))
        .collect()
}

/// Haruspex's gain-range filters inside `parent`.
pub fn our_range_filters(tree: &Tree, parent: usize, ours: &str) -> Vec<usize> {
    our_filters(tree, parent, ours)
        .into_iter()
        .filter(|&f| is_range(tree, f))
        .collect()
}

/// The gain ranges Haruspex set inside `parent`, in source frames.
pub fn our_gain_ranges(
    tree: &Tree,
    parent: usize,
    ours: &str,
) -> Vec<crate::video::timeline::GainRange> {
    our_range_filters(tree, parent, ours)
        .into_iter()
        .filter_map(|f| {
            crate::video::mlt::gain_range::read(|k| tree.property(f, k).map(str::to_string))
        })
        .collect()
}

/// Haruspex's crop filter inside `parent`, which sets its fit.
pub fn our_fit_filter(tree: &Tree, parent: usize, ours: &str) -> Option<usize> {
    our_filters(tree, parent, ours)
        .into_iter()
        .find(|&f| tree.property(f, "mlt_service") == Some("crop"))
}

/// The fit Haruspex set inside `parent`; `None` is letterbox, MLT's own.
pub fn our_fit(tree: &Tree, parent: usize, ours: &str, width: u32, height: u32) -> Option<Fit> {
    let f = our_fit_filter(tree, parent, ours)?;
    crate::video::mlt::fit::read(|k| tree.property(f, k).map(str::to_string), width, height)
}

/// Whether Haruspex put a Limiter inside `parent`.
pub fn our_limiter(tree: &Tree, parent: usize, ours: &str) -> bool {
    our_sound_filters(tree, parent, ours)
        .into_iter()
        .any(|f| tree.property(f, "mlt_service") == Some("avfilter.alimiter"))
}

/// The constant gain Haruspex set inside `parent` (its node index and value in dB).
pub fn our_gain(tree: &Tree, parent: usize, ours: &str) -> Option<(usize, f64)> {
    our_sound_filters(tree, parent, ours)
        .into_iter()
        .find(|&f| tree.property(f, "mlt_service") == Some("volume"))
        .and_then(|f| {
            let level = tree.property(f, "level")?;
            // "00:00:00.000=3" (a keyframe), or a plain number.
            let value = level.rsplit('=').next()?.trim().parse::<f64>().ok()?;
            Some((f, value))
        })
}

/// The loudness Haruspex's gain inside `parent` aims at, when it isn't -14 LUFS.
pub fn our_lufs(tree: &Tree, parent: usize, ours: &str, ours_lufs: &str) -> Option<f64> {
    our_sound_filters(tree, parent, ours)
        .into_iter()
        .find_map(|f| tree.property(f, ours_lufs)?.trim().parse().ok())
}

// --- XML filter builders ----------------------------------------------------

fn render_filter<'a>(
    style: &FilterStyle,
    open_attrs: &str,
    props: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> String {
    let mut out = format!("{}<filter {open_attrs}>\n", style.indent);
    for (k, v) in props {
        out.push_str(&format!(
            "{}<property name=\"{k}\">{v}</property>\n",
            style.prop_indent
        ));
    }
    out.push_str(&format!("{}</filter>\n", style.indent));
    out
}

/// Haruspex's Volume/Gain filter, keeping the loudness target when non-default.
pub fn gain_filter(style: &FilterStyle, id: &str, gain_db: f64, lufs: Option<f64>) -> String {
    let g = format!("{gain_db:.2}");
    let g = g.trim_end_matches('0').trim_end_matches('.');
    let level = if style.keyframed_gain {
        format!("00:00:00.000={g}")
    } else {
        g.to_string()
    };
    let lufs_str = lufs.map(|l| l.to_string());
    let mut props: Vec<(&str, &str)> = vec![
        ("window", "75"),
        ("max_gain", "20dB"),
        ("level", level.as_str()),
        ("channel_mask", "-1"),
        ("mlt_service", "volume"),
    ];
    props.extend_from_slice(style.volume_tags);
    props.push((style.ours, "1"));
    if let Some(ref l) = lufs_str {
        props.push((style.ours_lufs, l.as_str()));
    }
    render_filter(style, &format!("id=\"{id}\""), props)
}

/// Haruspex's crop filter for a fit; empty string for letterbox.
pub fn fit_filter(style: &FilterStyle, id: &str, fit: Fit, width: u32, height: u32) -> String {
    let Some(base) = crate::video::mlt::fit::properties(fit, width, height) else {
        return String::new();
    };
    let mut props: Vec<(&str, &str)> = base.iter().map(|(k, v)| (*k, v.as_str())).collect();
    props.extend_from_slice(style.crop_tags);
    props.push((style.ours, "1"));
    render_filter(style, &format!("id=\"{id}\""), props)
}

/// Haruspex's gain-range filters, allocating each filter's id via `alloc_id`.
pub fn range_filters(
    style: &FilterStyle,
    mut alloc_id: impl FnMut() -> String,
    ranges: &[GainRange],
    fps: &Fps,
) -> String {
    let mut out = String::new();
    for r in ranges {
        let (start, end, base) = crate::video::mlt::gain_range::filter(r, fps);
        let id = alloc_id();
        let attrs = format!(
            "id=\"{id}\" in=\"{}\" out=\"{}\"",
            fps.timecode(start.max(0)),
            fps.timecode(end.max(0))
        );
        let mut props: Vec<(&str, &str)> = base.iter().map(|(k, v)| (*k, v.as_str())).collect();
        props.extend_from_slice(style.volume_tags);
        props.push((style.ours, "1"));
        out.push_str(&render_filter(style, &attrs, props));
    }
    out
}

/// Haruspex's Limiter (`avfilter.alimiter`): peaks held at `LIMIT_DB`, nothing
/// else changed.
pub fn limiter_filter(style: &FilterStyle, id: &str) -> String {
    let limit = format!("{:.3}", 10f64.powf(crate::video::loudness::LIMIT_DB / 20.0));
    let mut props: Vec<(&str, &str)> = vec![
        ("av.level_in", "1"),
        ("av.level_out", "1"),
        ("av.limit", limit.as_str()),
        ("av.attack", "5"),
        ("av.release", "50"),
        ("av.asc", "0"),
        ("av.asc_level", "0.5"),
        ("av.level", "0"),
        ("mlt_service", "avfilter.alimiter"),
    ];
    props.extend_from_slice(style.limiter_tags);
    props.push((style.ours, "1"));
    render_filter(style, &format!("id=\"{id}\""), props)
}
