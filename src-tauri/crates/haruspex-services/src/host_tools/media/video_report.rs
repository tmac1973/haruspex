//! What the video tools tell the model: an episode's clips and a project's
//! cut, as short lines it can act on. The window's `src/lib/video/report.ts`,
//! word for word.

use crate::video::format::{AudioItem, Format, ProjectSummary, SummaryItem};
use crate::video::probe::{ClipInfo, EpisodeProbe};
use crate::video::project::{CutResult, VideoSettings};
use crate::video::timeline::Fit;
use crate::video::transcribe::TimelineTranscript;

/// The most gain loudness evening adds, as `MAX_GAIN` in `loudness.rs`.
const MAX_GAIN_DB: f64 = 20.0;

/// How much of the cut's speech one answer holds, in characters.
pub const TRANSCRIPT_CAP: usize = 12_000;

/// `12:03`, or `1:02:03` past an hour.
pub fn format_duration(secs: f64) -> String {
    let total = secs.round().max(0.0) as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `1:02.5`: minutes, seconds and a tenth, precise enough to trim by.
pub fn format_time(secs: f64) -> String {
    let tenths = (secs * 10.0).round().max(0.0) as u64;
    let m = tenths / 600;
    let s = (tenths % 600) as f64 / 10.0;
    format!("{m}:{s:04.1}")
}

/// A rate as the window shows one: whole, or to two places.
fn rate(fps: f64) -> String {
    if fps.fract() == 0.0 {
        format!("{fps}")
    } else {
        format!("{fps:.2}")
    }
}

fn format_fps(num: u32, den: u32) -> String {
    if num == 0 || den == 0 {
        return "?".into();
    }
    rate(num as f64 / den as f64)
}

/// `+3.5`, `-9.5`, `+0`: a gain with its sign.
fn signed(db: f64) -> String {
    if db > 0.0 {
        format!("+{db}")
    } else {
        format!("{db}")
    }
}

fn plural(n: u32, one: &str) -> String {
    if n == 1 {
        format!("{n} {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// One line per clip: `ep010/raw/obs.mp4 · 32:23 · 1920×1080 @ 60 · h264 · aac 2ch`.
pub fn clip_line(c: &ClipInfo) -> String {
    let mut parts = vec![c.path.clone(), format_duration(c.duration_secs)];
    match &c.video {
        Some(v) => {
            parts.push(format!(
                "{}×{} @ {}",
                v.width,
                v.height,
                format_fps(v.fps_num, v.fps_den)
            ));
            parts.push(v.codec.clone());
            if matches!(v.rotation.abs(), 90 | 270) {
                parts.push(format!("rotated {}°", v.rotation));
            }
        }
        None => parts.push("sound only".into()),
    }
    match c.audio.first() {
        None => parts.push("no sound".into()),
        Some(a) => {
            parts.push(format!("{} {}ch", a.codec, a.channels));
            if c.audio.len() > 1 {
                parts.push(format!("{} audio tracks", c.audio.len()));
            }
        }
    }
    parts.join(" · ")
}

/// What differs between the clips, which decides how a render treats them.
pub fn mix_notes(clips: &[ClipInfo]) -> Vec<String> {
    use std::collections::HashSet;
    let video: Vec<_> = clips.iter().filter_map(|c| c.video.as_ref()).collect();
    let sizes: HashSet<_> = video.iter().map(|v| (v.width, v.height)).collect();
    let rates: HashSet<_> = video
        .iter()
        .map(|v| format_fps(v.fps_num, v.fps_den))
        .collect();
    let codecs: HashSet<_> = video.iter().map(|v| v.codec.as_str()).collect();
    let mut notes = Vec::new();
    if sizes.len() > 1 || rates.len() > 1 || codecs.len() > 1 {
        notes.push(
            "Mixed sources (different size, frame rate or codec): a render scales them to the project format."
                .to_string(),
        );
    }
    if clips
        .iter()
        .any(|c| c.video.is_some() && c.audio.is_empty())
    {
        notes.push("Some clips have no sound.".into());
    }
    notes
}

pub fn probe_report(episode: &str, probe: &EpisodeProbe, settings: &VideoSettings) -> String {
    let where_ = if episode.trim().is_empty() {
        "the working folder"
    } else {
        episode.trim()
    };
    let mut lines = Vec::new();
    if probe.clips.is_empty() {
        lines.push(format!("No video or audio files in {where_}."));
    } else {
        lines.push(format!("{} clips in {where_}:", probe.clips.len()));
        lines.extend(probe.clips.iter().map(|c| format!("- {}", clip_line(c))));
        let total: f64 = probe.clips.iter().map(|c| c.duration_secs).sum();
        lines.push(format!("Total: {}.", format_duration(total)));
        lines.extend(mix_notes(&probe.clips));
    }
    if !probe.unreadable.is_empty() {
        lines.push("Could not read:".into());
        lines.extend(probe.unreadable.iter().map(|u| format!("- {u}")));
    }
    if !settings.intro.trim().is_empty() {
        lines.push(format!(
            "Intro (Settings → Video editing): {}",
            settings.intro
        ));
    }
    if !settings.outro.trim().is_empty() {
        lines.push(format!(
            "Outro (Settings → Video editing): {}",
            settings.outro
        ));
    }
    let candidates: Vec<&str> = probe
        .intro_candidates
        .iter()
        .filter(|p| !probe.clips.iter().any(|c| &c.path == *p))
        .map(String::as_str)
        .collect();
    if !candidates.is_empty() {
        lines.push(format!(
            "Possible intro/outro files: {}",
            candidates.join(", ")
        ));
    }
    lines.join("\n")
}

/// `2. ep010/raw/a.mp4 · at 0:05.0 · 2:00.0 long · clip 0:10.0–2:10.0`.
pub fn item_line(i: &SummaryItem) -> String {
    let mut parts = vec![
        format!("{}. {}", i.index, i.path),
        format!("at {}", format_time(i.start_secs)),
        format!("{} long", format_time(i.duration_secs)),
        format!(
            "clip {}–{}",
            format_time(i.source_in_secs),
            format_time(i.source_out_secs)
        ),
    ];
    if let Some(x) = i.crossfade_in_secs {
        parts.push(format!("crossfades in over {x:.1} s"));
    }
    if let Some(gain) = i.gain_db {
        let most = if gain >= MAX_GAIN_DB - 0.05 {
            ", the most allowed"
        } else {
            ""
        };
        let limited = if i.limited { ", peaks limited" } else { "" };
        parts.push(format!("gain {} dB{most}{limited}", signed(gain)));
    }
    match i.fit {
        Some(Fit::Fill) => parts.push("fills the frame".into()),
        Some(Fit::Crop { x, y, w, h }) => {
            let pct = |n: f64| format!("{}%", (n * 100.0).round());
            parts.push(format!(
                "cropped to {}×{} at {}, {}",
                pct(w),
                pct(h),
                pct(x),
                pct(y)
            ));
        }
        _ => {}
    }
    if i.speed != 1.0 {
        parts.push(format!("at {}× speed", i.speed));
    }
    for r in &i.gain_ranges {
        let what = if r.gain_db <= -60.0 {
            "muted".to_string()
        } else {
            format!("{} dB", signed(r.gain_db))
        };
        parts.push(format!(
            "{what} {}–{} of the clip",
            format_time(r.from_secs),
            format_time(r.to_secs)
        ));
    }
    if !i.has_video {
        parts.push("sound only".into());
    }
    if !i.has_audio {
        parts.push("no sound".into());
    }
    if i.effects > 0 {
        parts.push(format!(
            "{} added in the editor",
            plural(i.effects, "effect")
        ));
    }
    parts.join(" · ")
}

/// `1. A1 · ep010/voice.wav · at 0:03.0 · 0:12.0 long · gain +2 dB`.
pub fn audio_line(a: &AudioItem) -> String {
    let mut parts = vec![
        format!("{}. {} · {}", a.index, a.track, a.path),
        format!("at {}", format_time(a.start_secs)),
        format!("{} long", format_time(a.duration_secs)),
        format!(
            "file {}–{}",
            format_time(a.source_in_secs),
            format_time(a.source_out_secs)
        ),
    ];
    if let Some(gain) = a.gain_db {
        let limited = if a.limited { ", peaks limited" } else { "" };
        parts.push(format!("gain {} dB{limited}", signed(gain)));
    }
    if let Some(lufs) = a.lufs {
        parts.push(format!("set to {lufs} LUFS"));
    }
    parts.join(" · ")
}

/// Each project format's editor, as the user knows it.
pub fn editor_name(editor: Format) -> &'static str {
    match editor {
        Format::Shotcut => "Shotcut",
        Format::Kdenlive => "Kdenlive",
    }
}

pub fn summary_report(p: &ProjectSummary) -> String {
    let version = if p.editor_version.is_empty() {
        "?"
    } else {
        &p.editor_version
    };
    let mut lines = vec![format!(
        "{} · {}×{} @ {} fps · {} long · {} {version}",
        p.project,
        p.width,
        p.height,
        rate(p.fps),
        format_duration(p.total_secs),
        editor_name(p.editor)
    )];
    if let Some(why) = &p.read_only {
        lines.push(why.clone());
    }
    if p.items.is_empty() {
        lines.push("The main track (V1/A1) is empty.".into());
    } else {
        lines.push("Main track (V1/A1), in order:".into());
    }
    lines.extend(p.items.iter().map(item_line));
    if !p.audio.is_empty() {
        lines.push("Audio tracks, under the picture (video_cut's audio), in time order:".into());
        lines.extend(p.audio.iter().map(audio_line));
    }
    if !p.other_clips.is_empty() {
        lines.push("On other tracks (not edited by these tools):".into());
        lines.extend(p.other_clips.iter().map(|c| {
            format!(
                "- {}: {} {}–{}",
                c.track,
                c.path,
                format_time(c.start_secs),
                format_time(c.end_secs)
            )
        }));
    }
    let mut extras = Vec::new();
    if p.mixes > 0 {
        extras.push(format!(
            "{} on the main track",
            plural(p.mixes, "crossfade")
        ));
    }
    if p.guides > 0 {
        extras.push(plural(p.guides, "guide"));
    }
    if !extras.is_empty() {
        lines.push(extras.join(" · "));
    }
    lines.join("\n")
}

/// What to do when the project is open in its editor while Haruspex changes it.
pub fn editor_open_note(editor: Format) -> String {
    let name = editor_name(editor);
    format!(
        "If this project is open in {name}, close it without saving and reopen it, or {name} will overwrite these changes."
    )
}

pub fn cut_report(r: &CutResult) -> String {
    let made = if r.created { "Made" } else { "Saved" };
    let mut lines = vec![
        format!("{made} {}.", r.summary.project),
        summary_report(&r.summary),
    ];
    lines.extend(r.notes.iter().cloned());
    lines.push(editor_open_note(r.summary.editor));
    lines.join("\n")
}

/// How the clips with no transcript are named: their numbers, with their
/// files when known.
fn untranscribed_note(t: &TimelineTranscript, items: &[SummaryItem]) -> String {
    let named: Vec<String> = t
        .untranscribed
        .iter()
        .map(|i| match items.iter().find(|x| x.index == *i) {
            Some(x) => format!("{i} ({})", x.path),
            None => i.to_string(),
        })
        .collect();
    if named.len() == 1 {
        format!("Clip {} has no transcript yet.", named[0])
    } else {
        format!("Clips {} have no transcript yet.", named.join(", "))
    }
}

/// The cut's speech from `from` (s, in the video's time), `[h:mm:ss] text`,
/// as long as it fits in `cap`. `items`, the project's main track, names the
/// clips with no transcript.
pub fn timeline_transcript_report(
    t: &TimelineTranscript,
    from: f64,
    items: &[SummaryItem],
    cap: usize,
) -> String {
    let mut lines = vec![if from > 0.0 {
        format!(
            "The cut's speech from {}, in the video's time:",
            format_time(from)
        )
    } else {
        "The cut's speech, in the video's time:".to_string()
    }];
    let mut used = 0;
    for l in &t.lines {
        if l.start < from - 0.05 {
            continue;
        }
        let source = if l.audio {
            format!(" (audio {})", l.index)
        } else {
            String::new()
        };
        let line = format!("[{}]{source} {}", format_duration(l.start), l.text);
        let length = line.encode_utf16().count();
        if used + length > cap {
            // Say where the rest starts, so it isn't read as speech that isn't there.
            let at = format_time(l.start);
            lines.push(format!(
                "… (cut here to fit; the rest starts at {at}: ask again with transcript_from: \"{at}\")"
            ));
            break;
        }
        lines.push(line);
        used += length + 1;
    }
    if t.lines.is_empty() {
        lines.push("(nothing transcribed yet: use video_transcribe)".into());
    }
    if !t.untranscribed.is_empty() {
        lines.push(untranscribed_note(t, items));
    }
    let n = &t.untranscribed_audio;
    if !n.is_empty() {
        let list: Vec<String> = n.iter().map(u32::to_string).collect();
        let (s, has) = if n.len() == 1 {
            ("", "has")
        } else {
            ("s", "have")
        };
        lines.push(format!(
            "Audio-track item{s} {} {has} no transcript yet.",
            list.join(", ")
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    //! The window's cases, from `video.test.ts` and `video.project.test.ts`.
    use super::*;
    use crate::video::format::{OtherClip, SummaryRange};
    use crate::video::probe::{AudioStream, VideoStream};
    use crate::video::transcribe::TimelineLine;

    fn obs() -> ClipInfo {
        ClipInfo {
            path: "ep010/raw/obs.mp4".into(),
            duration_secs: 1943.25,
            size_bytes: 1,
            video: Some(VideoStream {
                codec: "h264".into(),
                width: 1920,
                height: 1080,
                fps_num: 60,
                fps_den: 1,
                pix_fmt: "yuv420p".into(),
                rotation: 0,
            }),
            audio: vec![AudioStream {
                index: 1,
                codec: "aac".into(),
                channels: 2,
                sample_rate: 48000,
            }],
        }
    }

    fn item(index: u32, path: &str) -> SummaryItem {
        SummaryItem {
            index,
            path: path.into(),
            source_in_secs: 0.0,
            source_out_secs: 5.0,
            start_secs: 0.0,
            duration_secs: 5.0,
            effects: 0,
            has_video: true,
            has_audio: true,
            crossfade_in_secs: None,
            gain_db: None,
            limited: false,
            fit: None,
            gain_ranges: vec![],
            speed: 1.0,
        }
    }

    fn summary() -> ProjectSummary {
        let second = SummaryItem {
            source_in_secs: 10.0,
            source_out_secs: 130.5,
            start_secs: 5.0,
            duration_secs: 120.5,
            effects: 1,
            crossfade_in_secs: Some(1.0),
            gain_db: Some(3.5),
            limited: true,
            ..item(2, "ep010/raw/obs.mp4")
        };
        let audio = |index: u32, track: &str, path: &str, start: f64, secs: f64| AudioItem {
            index,
            track: track.into(),
            path: path.into(),
            start_secs: start,
            duration_secs: secs,
            source_in_secs: 0.0,
            source_out_secs: secs,
            gain_db: None,
            limited: false,
            lufs: None,
        };
        ProjectSummary {
            project: "ep010/ep010.kdenlive".into(),
            width: 1920,
            height: 1080,
            fps: 60.0,
            editor: Format::Kdenlive,
            editor_version: "26.08.2".into(),
            read_only: None,
            items: vec![item(1, "intro001/intro.mp4"), second],
            audio: vec![
                AudioItem {
                    gain_db: Some(2.0),
                    ..audio(1, "A2", "ep010/voice.wav", 12.5, 30.0)
                },
                AudioItem {
                    gain_db: Some(-9.5),
                    lufs: Some(-30.0),
                    ..audio(2, "A3", "ep010/bed.mp3", 0.0, 125.5)
                },
            ],
            other_clips: vec![OtherClip {
                track: "V2".into(),
                path: "logo.png".into(),
                start_secs: 0.0,
                end_secs: 3.0,
            }],
            mixes: 1,
            guides: 2,
            total_secs: 125.5,
        }
    }

    #[test]
    fn durations_and_times() {
        assert_eq!(format_duration(5.04), "0:05");
        assert_eq!(format_duration(1943.25), "32:23");
        assert_eq!(format_duration(3723.0), "1:02:03");
        assert_eq!(format_time(0.0), "0:00.0");
        assert_eq!(format_time(65.04), "1:05.0");
        assert_eq!(format_time(3725.55), "62:05.6");
    }

    #[test]
    fn a_rotated_ntsc_phone_clip_and_a_sound_only_file() {
        let mut phone = obs();
        phone.path = "ep010/phone.mov".into();
        let v = phone.video.as_mut().unwrap();
        (v.width, v.height, v.fps_num, v.fps_den, v.rotation) = (1080, 1920, 30000, 1001, 90);
        assert!(clip_line(&phone).contains("1080×1920 @ 29.97 · h264 · rotated 90°"));
        let wav = ClipInfo {
            path: "m.wav".into(),
            video: None,
            ..obs()
        };
        assert!(clip_line(&wav).contains("sound only"));
    }

    #[test]
    fn mixed_sources_are_noted() {
        assert!(mix_notes(&[obs(), obs()]).is_empty());
        let mut other = obs();
        other.video.as_mut().unwrap().fps_num = 30;
        assert!(mix_notes(&[obs(), other])[0].contains("Mixed sources"));
    }

    #[test]
    fn a_probe_lists_clips_the_settings_intro_and_candidates() {
        let settings = VideoSettings {
            intro: "/elsewhere/intro.mp4".into(),
            ..Default::default()
        };
        let probe = EpisodeProbe {
            clips: vec![obs()],
            unreadable: vec!["ep010/broken.mp4: moov atom not found".into()],
            intro_candidates: vec!["intro001/intro.mp4".into()],
        };
        let text = probe_report("ep010", &probe, &settings);
        assert!(text.contains("1 clips in ep010:"));
        assert!(text.contains("- ep010/raw/obs.mp4 · 32:23 · 1920×1080 @ 60 · h264 · aac 2ch"));
        assert!(text.contains("moov atom not found"));
        assert!(text.contains("Intro (Settings → Video editing): /elsewhere/intro.mp4"));
        assert!(text.contains("Possible intro/outro files: intro001/intro.mp4"));
        let empty = EpisodeProbe {
            clips: vec![],
            unreadable: vec![],
            intro_candidates: vec![],
        };
        assert_eq!(
            probe_report("", &empty, &VideoSettings::default()),
            "No video or audio files in the working folder."
        );
    }

    #[test]
    fn the_summary_numbers_the_main_track_and_lists_the_rest() {
        let text = summary_report(&summary());
        assert!(text.contains("ep010/ep010.kdenlive · 1920×1080 @ 60 fps · 2:06 long"));
        assert!(text.contains(
            "2. ep010/raw/obs.mp4 · at 0:05.0 · 2:00.5 long · clip 0:10.0–2:10.5 · crossfades in over 1.0 s · gain +3.5 dB, peaks limited · 1 effect added in the editor"
        ));
        assert!(text.contains("- V2: logo.png 0:00.0–0:03.0"));
        assert!(
            text.contains("Audio tracks, under the picture (video_cut's audio), in time order:")
        );
        assert!(text.contains(
            "1. A2 · ep010/voice.wav · at 0:12.5 · 0:30.0 long · file 0:00.0–0:30.0 · gain +2 dB"
        ));
        assert!(text.contains("2. A3 · ep010/bed.mp3 · at 0:00.0 · 2:05.5 long"));
        assert!(text.contains("gain -9.5 dB · set to -30 LUFS"));
        assert!(text.contains("1 crossfade on the main track · 2 guides"));
    }

    #[test]
    fn item_lines_show_the_most_gain_ranges_and_speed() {
        let s = summary();
        let at = SummaryItem {
            gain_db: Some(20.0),
            limited: false,
            ..s.items[1].clone()
        };
        assert!(item_line(&at).contains("gain +20 dB, the most allowed"));
        let less = SummaryItem {
            gain_db: Some(17.9),
            ..at
        };
        assert!(!item_line(&less).contains("the most"));
        let muted = SummaryItem {
            gain_ranges: vec![SummaryRange {
                from_secs: 12.4,
                to_secs: 13.0,
                gain_db: -70.0,
            }],
            ..s.items[0].clone()
        };
        assert!(item_line(&muted).contains("muted 0:12.4–0:13.0 of the clip"));
        let slow = SummaryItem {
            speed: 0.5,
            ..s.items[0].clone()
        };
        assert!(item_line(&slow).contains("at 0.5× speed"));
        assert!(!item_line(&s.items[0]).contains("speed"));
    }

    #[test]
    fn a_cut_report_says_what_was_made_and_warns_about_the_editor() {
        let r = CutResult {
            summary: summary(),
            notes: vec!["Clips on other tracks did not move.".into()],
            created: true,
        };
        let text = cut_report(&r);
        assert!(text.starts_with("Made ep010/ep010.kdenlive."));
        assert!(text.contains("Clips on other tracks did not move."));
        assert!(text.contains("open in Kdenlive, close it without saving"));
    }

    fn line(start: f64, text: &str, index: u32, audio: bool) -> TimelineLine {
        TimelineLine {
            start,
            end: start + 1.0,
            text: text.into(),
            index,
            audio,
            words: vec![],
        }
    }

    fn long_transcript() -> TimelineTranscript {
        TimelineTranscript {
            project: "ep010/ep010.kdenlive".into(),
            lines: (0..400)
                .map(|i| line(5.0 + i as f64, &"words ".repeat(5), 2, false))
                .collect(),
            untranscribed: vec![1],
            untranscribed_audio: vec![],
            total_secs: 405.0,
        }
    }

    #[test]
    fn the_cut_s_speech_marks_audio_tracks_and_names_what_has_none() {
        let t = TimelineTranscript {
            lines: vec![line(12.5, "Hello there.", 1, true)],
            untranscribed_audio: vec![2],
            ..long_transcript()
        };
        let text = timeline_transcript_report(&t, 0.0, &[], TRANSCRIPT_CAP);
        assert!(text.contains("[0:13] (audio 1) Hello there."));
        assert!(text.contains("Audio-track item 2 has no transcript yet."));
        let named =
            timeline_transcript_report(&long_transcript(), 0.0, &summary().items, TRANSCRIPT_CAP);
        assert!(named.contains("Clip 1 (intro001/intro.mp4) has no transcript yet."));
    }

    #[test]
    fn a_cut_off_transcript_says_where_it_goes_on() {
        let t = long_transcript();
        let text = timeline_transcript_report(&t, 0.0, &[], 2000);
        let at = text
            .split("the rest starts at ")
            .nth(1)
            .and_then(|s| s.split(": ask").next())
            .unwrap();
        assert!(text.contains(&format!("ask again with transcript_from: \"{at}\"")));
        let rest = timeline_transcript_report(&t, 65.0, &[], 2000);
        assert!(rest.contains("The cut's speech from 1:05.0, in the video's time:"));
        assert!(rest.lines().nth(1).unwrap().starts_with("[1:05] words"));
    }
}
