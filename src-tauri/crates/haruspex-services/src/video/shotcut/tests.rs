use super::doc::{Doc, OURS};
use super::edit::{apply, current};
use super::*;
use crate::video::mlt::fps::Fps;
use crate::video::timeline::{Fit, GainRange, Media, Placement, Source};
use std::path::Path;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/video/shotcut/fixtures")
            .join(name),
    )
    .unwrap()
}

/// Three clips on V1 (a crossfade made in Shotcut between the first two, a
/// gap, a text filter on the third), an image on V2 and a marker.
fn edited() -> Doc {
    Doc::parse(
        fixture("edited-26.6.mlt"),
        Some(Path::new("/videos/ep12/ep12.mlt")),
    )
    .unwrap()
}

fn empty() -> Doc {
    Doc::parse(
        template_text("1080p30", Path::new("/videos")).unwrap(),
        None,
    )
    .unwrap()
}

fn reparse(text: String) -> Doc {
    Doc::parse(text, Some(Path::new("/videos/ep12/ep12.mlt"))).unwrap()
}

fn media(resource: &str, secs: f64, fps: Fps) -> Media {
    Media {
        resource: resource.into(),
        length: fps.frames(secs),
        video_index: Some(0),
        audio_index: Some(1),
        file_size: 1234,
        file_hash: "0".repeat(32),
    }
}

fn new(m: Media) -> Placement {
    Placement::of(Source::New(m))
}

fn keep(i: usize) -> Placement {
    Placement::of(Source::Existing(i))
}

#[test]
fn a_shotcut_project_reads() {
    let doc = edited();
    assert_eq!(doc.version, "26.6.25");
    assert_eq!(doc.fps, Fps { num: 30, den: 1 });
    assert_eq!(doc.root_dir, "/videos/ep12");
    let names: Vec<&str> = doc.tracks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["V1", "V2", "A1"]);
    assert_eq!(doc.main, Some(0));
    let got: Vec<(String, i64, i64, i64)> = doc
        .items
        .iter()
        .map(|i| (i.chain.clone(), i.in_frame, i.out_frame, i.start))
        .collect();
    assert_eq!(
        got,
        [
            ("chain0".into(), 0, 164, 0),
            ("chain1".into(), 30, 209, 150),
            ("chain2".into(), 0, 179, 360)
        ]
    );
    assert_eq!(doc.fades.len(), 1);
    assert!(!doc.fades[0].ours);
    assert_eq!(doc.items[1].fade_in, Some(0));
    assert_eq!(doc.items[0].fade_out, Some(0));
    assert_eq!(doc.sequence_end(), 540);
    assert!(doc.editable().is_ok());
}

#[test]
fn the_summary_names_shotcut_and_counts_what_the_user_made() {
    let doc = edited();
    let s = summary(&doc, "/videos", Path::new("/videos/ep12/ep12.mlt"));
    assert_eq!(s.editor, crate::video::format::Format::Shotcut);
    assert_eq!(s.editor_version, "26.6.25");
    assert_eq!(s.project, "ep12/ep12.mlt");
    assert_eq!(s.items.len(), 3);
    assert_eq!(s.items[0].path, "ep12/a.mp4");
    assert_eq!(s.items[1].crossfade_in_secs, Some(0.5));
    assert_eq!(s.items[2].effects, 1);
    assert_eq!(s.items[2].start_secs, 12.0);
    assert!(s.items.iter().all(|i| i.has_audio && i.has_video));
    assert_eq!(s.mixes, 1);
    assert_eq!(s.guides, 1);
    assert_eq!(s.other_clips.len(), 1);
    assert_eq!(s.other_clips[0].track, "V2");
    assert_eq!(s.other_clips[0].start_secs, 2.0);
    assert_eq!(s.total_secs, 18.0);
}

#[test]
fn spans_map_the_cut_back_to_its_sources() {
    let doc = edited();
    let spans = timeline_map::spans(&doc);
    assert_eq!(spans[1].file, Path::new("/videos/ep12/b.mp4"));
    let (s, at) = crate::video::timeline::source_at(&spans, 1.0).unwrap();
    assert_eq!((s.index, at), (1, 1.0));
    // In the middle of the crossfade, the clip coming in shows.
    let (s, at) = crate::video::timeline::source_at(&spans, 5.25).unwrap();
    assert_eq!(s.index, 2);
    assert!((at - 1.25).abs() < 1e-9);
    // In the gap, nothing.
    assert!(crate::video::timeline::source_at(&spans, 11.5).is_none());
    let (s, at) = crate::video::timeline::source_at(&spans, 17.0).unwrap();
    assert_eq!((s.index, at), (3, 5.0));
}

#[test]
fn a_no_op_edit_changes_no_byte() {
    let doc = edited();
    let out = apply(&doc, &current(&doc)).unwrap();
    assert_eq!(out.text, doc.text);
    assert!(out.notes.is_empty());
    let empty = empty();
    assert_eq!(apply(&empty, &current(&empty)).unwrap().text, empty.text);
}

