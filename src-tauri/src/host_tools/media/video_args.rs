//! The video tools' arguments, checked and shaped for the project code, as
//! the window's `src/lib/video/args.ts` does it, with the same words.

use serde_json::Value;

use crate::video::format::Format;
use crate::video::project::{CutAudioSpec, CutItemSpec, CutSpec, EndClip, HoldEnd, ProjectOp};
use crate::video::silence::SilenceRange;
use crate::video::timeline::Fit;

/// The project formats a new project can take (`VIDEO_PRESETS`).
pub const PRESETS: &[&str] = &["720p24", "1080p30", "1080p60", "1440p60", "2160p30"];

/// Every `video_edit` op, as its schema lists them (`EDIT_OPS`).
pub const EDIT_OPS: &[&str] = &[
    "trim",
    "fit",
    "gain_range",
    "clear_gain_ranges",
    "hold",
    "speed",
    "remove",
    "move",
    "remove_ranges",
    "remove_silences",
    "add_audio",
];

/// A trimmed, non-empty string (`trimmedOrNull`).
pub fn text(args: &Value, key: &str) -> Option<String> {
    trimmed(args.get(key))
}

fn trimmed(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// The `episode` argument, or "" when there is none (`episodeArg`).
pub fn episode(args: &Value) -> String {
    args.get("episode")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// A finite number, or one written as text (`parsedFiniteOrNull`).
pub fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64().filter(|n| n.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

/// A 1-based number as the project code takes it.
fn whole(n: f64) -> u32 {
    n.round().max(0.0) as u32
}

/// `75`, `"1:15"`, `"1:15.5"` or `"0:01:15"` as seconds (`parseTime`).
pub fn parse_time(v: &Value) -> Option<f64> {
    if let Some(n) = number(Some(v)) {
        return Some(n);
    }
    let s = v.as_str()?.trim();
    let parts: Vec<&str> = s.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let (last, rest) = parts.split_last()?;
    let digits = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
    let (secs, frac) = match last.split_once('.') {
        Some((s, f)) if digits(f) => (s, Some(f)),
        Some(_) => return None,
        None => (*last, None),
    };
    if !digits(rest[0]) || rest[1..].iter().any(|p| !digits(p) || p.len() > 2) {
        return None;
    }
    if !digits(secs) || secs.len() > 2 {
        return None;
    }
    let mut total = 0.0;
    for p in rest {
        total = total * 60.0 + p.parse::<f64>().ok()?;
    }
    let last: f64 = match frac {
        Some(f) => format!("{secs}.{f}").parse().ok()?,
        None => secs.parse().ok()?,
    };
    Some(total * 60.0 + last)
}

/// A time that may be absent: `Ok(None)` when it is, `Err` when it is not a time.
fn optional_time(v: Option<&Value>) -> Result<Option<f64>, ()> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(v) => parse_time(v).map(Some).ok_or(()),
    }
}

/// `intro` / `outro`: "settings" (or true) for the one in Settings → Video
/// editing, else a path (`endClip`).
pub fn end_clip(v: Option<&Value>) -> Option<EndClip> {
    match v? {
        Value::Bool(b) => Some(EndClip::Settings(*b)),
        other => {
            let s = trimmed(Some(other))?;
            match s.to_lowercase().as_str() {
                "settings" | "true" | "yes" => Some(EndClip::Settings(true)),
                "none" | "false" | "no" => Some(EndClip::Settings(false)),
                _ => Some(EndClip::Path(s)),
            }
        }
    }
}

/// `audio`: the sounds under the picture, `None` when the call leaves them
/// as they are (`parseAudio`).
pub fn parse_audio(v: Option<&Value>) -> Result<Option<Vec<CutAudioSpec>>, String> {
    let list = match v {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(list)) => list,
        Some(_) => return Err("audio must be a list of sounds.".into()),
    };
    let mut out = Vec::new();
    for (n, it) in list.iter().enumerate() {
        if !it.is_object() {
            return Err(format!("audio[{n}] must be an object."));
        }
        let index = number(it.get("index"));
        let path = text(it, "path");
        if index.is_none() == path.is_none() {
            return Err(format!(
                "audio[{n}] needs exactly one of index (a sound already on the audio tracks, from 1) or path (a new one)."
            ));
        }
        let at = it.get("at").filter(|v| !v.is_null()).or(it.get("at_secs"));
        let at_secs = optional_time(at).map_err(|_| {
            format!("audio[{n}].at must be a time in the video, like 12.5 or \"1:02.5\".")
        })?;
        out.push(CutAudioSpec {
            index: index.map(whole),
            path,
            at_secs,
            in_secs: number(it.get("in_secs")),
            out_secs: number(it.get("out_secs")),
            lufs: number(it.get("lufs")),
        });
    }
    Ok(Some(out))
}

