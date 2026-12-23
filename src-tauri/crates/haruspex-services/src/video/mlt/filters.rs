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

/// Whether a gain range of ours inside `parent`, whose chain plays at `speed`,
/// sits where it would at the clip's own speed. Haruspex wrote them so until
/// they followed the speed, and the projects are still about.
fn ranges_ignore_speed(tree: &Tree, parent: usize, ours: &str, speed: f64, fps: &Fps) -> bool {
    use crate::video::mlt::gain_range::{extent, read};
    our_range_filters(tree, parent, ours).into_iter().any(|f| {
        let at = |k: &str| tree.node(f).attr(k).and_then(|v| fps.parse(v));
        let (Some(from), Some(to)) = (at("in"), at("out")) else {
            return false;
        };
        read(|k| tree.property(f, k).map(str::to_string))
            .is_some_and(|r| (from, to) == extent(&r, 1.0) && (from, to) != extent(&r, speed))
    })
}

/// The gain ranges to write on a kept or copied clip, or `None` to leave its
/// filters as they are. `parent` holds them now, on a chain at `old_speed`;
/// `wanted` is what its placement asks for, and `speed` how fast it will play.
pub fn ranges_to_write(
    tree: &Tree,
    parent: usize,
    ours: &str,
    wanted: Option<&Vec<GainRange>>,
    (old_speed, speed): (f64, f64),
    fps: &Fps,
) -> Option<Vec<GainRange>> {
    let now = our_gain_ranges(tree, parent, ours);
    let ranges = wanted.unwrap_or(&now);
    let moved = !crate::video::mlt::warp::same(old_speed, speed)
        || ranges_ignore_speed(tree, parent, ours, old_speed, fps);
    (*ranges != now || (moved && !now.is_empty())).then(|| ranges.clone())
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

/// Haruspex's gain-range filters for a chain playing at `speed`, allocating
/// each filter's id via `alloc_id`.
pub fn range_filters(
    style: &FilterStyle,
    mut alloc_id: impl FnMut() -> String,
    ranges: &[GainRange],
    speed: f64,
    fps: &Fps,
) -> String {
    let mut out = String::new();
    for r in ranges {
        let (start, end, base) = crate::video::mlt::gain_range::filter(r, speed, fps);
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

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &str = "haruspex:ours";

    const STYLE: FilterStyle = FilterStyle {
        indent: "  ",
        prop_indent: "   ",
        ours: OURS,
        ours_lufs: "haruspex:lufs",
        keyframed_gain: false,
        volume_tags: &[],
        crop_tags: &[],
        limiter_tags: &[],
    };

    fn chain(id: &str, props: &[(&str, &str)]) -> String {
        let props: String = props
            .iter()
            .map(|(k, v)| format!("  <property name=\"{k}\">{v}</property>\n"))
            .collect();
        format!(" <chain id=\"{id}\">\n{props} </chain>\n")
    }

    fn tree(body: &str) -> Tree {
        Tree::parse(&format!("<mlt>\n{body}</mlt>\n")).unwrap()
    }

    #[test]
    fn chain_speed_is_a_timewarps_warp_speed() {
        let t = tree(&chain(
            "c",
            &[("mlt_service", "timewarp"), ("warp_speed", " 2.5 ")],
        ));
        assert_eq!(chain_speed(&t, "c"), 2.5);
    }

    #[test]
    fn chain_speed_is_one_for_anything_else() {
        let t = tree(&format!(
            "{}{}{}{}{}",
            // Not a timewarp: its warp_speed means nothing.
            chain("plain", &[("mlt_service", "avformat"), ("warp_speed", "2")]),
            chain("no_speed", &[("mlt_service", "timewarp")]),
            chain("zero", &[("mlt_service", "timewarp"), ("warp_speed", "0")]),
            chain(
                "backwards",
                &[("mlt_service", "timewarp"), ("warp_speed", "-1")]
            ),
            chain(
                "junk",
                &[("mlt_service", "timewarp"), ("warp_speed", "fast")]
            ),
        ));
        for id in ["plain", "no_speed", "zero", "backwards", "junk", "missing"] {
            assert_eq!(chain_speed(&t, id), 1.0, "{id}");
        }
    }

    #[test]
    fn chain_stream_reads_the_index_it_is_given() {
        let t = tree(&chain("c", &[("audio_index", " 3 "), ("video_index", "0")]));
        assert_eq!(chain_stream(&t, "c", "audio_index"), Some(3));
        assert_eq!(chain_stream(&t, "c", "video_index"), Some(0));
    }

    #[test]
    fn chain_stream_is_none_for_minus_one_junk_or_no_chain() {
        let t = tree(&chain(
            "c",
            &[("audio_index", "-1"), ("video_index", "first")],
        ));
        assert_eq!(chain_stream(&t, "c", "audio_index"), None);
        assert_eq!(chain_stream(&t, "c", "video_index"), None);
        assert_eq!(chain_stream(&t, "missing", "audio_index"), None);
    }

    #[test]
    fn chain_stream_unsaid_is_mlts_first() {
        let t = tree(&chain("c", &[]));
        assert_eq!(chain_stream(&t, "c", "audio_index"), Some(1));
        assert_eq!(chain_stream(&t, "c", "video_index"), Some(0));
    }

    fn with_filters(filters: &str) -> (Tree, usize) {
        let t = tree(&format!(" <chain id=\"c\">\n{filters} </chain>\n"));
        let c = t.by_id("c").unwrap();
        (t, c)
    }

    fn fps() -> Fps {
        Fps { num: 25, den: 1 }
    }

    #[test]
    fn is_range_tells_a_range_from_a_constant_gain() {
        let range = GainRange {
            from_frame: 10,
            to_frame: 20,
            gain_db: -6.0,
        };
        let mut n = 0;
        let ranges = range_filters(
            &STYLE,
            || {
                n += 1;
                format!("r{n}")
            },
            &[range],
            1.0,
            &fps(),
        );
        let gain = gain_filter(&STYLE, "g", 3.0, None);
        let (t, c) = with_filters(&format!("{ranges}{gain}"));
        let filters: Vec<usize> = t.children_named(c, "filter").collect();
        assert_eq!(filters.len(), 2);
        assert!(is_range(&t, filters[0]));
        assert!(!is_range(&t, filters[1]));
    }

    #[test]
    fn our_gain_ranges_reads_back_what_range_filters_wrote() {
        let ranges = [
            GainRange {
                from_frame: 0,
                to_frame: 24,
                gain_db: -60.0,
            },
            GainRange {
                from_frame: 50,
                to_frame: 75,
                gain_db: 4.5,
            },
        ];
        let mut n = 0;
        let written = range_filters(
            &STYLE,
            || {
                n += 1;
                format!("r{n}")
            },
            &ranges,
            1.0,
            &fps(),
        );
        let gain = gain_filter(&STYLE, "g", 3.0, None);
        let (t, c) = with_filters(&format!("{written}{gain}"));
        assert_eq!(our_gain_ranges(&t, c, OURS), ranges);
        // The constant gain beside them is not a range.
        assert_eq!(our_gain(&t, c, OURS).map(|(_, db)| db), Some(3.0));
    }

    #[test]
    fn our_gain_ranges_skips_filters_that_are_not_ours() {
        // A range-shaped filter the user added, without our marker.
        let theirs = "  <filter id=\"x\">\n\
                      \x20  <property name=\"mlt_service\">volume</property>\n\
                      \x20  <property name=\"haruspex:range_from\">1</property>\n\
                      \x20  <property name=\"haruspex:range_to\">2</property>\n\
                      \x20  <property name=\"haruspex:range_db\">-3</property>\n\
                      \x20 </filter>\n";
        let (t, c) = with_filters(theirs);
        let f = t.children_named(c, "filter").next().unwrap();
        assert!(is_range(&t, f), "it has a range's shape");
        assert!(our_gain_ranges(&t, c, OURS).is_empty());
    }
}