#[test]
fn a_cut_on_the_template_with_crossfades_reads_back_the_same() {
    let doc = empty();
    let fps = doc.fps;
    let mut wanted = vec![
        new(media("a.mp4", 10.0, fps)),
        new(media("b.mp4", 8.0, fps)),
        new(media("c.mp4", 6.0, fps)),
    ];
    wanted[1].mix_in = Some(fps.frames(1.0));
    wanted[2].mix_in = Some(fps.frames(0.5));
    wanted[0].in_frame = Some(fps.frames(2.0));
    let out = apply(&doc, &wanted).unwrap();
    let after = Doc::parse(out.text.clone(), None).unwrap();
    assert!(after.editable().is_ok());
    let got: Vec<(i64, i64, i64)> = after
        .items
        .iter()
        .map(|i| (i.in_frame, i.out_frame, i.start))
        .collect();
    // a: 2–10 s (240 frames) at 0; b overlaps it by 1 s; c overlaps b by 0.5 s.
    assert_eq!(got, [(60, 299, 0), (0, 239, 210), (0, 179, 435)]);
    assert_eq!(after.fades.len(), 2);
    assert!(after.fades.iter().all(|f| f.ours));
    assert_eq!(after.sequence_end(), 615);
    let again = current(&after);
    assert_eq!(again[1].mix_in, Some(30));
    assert_eq!(again[2].mix_in, Some(15));
    // Writing what it reads changes nothing.
    assert_eq!(apply(&after, &again).unwrap().text, out.text);
    // The background and the main tractor cover the cut.
    assert!(out.text.contains("<tractor id=\"tractor0\" title=\"Shotcut version 26.6.25\" in=\"00:00:00.000\" out=\"00:00:20.467\">"));
    assert!(out
        .text
        .contains("<property name=\"length\">00:00:20.500</property>"));
}

#[test]
fn crossfades_come_off_again() {
    let doc = empty();
    let fps = doc.fps;
    let mut wanted = vec![new(media("a.mp4", 4.0, fps)), new(media("b.mp4", 4.0, fps))];
    wanted[1].mix_in = Some(15);
    let with = reparse(apply(&doc, &wanted).unwrap().text);
    let mut plain = current(&with);
    plain[1].mix_in = None;
    let without = reparse(apply(&with, &plain).unwrap().text);
    assert!(without.fades.is_empty());
    assert!(!without.text.contains("lumaMix"));
    assert_eq!(without.items[1].start, 120);
}

#[test]
fn a_crossfade_longer_than_half_a_clip_is_shortened() {
    let doc = empty();
    let fps = doc.fps;
    let mut wanted = vec![new(media("a.mp4", 1.0, fps)), new(media("b.mp4", 4.0, fps))];
    wanted[1].mix_in = Some(60);
    let out = apply(&doc, &wanted).unwrap();
    assert!(out.notes.iter().any(|n| n.contains("shortened")));
    assert_eq!(reparse(out.text).fades[0].len, 14);
}

#[test]
fn removing_a_clip_keeps_the_other_tracks_the_marker_and_the_users_crossfade() {
    let doc = edited();
    let out = apply(&doc, &[keep(0), keep(1)]).unwrap();
    let after = reparse(out.text.clone());
    assert_eq!(after.items.len(), 2);
    assert_eq!(after.fades.len(), 1);
    assert!(!after.fades[0].ours);
    assert_eq!(after.markers(), 1);
    // c.mp4's chain (and its text filter) went with it; V2's image stayed.
    assert!(!out.text.contains("c.mp4"));
    assert!(out.text.contains("logo.png"));
    assert!(out.notes.iter().any(|n| n.contains("other tracks")));
    // V2 ends at 5 s, inside the 11 s main track, so 11 s in all.
    assert_eq!(after.sequence_end(), 330);
}

#[test]
fn a_crossfade_made_in_shotcut_keeps_its_clips_together() {
    let doc = edited();
    let err = apply(&doc, &[keep(1), keep(0), keep(2)]).unwrap_err();
    assert!(err.contains("crossfade made in Shotcut"), "{err}");
    let mut trimmed = current(&doc);
    trimmed[0].out_frame = Some(100);
    assert!(apply(&doc, &trimmed).is_err());
    // Trimming the far side of a joined clip is fine.
    let mut far = current(&doc);
    far[1].out_frame = Some(200);
    let after = reparse(apply(&doc, &far).unwrap().text);
    assert_eq!(after.items[1].out_frame, 200);
    assert!(!after.fades[0].ours);
}

#[test]
fn moving_the_last_clip_first_drops_the_gap() {
    let doc = edited();
    let after = reparse(apply(&doc, &[keep(2), keep(0), keep(1)]).unwrap().text);
    let starts: Vec<i64> = after.items.iter().map(|i| i.start).collect();
    assert_eq!(starts, [0, 180, 330]);
    assert!(after.items[2].fade_in.is_some());
}