const FIT_WRONG: &str = "fit must be letterbox, fill or crop (with crop: {x, y, w, h}).";

/// A crop region {x, y, w, h} inside the picture, or what is wrong with it.
fn crop_region(region: &Value) -> Result<Fit, String> {
    let [x, y, w, h] = ["x", "y", "w", "h"].map(|k| number(region.get(k)));
    let (Some(x), Some(y), Some(w), Some(h)) = (x, y, w, h) else {
        return Err("A crop region needs x, y, w and h, as fractions 0–1 of the picture.".into());
    };
    let inside = [x, y, w, h].iter().all(|n| (0.0..=1.0).contains(n)) && w > 0.0 && h > 0.0;
    if !inside || x + w > 1.0 + 1e-9 || y + h > 1.0 + 1e-9 {
        return Err(
            "A crop region must stay inside the picture: fractions 0–1, x + w and y + h at most 1."
                .into(),
        );
    }
    Ok(Fit::Crop { x, y, w, h })
}

/// `fit`: "letterbox", "fill", or "crop" with `crop` {x, y, w, h} as
/// fractions of the source frame (a crop region given as `fit` itself works
/// too). `None` when none was given (`parseFit`).
pub fn parse_fit(fit: Option<&Value>, crop: Option<&Value>) -> Result<Option<Fit>, String> {
    let fit = match fit {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) => s.trim().to_lowercase(),
        Some(region @ Value::Object(_)) => return crop_region(region).map(Some),
        Some(_) => return Err(FIT_WRONG.into()),
    };
    match fit.as_str() {
        "letterbox" => Ok(Some(Fit::Letterbox)),
        "fill" => Ok(Some(Fit::Fill)),
        "crop" => match crop {
            Some(region @ Value::Object(_)) => crop_region(region).map(Some),
            _ => Err("fit crop needs crop: {x, y, w, h}.".into()),
        },
        _ => Err(FIT_WRONG.into()),
    }
}

/// One range `{from, to, gain_db}` as (from, to, gain), or what is wrong
/// with it (`parseRange`).
pub fn parse_range(o: &Value, at: &str) -> Result<(f64, f64, f64), String> {
    let first = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| o.get(*k).filter(|v| !v.is_null()))
            .and_then(parse_time)
    };
    let from = first(&["from", "range_from", "from_secs"]);
    let to = first(&["to", "range_to", "to_secs"]);
    let (Some(from), Some(to)) = (from, to) else {
        return Err(format!(
            "{at}needs from and to, times in the clip with to after from."
        ));
    };
    if to <= from {
        return Err(format!(
            "{at}needs from and to, times in the clip with to after from."
        ));
    }
    let gain = number(o.get("gain_db")).unwrap_or(-70.0);
    if !(-70.0..=20.0).contains(&gain) {
        return Err(format!("{at}gain_db is -70 (mute) to +20."));
    }
    Ok((from, to, gain))
}

/// `gain_ranges`: a list of ranges, `None` when none was given.
fn parse_ranges(
    v: Option<&Value>,
    at: &str,
) -> Result<Option<Vec<crate::video::project::RangeSpec>>, String> {
    let list = match v {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(format!("{at}gain_ranges must be a list.")),
    };
    let mut out = Vec::new();
    for (n, r) in list.iter().enumerate() {
        let (from_secs, to_secs, gain_db) = parse_range(r, &format!("{at}gain_ranges[{n}] "))?;
        out.push(crate::video::project::RangeSpec {
            from_secs,
            to_secs,
            gain_db,
        });
    }
    Ok(Some(out))
}

/// A whole frame number from 0, `None` for none, or what is wrong.
fn frame_arg(v: Option<&Value>, name: &str) -> Result<Option<i64>, String> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match number(Some(v)) {
            Some(n) if n >= 0.0 && n.fract() == 0.0 => Ok(Some(n as i64)),
            _ => Err(format!("{name} is a whole frame number from 0.")),
        },
    }
}