#[test]
fn gain_and_its_limiter_go_on_and_come_off_byte_for_byte() {
    let doc = edited();
    let mut wanted = current(&doc);
    wanted[2].gain_db = Some(-3.5);
    wanted[2].limiter = true;
    let out = apply(&doc, &wanted).unwrap();
    let after = reparse(out.text.clone());
    assert_eq!(after.our_gain("chain2"), Some(-3.5));
    assert!(after.our_limiter("chain2"));
    // The user's text filter is still the first.
    assert_eq!(after.filters("chain2").len(), 3);
    assert!(out
        .text
        .contains("<property name=\"shotcut:filter\">audioGain</property>"));
    let s = summary(&after, "/videos", Path::new("/videos/ep12/ep12.mlt"));
    assert_eq!(s.items[2].gain_db, Some(-3.5));
    assert!(s.items[2].limited);
    assert_eq!(s.items[2].effects, 1);
    let mut off = current(&after);
    off[2].gain_db = Some(0.0);
    assert_eq!(apply(&after, &off).unwrap().text, doc.text);
}

#[test]
fn a_clip_split_in_two_keeps_its_filter_in_both_pieces() {
    let doc = edited();
    let mut wanted = current(&doc);
    let mut second = Placement::of(Source::Piece(2));
    second.in_frame = Some(120);
    wanted[2].out_frame = Some(59);
    wanted.push(second);
    let out = apply(&doc, &wanted).unwrap();
    let after = reparse(out.text);
    assert_eq!(after.items.len(), 4);
    assert_eq!(after.items[3].chain, "chain3");
    assert_eq!(after.resource("chain3"), "c.mp4");
    assert_eq!(after.filters("chain3").len(), 1);
    assert_eq!(after.filters("chain2").len(), 1);
    // The copy's filter has an id of its own.
    let ids: Vec<&str> = after
        .tree
        .nodes
        .iter()
        .filter(|n| n.name == "filter")
        .filter_map(|n| n.attr("id"))
        .collect();
    let unique: std::collections::HashSet<&&str> = ids.iter().collect();
    assert_eq!(ids.len(), unique.len());
    assert_eq!((after.items[3].in_frame, after.items[3].start), (120, 420));
}

#[test]
fn a_piece_with_a_new_gain_drops_the_copied_one() {
    let doc = edited();
    let mut wanted = current(&doc);
    wanted[2].gain_db = Some(2.0);
    let gained = reparse(apply(&doc, &wanted).unwrap().text);
    let mut split = current(&gained);
    let mut piece = Placement::of(Source::Piece(2));
    piece.gain_db = Some(-1.0);
    split.push(piece);
    let after = reparse(apply(&gained, &split).unwrap().text);
    assert_eq!(after.our_gain("chain2"), Some(2.0));
    assert_eq!(after.our_gain("chain3"), Some(-1.0));
    assert_eq!(after.our_filters("chain3").len(), 1);
}

const CROP: Fit = Fit::Crop {
    x: 0.25,
    y: 0.0,
    w: 0.5,
    h: 1.0,
};

#[test]
fn a_fit_goes_on_beside_the_users_filter_and_comes_off_byte_for_byte() {
    let doc = edited();
    let mut wanted = current(&doc);
    wanted[2].fit = Some(Fit::Fill);
    let out = apply(&doc, &wanted).unwrap();
    let after = reparse(out.text.clone());
    assert_eq!(after.our_fit("chain2"), Some(Fit::Fill));
    assert!(out
        .text
        .contains("<property name=\"shotcut:filter\">crop</property>"));
    assert_eq!(
        after.filters("chain2").len(),
        2,
        "the text filter and the crop"
    );
    let s = summary(&after, "/videos", Path::new("/videos/ep12/ep12.mlt"));
    assert_eq!(s.items[2].fit, Some(Fit::Fill));
    assert_eq!(s.items[2].effects, 1, "the crop isn't the user's");
    // Leaving it alone changes nothing; a crop replaces it; letterbox removes it.
    assert_eq!(apply(&after, &current(&after)).unwrap().text, out.text);
    let mut cropped = current(&after);
    cropped[2].fit = Some(CROP);
    let cropped = reparse(apply(&after, &cropped).unwrap().text);
    assert_eq!(cropped.our_fit("chain2"), Some(CROP));
    assert_eq!(cropped.filters("chain2").len(), 2, "replaced, not added");
    let mut off = current(&cropped);
    off[2].fit = Some(Fit::Letterbox);
    assert_eq!(apply(&cropped, &off).unwrap().text, doc.text);
}