/// `in_frame` / `out_frame`, or what is wrong with them.
fn frames_of(o: &Value, at: &str) -> Result<(Option<i64>, Option<i64>), String> {
    let in_frame = frame_arg(o.get("in_frame"), &format!("{at}in_frame"))?;
    let out_frame = frame_arg(o.get("out_frame"), &format!("{at}out_frame"))?;
    if let (Some(i), Some(o)) = (in_frame, out_frame) {
        if o < i {
            return Err(format!("{at}out_frame comes before in_frame."));
        }
    }
    Ok((in_frame, out_frame))
}

/// A speed from 0.25 to 4, `None` for none, or what is wrong with it.
fn speed_arg(v: Option<&Value>, at: &str) -> Result<Option<f64>, String> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match number(Some(v)) {
            Some(n) if (0.25..=4.0).contains(&n) => Ok(Some(n)),
            _ => Err(format!("{at}speed is from 0.25 (a quarter) to 4.")),
        },
    }
}

/// `items`: the main track's clips, or what is wrong with them.
fn parse_items(v: Option<&Value>) -> Result<Vec<CutItemSpec>, String> {
    let empty = Vec::new();
    let list = v.and_then(Value::as_array).unwrap_or(&empty);
    let mut items = Vec::new();
    for (n, o) in list.iter().enumerate() {
        if !o.is_object() {
            return Err(format!("items[{n}] must be an object."));
        }
        let index = number(o.get("index"));
        let path = text(o, "path");
        if index.is_none() == path.is_none() {
            return Err(format!(
                "items[{n}] needs exactly one of index (a clip already in the cut, from 1) or path (a new clip)."
            ));
        }
        let at = format!("items[{n}].");
        let (in_frame, out_frame) = frames_of(o, &at)?;
        let fit = parse_fit(o.get("fit"), o.get("crop")).map_err(|e| format!("items[{n}]: {e}"))?;
        let gain_ranges = parse_ranges(o.get("gain_ranges"), &at)?;
        let speed = speed_arg(o.get("speed"), &at)?;
        let hold_after_secs = number(o.get("hold_after_secs"));
        if hold_after_secs.is_some_and(|h| h <= 0.0 || h > 60.0) {
            return Err(format!(
                "items[{n}].hold_after_secs is more than 0 and at most 60."
            ));
        }
        items.push(CutItemSpec {
            index: index.map(whole),
            path,
            in_secs: number(o.get("in_secs")),
            out_secs: number(o.get("out_secs")),
            in_frame,
            out_frame,
            crossfade_secs: number(o.get("crossfade_secs")),
            fit,
            gain_ranges,
            hold_after_secs,
            speed,
        });
    }
    Ok(items)
}

/// The tool's arguments as a cut, or what is wrong with them (`parseCut`).
pub fn parse_cut(args: &Value) -> Result<CutSpec, String> {
    let items = parse_items(args.get("items"))?;
    let preset = text(args, "preset");
    if preset.as_deref().is_some_and(|p| !PRESETS.contains(&p)) {
        return Err(format!("preset must be one of {}.", PRESETS.join(", ")));
    }
    let editor = match text(args, "editor").map(|e| e.to_lowercase()).as_deref() {
        None => None,
        Some("shotcut") => Some(Format::Shotcut),
        Some("kdenlive") => Some(Format::Kdenlive),
        Some(_) => return Err("editor must be shotcut or kdenlive.".into()),
    };
    let audio = parse_audio(args.get("audio"))?;
    Ok(CutSpec {
        project: text(args, "project"),
        editor,
        preset,
        intro: end_clip(args.get("intro")),
        outro: end_clip(args.get("outro")),
        items,
        audio,
        crossfade_secs: number(args.get("crossfade_secs")),
        normalize: args.get("normalize").and_then(Value::as_bool),
    })
}

fn trim_op(args: &Value, index: u32) -> Result<ProjectOp, String> {
    let in_secs = number(args.get("in_secs"));
    let out_secs = number(args.get("out_secs"));
    let (in_frame, out_frame) = frames_of(args, "")?;
    if in_secs.is_none() && out_secs.is_none() && in_frame.is_none() && out_frame.is_none() {
        return Err("A trim needs in_secs, out_secs, in_frame or out_frame.".into());
    }
    Ok(ProjectOp::Trim {
        index,
        in_secs,
        out_secs,
        in_frame,
        out_frame,
    })
}

fn fit_op(args: &Value, index: u32) -> Result<ProjectOp, String> {
    match parse_fit(args.get("fit"), args.get("crop"))? {
        Some(fit) => Ok(ProjectOp::Fit { index, fit }),
        None => {
            Err("A fit needs \"fit\": letterbox, fill or crop (with crop: {x, y, w, h}).".into())
        }
    }
}

fn remove_ranges_op(args: &Value, index: u32) -> Result<ProjectOp, String> {
    let empty = Vec::new();
    let ranges: Vec<SilenceRange> = args
        .get("ranges")
        .and_then(Value::as_array)
        .unwrap_or(&empty)
        .iter()
        .filter_map(|r| {
            let start = r.get("from").and_then(parse_time)?;
            let end = r.get("to").and_then(parse_time)?;
            (end > start).then_some(SilenceRange { start, end })
        })
        .collect();
    if ranges.is_empty() {
        return Err("remove_ranges needs \"ranges\": [{from, to}] in the clip's own time.".into());
    }
    Ok(ProjectOp::RemoveRanges { index, ranges })
}

fn move_op(args: &Value, index: u32) -> Result<ProjectOp, String> {
    let to = number(args.get("to")).ok_or("A move needs \"to\", the position from 1.")?;
    Ok(ProjectOp::Move {
        from: index,
        to: whole(to),
    })
}

fn hold_op(args: &Value, index: u32) -> Result<ProjectOp, String> {
    let secs = args
        .get("secs")
        .and_then(parse_time)
        .filter(|s| *s > 0.0 && *s <= 60.0)
        .ok_or("A hold needs \"secs\", more than 0 and at most 60.")?;
    let end = match text(args, "end").map(|e| e.to_lowercase()).as_deref() {
        None | Some("last") => HoldEnd::Last,
        Some("first") => HoldEnd::First,
        Some(_) => return Err("end is first or last.".into()),
    };
    let at_secs = optional_time(args.get("at"))
        .map_err(|_| "at is a time in the clip's own time, like 2.5 or \"0:02.5\".")?;
    Ok(ProjectOp::Hold {
        index,
        end,
        at_secs,
        secs,
    })
}

fn speed_op(args: &Value, index: u32) -> Result<ProjectOp, String> {
    match speed_arg(args.get("speed"), "")? {
        Some(factor) => Ok(ProjectOp::Speed { index, factor }),
        None => Err("A speed change needs \"speed\", from 0.25 to 4 (1 is its own).".into()),
    }
}

/// `video_edit`'s arguments as an op, or what is wrong with them (`parseOp`).
pub fn parse_op(args: &Value) -> Result<ProjectOp, String> {
    let op = text(args, "op");
    match op.as_deref() {
        Some("remove_silences") => {
            return Ok(ProjectOp::RemoveSilences {
                index: number(args.get("index")).map(whole),
                min_secs: number(args.get("min_secs")).unwrap_or(1.5),
                pad_secs: number(args.get("pad_secs")).unwrap_or(0.25),
            })
        }
        Some("add_audio") => {
            let path = text(args, "path");
            let at = args.get("start").and_then(parse_time);
            let (Some(path), Some(at_secs)) = (path, at) else {
                return Err(
                    "add_audio needs \"path\", a sound file, and \"start\", where it starts in the video."
                        .into(),
                );
            };
            return Ok(ProjectOp::AddAudio {
                path,
                at_secs,
                lufs: number(args.get("lufs")),
            });
        }
        _ => {}
    }
    let Some(op) = op.filter(|o| EDIT_OPS.contains(&o.as_str())) else {
        return Err(format!("op must be {}.", EDIT_OPS.join(", ")));
    };
    let index = number(args.get("index"))
        .map(whole)
        .ok_or("video_edit needs \"index\", the clip number from 1.")?;
    match op.as_str() {
        "trim" => trim_op(args, index),
        "fit" => fit_op(args, index),
        "gain_range" => {
            let (from_secs, to_secs, gain_db) = parse_range(args, "gain_range ")?;
            Ok(ProjectOp::GainRange {
                index,
                from_secs,
                to_secs,
                gain_db,
            })
        }
        "clear_gain_ranges" => Ok(ProjectOp::ClearGainRanges { index }),
        "hold" => hold_op(args, index),
        "speed" => speed_op(args, index),
        "remove" => Ok(ProjectOp::Remove { index }),
        "move" => move_op(args, index),
        _ => remove_ranges_op(args, index),
    }
}