#[test]
fn a_gain_and_a_fit_leave_each_other_alone() {
    let doc = edited();
    let mut wanted = current(&doc);
    wanted[2].fit = Some(Fit::Fill);
    wanted[2].gain_db = Some(-2.0);
    let both = reparse(apply(&doc, &wanted).unwrap().text);
    let mut regain = current(&both);
    regain[2].gain_db = Some(3.0);
    let regained = reparse(apply(&both, &regain).unwrap().text);
    assert_eq!(regained.our_fit("chain2"), Some(Fit::Fill));
    assert_eq!(regained.our_gain("chain2"), Some(3.0));
    let mut refit = current(&regained);
    refit[2].fit = Some(CROP);
    let refitted = reparse(apply(&regained, &refit).unwrap().text);
    assert_eq!(refitted.our_gain("chain2"), Some(3.0));
    assert_eq!(refitted.our_fit("chain2"), Some(CROP));
}

#[test]
fn a_new_clip_and_both_pieces_of_a_split_one_keep_their_fit() {
    let doc = edited();
    let fps = doc.fps;
    let mut wanted = current(&doc);
    wanted[2].fit = Some(CROP);
    let mut added = new(media("d.mp4", 3.0, fps));
    added.fit = Some(Fit::Fill);
    wanted.push(added);
    let fitted = reparse(apply(&doc, &wanted).unwrap().text);
    let new_chain = fitted.items[3].chain.clone();
    assert_eq!(fitted.our_fit(&new_chain), Some(Fit::Fill));
    let mut split = current(&fitted);
    split[2].out_frame = Some(59);
    let mut piece = Placement::of(Source::Piece(2));
    piece.in_frame = Some(120);
    split.insert(3, piece);
    let after = reparse(apply(&fitted, &split).unwrap().text);
    let (a, b) = (&after.items[2].chain, &after.items[3].chain);
    assert_ne!(a, b);
    assert_eq!(after.our_fit(a), Some(CROP));
    assert_eq!(after.our_fit(b), Some(CROP));
}

#[test]
fn an_end_past_the_clip_is_clamped_and_said() {
    let doc = edited();
    let mut wanted = current(&doc);
    wanted[2].out_frame = Some(10_000);
    let out = apply(&doc, &wanted).unwrap();
    assert!(out.notes.iter().any(|n| n.contains("past the clip's end")));
    assert_eq!(reparse(out.text).items[2].out_frame, 179);
}

#[test]
fn gpu_projects_and_locked_tracks_are_read_but_not_edited() {
    let gpu = reparse(fixture("edited-26.6.mlt").replace("Native8Cpu", "Linear10GpuCpu"));
    let err = gpu.editable().unwrap_err();
    assert!(err.contains("GPU"), "{err}");
    assert!(apply(&gpu, &current(&gpu)).is_err());
    let s = summary(&gpu, "/videos", Path::new("/videos/ep12/ep12.mlt"));
    assert!(s.read_only.is_some());
    let locked = reparse(fixture("edited-26.6.mlt").replacen(
        "<property name=\"shotcut:name\">V1</property>",
        "<property name=\"shotcut:name\">V1</property>\n    <property name=\"shotcut:lock\">1</property>",
        1,
    ));
    assert!(locked.editable().unwrap_err().contains("locked"));
}

#[test]
fn ours_is_read_from_a_saved_file() {
    let text = fixture("edited-26.6.mlt").replacen(
        "    <property name=\"shotcut:caption\">a.mp4</property>\n",
        &format!(
            "    <property name=\"shotcut:caption\">a.mp4</property>\n    <filter id=\"filter9\">\n      <property name=\"level\">-3</property>\n      <property name=\"mlt_service\">volume</property>\n      <property name=\"shotcut:filter\">audioGain</property>\n      <property name=\"{OURS}\">1</property>\n    </filter>\n"
        ),
        1,
    );
    let doc = reparse(text);
    assert_eq!(doc.our_gain("chain0"), Some(-3.0));
    assert!(!doc.our_limiter("chain0"));
    assert_eq!(doc.our_gain("chain1"), None);
    let s = summary(&doc, "/videos", Path::new("/videos/ep12/ep12.mlt"));
    assert_eq!(s.items[0].effects, 0);
}

#[test]
fn a_profile_change_rewrites_the_profile_only() {
    let doc = empty();
    let text = set_profile(&doc, "2160p30").unwrap();
    assert!(text.contains("width=\"3840\""));
    assert_eq!(text.lines().count(), doc.text.lines().count());
}

#[test]
fn playlists_and_presets_saved_as_mlt_are_not_projects() {
    let dir = crate::test_util::temp_dir("shotcut_is_project");
    let project = dir.join("ep.mlt");
    std::fs::write(&project, fixture("edited-26.6.mlt")).unwrap();
    let playlist = dir.join("playlist.mlt");
    std::fs::write(
        &playlist,
        "<mlt><profile frame_rate_num=\"30\" frame_rate_den=\"1\"/><playlist id=\"main_bin\"/></mlt>",
    )
    .unwrap();
    assert!(is_project(&project));
    assert!(!is_project(&playlist));
}

/// The melt to check written projects with: `HARUSPEX_MELT`, else the one
/// Settings → Video editing would find (the bundled one, when fetched).
/// melt, when it and the ffmpeg and ffprobe these tests make clips with are
/// all here.
async fn melt() -> Option<String> {
    if !crate::test_util::host_has("ffmpeg") || !crate::test_util::host_has("ffprobe") {
        return None;
    }
    if let Ok(m) = std::env::var("HARUSPEX_MELT") {
        return Some(m);
    }
    crate::video::binaries::resolve(&Default::default())
        .await
        .melt
        .map(|m| m.path)
}

#[tokio::test]
async fn melt_loads_and_renders_a_written_project() {
    let Some(melt) = melt().await else {
        eprintln!("skipped: no melt (set HARUSPEX_MELT), ffmpeg or ffprobe");
        return;
    };
    let dir = crate::test_util::temp_dir("shotcut_melt");
    let make = |name: &str, color: &str| {
        let status = crate::test_util::host_command("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("color=c={color}:s=640x360:r=30:d=2"))
            .args(["-f", "lavfi", "-i", "sine=f=440:d=2", "-shortest"])
            .args(["-c:v", "mpeg4", "-c:a", "aac"])
            .arg(dir.join(name))
            .status()
            .unwrap();
        assert!(status.success());
    };
    make("a.mp4", "red");
    make("b.mp4", "blue");
    let doc = Doc::parse(template_text("1080p30", &dir).unwrap(), None).unwrap();
    let fps = doc.fps;
    let mut wanted = vec![new(media("a.mp4", 2.0, fps)), new(media("b.mp4", 2.0, fps))];
    wanted[1].mix_in = Some(15);
    wanted[1].gain_db = Some(-2.0);
    wanted[1].limiter = true;
    let text = apply(&doc, &wanted).unwrap().text;
    let project = dir.join("cut.mlt");
    save(&project, &text, &melt).await.unwrap();
    // MJPEG in MOV: an encoder the bundled ffmpeg and the distros' both have.
    let out = dir.join("cut.mov");
    let mut cmd = tokio::process::Command::new(&melt);
    cmd.arg(&project)
        .arg("-consumer")
        .arg(format!("avformat:{}", out.display()))
        .args(["vcodec=mjpeg", "acodec=pcm_s16le"])
        .env("QT_QPA_PLATFORM", "offscreen");
    crate::video::prepare_child(&mut cmd);
    let status = cmd.status().await.unwrap();
    assert!(status.success() && out.metadata().unwrap().len() > 0);
}

#[tokio::test]
async fn melt_fills_a_portrait_clip_without_bars() {
    let Some(melt) = melt().await else {
        eprintln!("skipped: no melt (set HARUSPEX_MELT), ffmpeg or ffprobe");
        return;
    };
    let dir = crate::test_util::temp_dir("shotcut_fill");
    let status = crate::test_util::host_command("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("color=c=red:s=360x640:r=30:d=1")
        .args(["-c:v", "mpeg4"])
        .arg(dir.join("tall.mp4"))
        .status()
        .unwrap();
    assert!(status.success());
    let doc = Doc::parse(template_text("1080p30", &dir).unwrap(), None).unwrap();
    let fps = doc.fps;
    let mut clip = new(media("tall.mp4", 1.0, fps));
    clip.fit = Some(Fit::Fill);
    let text = apply(&doc, &[clip]).unwrap().text;
    let project = dir.join("fill.mlt");
    save(&project, &text, &melt).await.unwrap();
    let out = dir.join("fill.png");
    let mut cmd = tokio::process::Command::new(&melt);
    cmd.arg(&project)
        .args(["in=10", "out=10", "-consumer"])
        .arg(format!("avformat:{}", out.display()))
        .args(["vcodec=png", "f=image2", "update=1"])
        .env("QT_QPA_PLATFORM", "offscreen");
    crate::video::prepare_child(&mut cmd);
    assert!(cmd.status().await.unwrap().success());
    let img = image::open(&out).unwrap().to_rgb8();
    assert_eq!((img.width(), img.height()), (1920, 1080));
    // The left edge is the clip's red, not a bar.
    let edge = img.get_pixel(5, 540).0;
    assert!(edge[0] > 150 && edge[1] < 80, "edge {edge:?}");
}

const MUTE: GainRange = GainRange {
    from_frame: 30,
    to_frame: 44,
    gain_db: -70.0,
};

#[test]
fn gain_ranges_go_on_beside_the_gain_and_come_off_byte_for_byte() {
    let doc = edited();
    let mut wanted = current(&doc);
    wanted[2].gain_db = Some(-2.0);
    wanted[2].gain_ranges = Some(vec![MUTE]);
    let out = apply(&doc, &wanted).unwrap();
    let after = reparse(out.text.clone());
    assert_eq!(after.our_gain_ranges("chain2"), vec![MUTE]);
    assert_eq!(
        after.our_gain("chain2"),
        Some(-2.0),
        "the range isn't the gain"
    );
    let s = summary(&after, "/videos", Path::new("/videos/ep12/ep12.mlt"));
    assert_eq!(s.items[2].gain_ranges.len(), 1);
    assert_eq!(s.items[2].gain_ranges[0].from_secs, 1.0);
    assert_eq!(s.items[2].gain_ranges[0].to_secs, 1.5);
    assert_eq!(s.items[2].effects, 1, "only the user's text filter");
    // Unchanged ranges change nothing; a new gain keeps them; an empty list
    // takes them off.
    assert_eq!(apply(&after, &current(&after)).unwrap().text, out.text);
    let mut regain = current(&after);
    regain[2].gain_db = Some(1.0);
    let regained = reparse(apply(&after, &regain).unwrap().text);
    assert_eq!(regained.our_gain_ranges("chain2"), vec![MUTE]);
    let mut off = current(&regained);
    off[2].gain_ranges = Some(Vec::new());
    off[2].gain_db = Some(0.0);
    assert_eq!(apply(&regained, &off).unwrap().text, doc.text);
}

#[test]
fn both_pieces_of_a_split_clip_keep_its_gain_ranges() {
    let doc = edited();
    let mut wanted = current(&doc);
    wanted[2].gain_ranges = Some(vec![MUTE]);
    let ranged = reparse(apply(&doc, &wanted).unwrap().text);
    let mut split = current(&ranged);
    split[2].out_frame = Some(59);
    let mut piece = Placement::of(Source::Piece(2));
    piece.in_frame = Some(120);
    split.push(piece);
    let after = reparse(apply(&ranged, &split).unwrap().text);
    assert_eq!(after.our_gain_ranges(&after.items[2].chain), vec![MUTE]);
    assert_eq!(after.our_gain_ranges(&after.items[3].chain), vec![MUTE]);
}

/// The mean loudness of `secs` of a sound file from `at`, in dB.
fn mean_db(file: &Path, at: f64, secs: f64) -> f64 {
    let out = crate::test_util::host_command("ffmpeg")
        .args([
            "-v",
            "info",
            "-ss",
            &at.to_string(),
            "-t",
            &secs.to_string(),
            "-i",
        ])
        .arg(file)
        .args(["-af", "volumedetect", "-f", "null", "-"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    let at = text.find("mean_volume: ").unwrap() + 13;
    text[at..]
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn melt_mutes_a_gain_range_and_keeps_the_rest() {
    let Some(melt) = melt().await else {
        eprintln!("skipped: no melt (set HARUSPEX_MELT), ffmpeg or ffprobe");
        return;
    };
    let dir = crate::test_util::temp_dir("shotcut_range");
    let status = crate::test_util::host_command("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("color=c=gray:s=320x180:r=30:d=3")
        .args(["-f", "lavfi", "-i", "sine=f=440:d=3", "-shortest"])
        .args(["-c:v", "mpeg4", "-c:a", "pcm_s16le"])
        .arg(dir.join("tone.mov"))
        .status()
        .unwrap();
    assert!(status.success());
    let doc = Doc::parse(template_text("1080p30", &dir).unwrap(), None).unwrap();
    let fps = doc.fps;
    let mut clip = new(media("tone.mov", 3.0, fps));
    clip.in_frame = Some(15);
    // 1.0–1.5 s of the clip's own time: 0.5–1.0 s into the cut.
    clip.gain_ranges = Some(vec![MUTE]);
    let text = apply(&doc, &[clip]).unwrap().text;
    let project = dir.join("range.mlt");
    save(&project, &text, &melt).await.unwrap();
    let out = dir.join("range.wav");
    let mut cmd = tokio::process::Command::new(&melt);
    cmd.arg(&project)
        .arg("-consumer")
        .arg(format!("avformat:{}", out.display()))
        .args(["acodec=pcm_s16le", "vn=1"])
        .env("QT_QPA_PLATFORM", "offscreen");
    crate::video::prepare_child(&mut cmd);
    assert!(cmd.status().await.unwrap().success());
    let before = mean_db(&out, 0.1, 0.3);
    let muted = mean_db(&out, 0.6, 0.3);
    let after = mean_db(&out, 1.2, 0.3);
    assert!(before > -40.0 && after > -40.0, "{before} {after}");
    assert!(muted < -80.0, "muted stretch {muted}");
}

#[test]
fn a_clip_at_twice_the_speed_keeps_its_source_frames_and_plays_half_as_long() {
    let doc = edited();
    let before = clips(&doc);
    let s0 = summary(&doc, "/videos", Path::new("/videos/ep12/ep12.mlt"));
    let mut wanted = current(&doc);
    wanted[2].speed = Some(2.0);
    let out = apply(&doc, &wanted).unwrap();
    let after = reparse(out.text.clone());
    let got = clips(&after);
    assert_eq!(got[2].speed, 2.0);
    assert_eq!(
        (got[2].in_frame, got[2].out_frame),
        (before[2].in_frame, before[2].out_frame)
    );
    assert_eq!(got[2].resource, "c.mp4", "the file it warps");
    let chain = &after.items[2].chain;
    assert_ne!(chain, "chain2", "a new chain");
    assert!(after.chain("chain2").is_none(), "the old one went");
    assert_eq!(
        after.filters(chain).len(),
        1,
        "the user's text filter came along"
    );
    assert!(out
        .text
        .contains("<property name=\"mlt_service\">timewarp</property>"));
    assert!(out
        .text
        .contains("<property name=\"warp_pitch\">1</property>"));
    let s = summary(&after, "/videos", Path::new("/videos/ep12/ep12.mlt"));
    assert_eq!(s.items[2].speed, 2.0);
    assert!((s.items[2].duration_secs - s0.items[2].duration_secs / 2.0).abs() < 0.05);
    assert_eq!(s.items[2].source_in_secs, s0.items[2].source_in_secs);
    // Leaving it alone changes nothing; a piece of it keeps its speed.
    assert_eq!(apply(&after, &current(&after)).unwrap().text, out.text);
    let mut split = current(&after);
    split[2].out_frame = Some(59);
    let mut piece = Placement::of(Source::Piece(2));
    piece.in_frame = Some(120);
    split.push(piece);
    let pieces = reparse(apply(&after, &split).unwrap().text);
    let c = clips(&pieces);
    assert_eq!((c[2].speed, c[3].speed), (2.0, 2.0));
    assert_eq!((c[2].out_frame, c[3].in_frame), (59, 120));
    // Back to its own speed.
    let mut back = current(&after);
    back[2].speed = Some(1.0);
    let plain = reparse(apply(&after, &back).unwrap().text);
    let c = clips(&plain);
    assert_eq!(c[2].speed, 1.0);
    assert_eq!(
        (c[2].in_frame, c[2].out_frame),
        (before[2].in_frame, before[2].out_frame)
    );
    assert!(!apply(&after, &back).unwrap().text.contains("timewarp"));
}

#[tokio::test]
async fn melt_plays_a_clip_at_twice_the_speed_in_half_the_time() {
    let Some(melt) = melt().await else {
        eprintln!("skipped: no melt (set HARUSPEX_MELT), ffmpeg or ffprobe");
        return;
    };
    let dir = crate::test_util::temp_dir("shotcut_speed");
    let status = crate::test_util::host_command("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("color=c=gray:s=320x180:r=30:d=4")
        .args(["-f", "lavfi", "-i", "sine=f=440:d=4", "-shortest"])
        .args(["-c:v", "mpeg4", "-c:a", "pcm_s16le"])
        .arg(dir.join("tone.mov"))
        .status()
        .unwrap();
    assert!(status.success());
    let doc = Doc::parse(template_text("1080p30", &dir).unwrap(), None).unwrap();
    let fps = doc.fps;
    let mut clip = new(media("tone.mov", 4.0, fps));
    clip.speed = Some(2.0);
    let text = apply(&doc, &[clip]).unwrap().text;
    let project = dir.join("speed.mlt");
    save(&project, &text, &melt).await.unwrap();
    let out = dir.join("speed.mov");
    let mut cmd = tokio::process::Command::new(&melt);
    cmd.arg(&project)
        .arg("-consumer")
        .arg(format!("avformat:{}", out.display()))
        .args(["vcodec=mjpeg", "acodec=pcm_s16le"])
        .env("QT_QPA_PLATFORM", "offscreen");
    crate::video::prepare_child(&mut cmd);
    assert!(cmd.status().await.unwrap().success());
    let probe = crate::test_util::host_command("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(&out)
        .output()
        .unwrap();
    let secs: f64 = String::from_utf8_lossy(&probe.stdout)
        .trim()
        .parse()
        .unwrap();
    assert!((secs - 2.0).abs() <= 1.0 / 30.0 + 0.01, "rendered {secs} s");
}

/// Where the gain-range filters on `chain` start and end, in its own frames.
fn range_extents(doc: &Doc, chain: &str) -> Vec<(i64, i64)> {
    doc.our_range_filters(chain)
        .into_iter()
        .map(|f| {
            let at = |k: &str| doc.fps.parse(doc.tree.node(f).attr(k).unwrap()).unwrap();
            (at("in"), at("out"))
        })
        .collect()
}

#[test]
fn a_gain_range_follows_its_clips_speed() {
    let doc = edited();
    let mut wanted = current(&doc);
    wanted[2].gain_ranges = Some(vec![MUTE]);
    let muted = reparse(apply(&doc, &wanted).unwrap().text);
    assert_eq!(range_extents(&muted, &muted.items[2].chain), [(29, 45)]);
    let at_speed = |from: &Doc, speed: f64| {
        let mut w = current(from);
        w[2].speed = Some(speed);
        reparse(apply(from, &w).unwrap().text)
    };
    let fast = at_speed(&muted, 2.0);
    let chain = &fast.items[2].chain;
    assert_eq!(range_extents(&fast, chain), [(14, 23)]);
    assert_eq!(fast.our_gain_ranges(chain), vec![MUTE]);
    // A mute on a clip that is fast already goes to the same place.
    let mut later = current(&at_speed(&doc, 2.0));
    later[2].gain_ranges = Some(vec![MUTE]);
    let later = reparse(apply(&at_speed(&doc, 2.0), &later).unwrap().text);
    assert_eq!(range_extents(&later, &later.items[2].chain), [(14, 23)]);
    let slow = at_speed(&fast, 0.5);
    assert_eq!(range_extents(&slow, &slow.items[2].chain), [(59, 90)]);
    let back = at_speed(&slow, 1.0);
    assert_eq!(range_extents(&back, &back.items[2].chain), [(29, 45)]);
}

#[test]
fn a_range_saved_without_its_clips_speed_is_put_right() {
    let doc = edited();
    let mut wanted = current(&doc);
    wanted[2].speed = Some(2.0);
    wanted[2].gain_ranges = Some(vec![MUTE]);
    let right = apply(&doc, &wanted).unwrap().text;
    // As older versions wrote it: at the clip's source frames.
    let tc = |f| doc.fps.timecode(f);
    let old = right.replace(
        &format!("in=\"{}\" out=\"{}\">", tc(14), tc(23)),
        &format!("in=\"{}\" out=\"{}\">", tc(29), tc(45)),
    );
    let old = reparse(old);
    assert_eq!(range_extents(&old, &old.items[2].chain), [(29, 45)]);
    // Any edit puts it right, asking for the same mute again included.
    let kept = reparse(apply(&old, &current(&old)).unwrap().text);
    assert_eq!(range_extents(&kept, &kept.items[2].chain), [(14, 23)]);
    let mut again = current(&old);
    again[2].gain_ranges = Some(vec![MUTE]);
    let again = reparse(apply(&old, &again).unwrap().text);
    assert_eq!(range_extents(&again, &again.items[2].chain), [(14, 23)]);
    for (speed, extent) in [(4.0, (6, 12)), (1.0, (29, 45))] {
        let mut w = current(&old);
        w[2].speed = Some(speed);
        let after = reparse(apply(&old, &w).unwrap().text);
        let chain = &after.items[2].chain;
        assert_eq!(range_extents(&after, chain), [extent], "at {speed}");
        assert_eq!(after.our_gain_ranges(chain), vec![MUTE]);
    }
    // One the user moved in Shotcut stays where they put it.
    let moved = right.replace(&format!("in=\"{}\"", tc(14)), &format!("in=\"{}\"", tc(10)));
    let moved = reparse(moved);
    let text = apply(&moved, &current(&moved)).unwrap().text;
    assert_eq!(text, moved.text);
}

#[tokio::test]
async fn melt_mutes_the_right_part_of_a_faster_and_a_slower_clip() {
    let Some(melt) = melt().await else {
        eprintln!("skipped: no melt (set HARUSPEX_MELT), ffmpeg or ffprobe");
        return;
    };
    let dir = crate::test_util::temp_dir("shotcut_speed_range");
    let status = crate::test_util::host_command("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("color=c=gray:s=320x180:r=30:d=8")
        .args(["-f", "lavfi", "-i", "sine=f=440:d=8", "-shortest"])
        .args(["-c:v", "mpeg4", "-c:a", "pcm_s16le"])
        .arg(dir.join("tone.mov"))
        .status()
        .unwrap();
    assert!(status.success());
    let doc = Doc::parse(template_text("1080p30", &dir).unwrap(), None).unwrap();
    for speed in [2.0, 0.5] {
        let mut clip = new(media("tone.mov", 8.0, doc.fps));
        clip.speed = Some(speed);
        // 2–4 s of the clip's own time.
        clip.gain_ranges = Some(vec![GainRange {
            from_frame: 60,
            to_frame: 119,
            gain_db: -70.0,
        }]);
        let text = apply(&doc, &[clip]).unwrap().text;
        let project = dir.join("range.mlt");
        save(&project, &text, &melt).await.unwrap();
        let out = dir.join("range.wav");
        let mut cmd = tokio::process::Command::new(&melt);
        cmd.arg(&project)
            .arg("-consumer")
            .arg(format!("avformat:{}", out.display()))
            .args(["acodec=pcm_s16le", "vn=1"])
            .env("QT_QPA_PLATFORM", "offscreen");
        crate::video::prepare_child(&mut cmd);
        assert!(cmd.status().await.unwrap().success());
        // The clip's 0–2, 2–4, 4–6 and 6–8 s, clear of the ramps.
        let db: Vec<f64> = (0..4)
            .map(|k| mean_db(&out, (k as f64 * 2.0 + 0.2) / speed, 1.6 / speed))
            .collect();
        assert!(db[1] < -80.0, "at {speed}: {db:?}");
        assert!(
            [db[0], db[2], db[3]].iter().all(|&v| v > -40.0),
            "at {speed}: {db:?}"
        );
    }
}