#[cfg(test)]
mod tests {
    //! The window's cases, from `args.test.ts` and `video.project.test.ts`.
    use super::*;
    use serde_json::json;

    fn cut(args: Value) -> Value {
        serde_json::to_value(parse_cut(&args).unwrap()).unwrap()
    }

    fn cut_err(args: Value) -> String {
        parse_cut(&args).err().unwrap()
    }

    fn op(args: Value) -> Value {
        serde_json::to_value(parse_op(&args).unwrap()).unwrap()
    }

    fn op_err(args: Value) -> String {
        parse_op(&args).err().unwrap()
    }

    #[test]
    fn times_read_seconds_and_clock_times() {
        assert_eq!(parse_time(&json!(75)), Some(75.0));
        assert_eq!(parse_time(&json!("75")), Some(75.0));
        assert_eq!(parse_time(&json!("1:15")), Some(75.0));
        assert_eq!(parse_time(&json!("1:15.5")), Some(75.5));
        assert_eq!(parse_time(&json!("0:01:15")), Some(75.0));
        for v in [
            json!(null),
            json!(""),
            json!("soon"),
            json!("1:2:3:4"),
            json!("1:150"),
            json!(":15"),
            json!("1:15."),
        ] {
            assert_eq!(parse_time(&v), None, "{v}");
        }
    }

    #[test]
    fn a_range_mutes_unless_given_a_gain() {
        assert_eq!(
            parse_range(&json!({"from": "0:01", "to": "0:02", "gain_db": -6}), ""),
            Ok((1.0, 2.0, -6.0))
        );
        assert_eq!(
            parse_range(&json!({"range_from": 1, "range_to": 2}), ""),
            Ok((1.0, 2.0, -70.0))
        );
        assert_eq!(
            parse_range(&json!({"from": 2, "to": 2}), "items[0] "),
            Err("items[0] needs from and to, times in the clip with to after from.".into())
        );
        assert!(parse_range(&json!({"from": 1}), "")
            .unwrap_err()
            .contains("to after from"));
        assert!(parse_range(&json!({"from": 0, "to": 1, "gain_db": 20}), "").is_ok());
        assert_eq!(
            parse_range(&json!({"from": 0, "to": 1, "gain_db": -71}), ""),
            Err("gain_db is -70 (mute) to +20.".into())
        );
    }

    #[test]
    fn the_episode_is_a_string_or_empty() {
        assert_eq!(episode(&json!({"episode": "ep010"})), "ep010");
        assert_eq!(episode(&json!({"episode": 10})), "");
        assert_eq!(episode(&json!({})), "");
    }

    #[test]
    fn a_cut_item_takes_index_or_path() {
        let c = cut(json!({"items": [{"path": "a.mp4", "in_secs": "2"}]}));
        assert_eq!(c["items"][0]["path"], "a.mp4");
        assert_eq!(c["items"][0]["inSecs"], 2.0);
        assert_eq!(c["items"][0]["index"], Value::Null);
        assert_eq!(
            cut(json!({"items": [{"index": 2}]}))["items"][0]["index"],
            2
        );
        assert!(cut_err(json!({"items": [{}]})).contains("exactly one of index"));
        assert!(cut_err(json!({"items": [{"index": 1, "path": "a"}]})).contains("exactly one"));
    }

    #[test]
    fn a_cut_reads_sound_for_the_audio_tracks_or_leaves_it() {
        assert_eq!(cut(json!({"items": []}))["audio"], Value::Null);
        let c = cut(json!({"items": [], "audio": [
            {"path": "ep010/voice.wav", "at": "0:12.5"},
            {"index": 1, "at": 3, "lufs": -30}
        ]}));
        assert_eq!(c["audio"][0]["atSecs"], 12.5);
        assert_eq!(c["audio"][1]["index"], 1);
        assert_eq!(c["audio"][1]["lufs"], -30.0);
        assert_eq!(cut(json!({"items": [], "audio": []}))["audio"], json!([]));
        assert!(cut_err(json!({"items": [], "audio": [{"at": 1}]}))
            .contains("audio[0] needs exactly one"));
        assert!(
            cut_err(json!({"items": [], "audio": [{"path": "a.wav", "at": "soon"}]}))
                .contains("must be a time")
        );
        assert!(cut_err(json!({"items": [], "audio": "a.wav"})).contains("must be a list"));
    }

    #[test]
    fn a_cut_checks_the_preset_editor_and_intro() {
        assert!(cut_err(json!({"items": [], "preset": "720p"})).contains("preset must be one of"));
        assert_eq!(
            cut(json!({"items": [], "preset": "720p24"}))["preset"],
            "720p24"
        );
        assert_eq!(
            cut(json!({"items": [], "editor": "Shotcut"}))["editor"],
            "shotcut"
        );
        assert_eq!(
            cut_err(json!({"items": [], "editor": "premiere"})),
            "editor must be shotcut or kdenlive."
        );
        assert_eq!(
            end_clip(Some(&json!("settings"))),
            Some(EndClip::Settings(true))
        );
        assert_eq!(end_clip(Some(&json!(true))), Some(EndClip::Settings(true)));
        assert_eq!(
            end_clip(Some(&json!("none"))),
            Some(EndClip::Settings(false))
        );
        assert_eq!(
            end_clip(Some(&json!("intro001/intro.mp4"))),
            Some(EndClip::Path("intro001/intro.mp4".into()))
        );
        assert_eq!(end_clip(None), None);
    }

    #[test]
    fn trim_remove_and_move() {
        assert_eq!(
            op(json!({"op": "trim", "index": 2, "in_secs": 3})),
            json!({"op": "trim", "index": 2, "inSecs": 3.0, "outSecs": null, "inFrame": null, "outFrame": null})
        );
        assert!(op_err(json!({"op": "trim", "index": 2})).contains("in_secs, out_secs"));
        assert_eq!(
            op(json!({"op": "move", "index": 3, "to": 1})),
            json!({"op": "move", "from": 3, "to": 1})
        );
        assert!(op_err(json!({"op": "move", "index": 3})).contains("\"to\""));
        assert!(op_err(json!({"op": "split", "index": 1})).contains("trim, fit, gain_range"));
        assert!(op_err(json!({"op": "remove"})).contains("\"index\""));
    }

    #[test]
    fn trims_on_exact_frames() {
        let t = op(json!({"op": "trim", "index": 1, "in_frame": 1}));
        assert_eq!(t["inFrame"], 1);
        assert_eq!(t["outFrame"], Value::Null);
        assert!(op_err(json!({"op": "trim", "index": 1, "in_frame": 1.5}))
            .contains("whole frame number"));
        assert!(
            op_err(json!({"op": "trim", "index": 1, "in_frame": 9, "out_frame": 3}))
                .contains("out_frame comes before in_frame")
        );
    }

    #[test]
    fn fits() {
        assert_eq!(
            op(json!({"op": "fit", "index": 2, "fit": "fill"})),
            json!({"op": "fit", "index": 2, "fit": {"mode": "fill"}})
        );
        let crop = op(
            json!({"op": "fit", "index": 2, "fit": "crop", "crop": {"x": 0.25, "y": 0, "w": 0.5, "h": 1}}),
        );
        assert_eq!(crop["fit"]["mode"], "crop");
        assert_eq!(crop["fit"]["w"], 0.5);
        assert!(op_err(json!({"op": "fit", "index": 2})).contains("A fit needs"));
        assert_eq!(parse_fit(None, None), Ok(None));
        assert_eq!(
            parse_fit(Some(&json!("Letterbox")), None),
            Ok(Some(Fit::Letterbox))
        );
        assert_eq!(
            parse_fit(Some(&json!({"x": 0, "y": 0.1, "w": 1, "h": 0.8})), None),
            Ok(Some(Fit::Crop {
                x: 0.0,
                y: 0.1,
                w: 1.0,
                h: 0.8
            }))
        );
        assert!(parse_fit(Some(&json!("crop")), None)
            .unwrap_err()
            .contains("needs crop"));
        assert!(parse_fit(
            Some(&json!("crop")),
            Some(&json!({"x": 0.6, "y": 0, "w": 0.5, "h": 1}))
        )
        .unwrap_err()
        .contains("inside the picture"));
        assert!(parse_fit(Some(&json!("stretch")), None)
            .unwrap_err()
            .contains("letterbox, fill or crop"));
        let c = cut(
            json!({"items": [{"path": "a.webm", "fit": "fill", "in_frame": 1, "out_frame": 96}]}),
        );
        assert_eq!(c["items"][0]["fit"], json!({"mode": "fill"}));
        assert_eq!(c["items"][0]["outFrame"], 96);
        assert!(
            cut_err(json!({"items": [{"path": "a.webm", "fit": "wide"}]}))
                .contains("items[0]: fit")
        );
    }

    #[test]
    fn gain_ranges_mute_by_default() {
        assert_eq!(
            op(json!({"op": "gain_range", "index": 2, "range_from": "0:01", "range_to": "0:01.5"})),
            json!({"op": "gainRange", "index": 2, "fromSecs": 1.0, "toSecs": 1.5, "gainDb": -70.0})
        );
        assert!(
            op_err(json!({"op": "gain_range", "index": 2, "range_from": 3, "range_to": 2}))
                .contains("to after from")
        );
        assert!(op_err(
            json!({"op": "gain_range", "index": 2, "range_from": 1, "range_to": 2, "gain_db": 30})
        )
        .contains("+20"));
        assert_eq!(
            op(json!({"op": "clear_gain_ranges", "index": 2})),
            json!({"op": "clearGainRanges", "index": 2})
        );
        let c = cut(
            json!({"items": [{"path": "a.mp4", "gain_ranges": [{"from": 1, "to": 2, "gain_db": -6}]}]}),
        );
        assert_eq!(
            c["items"][0]["gainRanges"],
            json!([{"fromSecs": 1.0, "toSecs": 2.0, "gainDb": -6.0}])
        );
        assert!(
            cut_err(json!({"items": [{"path": "a.mp4", "gain_ranges": [{"from": 1}]}]}))
                .contains("items[0].gain_ranges[0]")
        );
    }

    #[test]
    fn holds() {
        assert_eq!(
            op(json!({"op": "hold", "index": 1, "secs": 1.5})),
            json!({"op": "hold", "index": 1, "end": "last", "atSecs": null, "secs": 1.5})
        );
        assert_eq!(
            op(json!({"op": "hold", "index": 1, "secs": 1, "end": "first"}))["end"],
            "first"
        );
        assert_eq!(
            op(json!({"op": "hold", "index": 1, "secs": 1, "at": "0:02"}))["atSecs"],
            2.0
        );
        assert!(op_err(json!({"op": "hold", "index": 1})).contains("\"secs\""));
        assert!(
            op_err(json!({"op": "hold", "index": 1, "secs": 1, "end": "middle"}))
                .contains("first or last")
        );
        assert_eq!(
            cut(json!({"items": [{"path": "a.mp4", "hold_after_secs": 2}]}))["items"][0]
                ["holdAfterSecs"],
            2.0
        );
        assert!(
            cut_err(json!({"items": [{"path": "a.mp4", "hold_after_secs": 99}]}))
                .contains("at most 60")
        );
    }

    #[test]
    fn speeds() {
        assert_eq!(
            op(json!({"op": "speed", "index": 2, "speed": 0.5})),
            json!({"op": "speed", "index": 2, "factor": 0.5})
        );
        assert!(op_err(json!({"op": "speed", "index": 2})).contains("\"speed\""));
        assert!(op_err(json!({"op": "speed", "index": 2, "speed": 8}))
            .contains("0.25 (a quarter) to 4"));
        assert_eq!(
            cut(json!({"items": [{"path": "a.mp4", "speed": 2}]}))["items"][0]["speed"],
            2.0
        );
    }

    #[test]
    fn removing_ranges_silences_and_adding_sound() {
        let r = op(
            json!({"op": "remove_ranges", "index": 1, "ranges": [{"from": "0:01", "to": 2}, {"from": 5, "to": 4}]}),
        );
        assert_eq!(r["ranges"], json!([{"start": 1.0, "end": 2.0}]));
        assert!(op_err(json!({"op": "remove_ranges", "index": 1})).contains("\"ranges\""));
        assert_eq!(
            op(json!({"op": "remove_silences"})),
            json!({"op": "removeSilences", "index": null, "minSecs": 1.5, "padSecs": 0.25})
        );
        assert_eq!(
            op(json!({"op": "add_audio", "path": "a.wav", "start": "1:04.2"})),
            json!({"op": "addAudio", "path": "a.wav", "atSecs": 64.2, "lufs": null})
        );
        assert!(op_err(json!({"op": "add_audio", "path": "a.wav"})).contains("\"start\""));
    }
}
