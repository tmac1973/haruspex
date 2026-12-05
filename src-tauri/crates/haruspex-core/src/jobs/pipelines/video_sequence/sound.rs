//! The Sound stage: the music beds and narration the spec names.
//!
//! A bed is as long as the run of sections under it. Up to 240 s it is one
//! song. Longer, where the music model can repaint, a 240 s song is extended
//! to length (240 s at a time, as `edit_music` does), up to 600 s a song;
//! past that, or where it can't, several songs with the bed's caption are
//! joined end to end with 2 s crossfades. Each narration line is spoken by
//! Settings → Audio → Speech engine.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/sound.ts`. What the stage
//! reaches outside itself for is [`SoundDeps`].

use std::collections::BTreeMap;

use async_trait::async_trait;

use super::assemble::Span;
use super::progress::{FileProgress, ProgressKeys, StepStatus};
use super::spec::{MusicBed, SequenceSpec};
use crate::job_media::{extend_fields, Repaint, SongRequest, Sound, MAX_EXTEND_SECONDS};

/// The longest song one request makes.
pub const MAX_SONG_SECONDS: u32 = 240;
/// The longest song extending makes.
pub const MAX_EXTENDED_SECONDS: u32 = 600;
/// How long one song crossfades into the next.
pub const SONG_CROSSFADE_SECONDS: u32 = 2;

/// One song of a bed: its length, and the lengths it is grown through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SongPlan {
    pub secs: u32,
    pub steps: Vec<u32>,
}

/// How a bed is made (`BedPlan`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BedPlan {
    pub songs: Vec<SongPlan>,
}

/// One song of `secs` (`songOf`): drawn at up to 240 s, then extended 240 s
/// at a time.
fn song_of(secs: u32, can_extend: bool) -> SongPlan {
    if !can_extend || secs <= MAX_SONG_SECONDS {
        return SongPlan {
            secs,
            steps: vec![secs],
        };
    }
    let step = MAX_EXTEND_SECONDS as u32;
    let mut steps = vec![MAX_SONG_SECONDS];
    while let Some(&last) = steps.last().filter(|l| **l < secs) {
        steps.push(secs.min(last + step));
    }
    SongPlan { secs, steps }
}

/// The songs a bed `secs` long is made of (`planBed`).
pub fn plan_bed(secs: f64, can_extend: bool) -> BedPlan {
    let most = if can_extend {
        MAX_EXTENDED_SECONDS
    } else {
        MAX_SONG_SECONDS
    };
    let target = secs.ceil().max(1.0) as u32;
    let n = target.div_ceil(most);
    if n <= 1 {
        return BedPlan {
            songs: vec![song_of(target, can_extend)],
        };
    }
    // n songs whose crossfades overlap: together they cover the bed exactly.
    let each = (target + SONG_CROSSFADE_SECONDS * (n - 1)).div_ceil(n);
    BedPlan {
        songs: (0..n).map(|_| song_of(each, can_extend)).collect(),
    }
}

/// What the Sound stage reaches outside itself for (`SoundDeps`). Paths are
/// relative to the episode folder.
#[async_trait]
pub trait SoundDeps: Send + Sync {
    /// The music model can repaint (extend) a song.
    fn can_extend(&self) -> bool;
    /// Make a song: its hash in the audio cache and its measured length.
    async fn song(&self, request: &SongRequest) -> Result<Sound, String>;
    /// Speak a line with Settings → Audio → Speech engine.
    async fn speak(&self, text: &str, voice: Option<&str>) -> Result<Sound, String>;
    /// Save a sound from the audio cache to `rel`.
    async fn save(&self, hash: &str, rel: &str) -> Result<(), String>;
    /// Join `parts` into `out`, crossfading each into the next.
    async fn join(&self, parts: &[String], crossfade_secs: u32, out: &str) -> Result<(), String>;
    async fn exists(&self, rel: &str) -> bool;
    /// Write the progress file with the beds and lines as they are now,
    /// after each piece is made.
    async fn save_progress(
        &self,
        music: &BTreeMap<String, FileProgress>,
        narration: &BTreeMap<String, FileProgress>,
    ) -> Result<(), String>;
    /// A line of progress for the step.
    fn status(&self, text: &str);
    fn seed(&self) -> u64;
}

/// What the Sound stage works from (`SoundRun`). It records each bed and
/// line it makes in `music` and `narration`.
#[derive(Clone, Debug)]
pub struct SoundRun<'a> {
    pub spec: &'a SequenceSpec,
    /// Each section's start and end in the cut.
    pub sections: &'a BTreeMap<String, Span>,
    /// Each bed's and line's key.
    pub keys: &'a ProgressKeys,
    pub music: BTreeMap<String, FileProgress>,
    pub narration: BTreeMap<String, FileProgress>,
}

/// A music bed as made: its file, where it starts and how long it lasts.
#[derive(Clone, Debug, PartialEq)]
pub struct BedMade {
    pub id: String,
    pub file: String,
    pub start: f64,
    pub secs: f64,
}

/// A narration line as made: its file and where it starts in the cut.
#[derive(Clone, Debug, PartialEq)]
pub struct LineMade {
    pub id: String,
    pub file: String,
    pub at: f64,
}

/// What the stage made and found (`SoundMade`). `made` counts the pieces
/// made this run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoundMade {
    pub beds: Vec<BedMade>,
    pub lines: Vec<LineMade>,
    pub made: usize,
}

/// Where a bed starts and how long it lasts in the cut (`bedSpan`).
pub fn bed_span(bed: &MusicBed, sections: &BTreeMap<String, Span>) -> (f64, f64) {
    let spans: Vec<&Span> = bed
        .sections
        .iter()
        .filter_map(|id| sections.get(id))
        .collect();
    let start = spans.iter().map(|s| s.start).fold(f64::INFINITY, f64::min);
    let end = spans
        .iter()
        .map(|s| s.end)
        .fold(f64::NEG_INFINITY, f64::max);
    (start, (end - start).max(1.0))
}

/// A narration line's id in the progress file (`lineId`).
pub fn line_id(section: &str, n: usize) -> String {
    format!("{section}-{n}")
}

/// One bed, made: its songs, extended or joined as [`plan_bed`] says
/// (`makeBed`). The file it ends up in.
async fn make_bed(bed: &MusicBed, secs: f64, deps: &dyn SoundDeps) -> Result<String, String> {
    let plan = plan_bed(secs, deps.can_extend());
    let count = plan.songs.len();
    let mut parts: Vec<String> = Vec::with_capacity(count);
    for (k, song) in plan.songs.iter().enumerate() {
        let first = song.steps[0];
        let base = SongRequest {
            title: if count > 1 {
                format!("{} {}", bed.id, k + 1)
            } else {
                bed.id.clone()
            },
            caption: bed.caption.clone(),
            lyrics: None,
            duration_sec: f64::from(first),
            seed: deps.seed(),
            format: "mp3".to_string(),
            repaint: None,
        };
        deps.status(&format!(
            "Music {}: song {} of {count}, {first} s",
            bed.id,
            k + 1
        ));
        let mut made = deps.song(&base).await?;
        for &target in &song.steps[1..] {
            deps.status(&format!(
                "Music {}: extending song {} to {target} s",
                bed.id,
                k + 1
            ));
            let (start, end, duration) =
                extend_fields(made.secs, f64::from(target) - made.secs, false);
            let request = SongRequest {
                duration_sec: duration,
                repaint: Some(Repaint {
                    source_hash: made.hash.clone(),
                    source_name: format!("{}.mp3", bed.id),
                    start,
                    end,
                }),
                ..base.clone()
            };
            made = deps.song(&request).await?;
        }
        let file = if count > 1 {
            format!("music/{}-{}.mp3", bed.id, k + 1)
        } else {
            format!("music/{}.mp3", bed.id)
        };
        deps.save(&made.hash, &file).await?;
        parts.push(file);
    }
    if parts.len() == 1 {
        return Ok(parts.remove(0));
    }
    let out = format!("music/{}.wav", bed.id);
    deps.join(&parts, SONG_CROSSFADE_SECONDS, &out).await?;
    Ok(out)
}

/// Whether `was` is done under `key` and its file is still there (`isDone`).
async fn is_done(was: Option<&FileProgress>, key: Option<&String>, deps: &dyn SoundDeps) -> bool {
    let Some(was) = was else {
        return false;
    };
    let Some(file) = was.file.as_deref() else {
        return false;
    };
    was.status == StepStatus::Done && Some(&was.key) == key && deps.exists(file).await
}

/// Make what is missing of the beds and lines; where each is and starts
/// (`makeSound`).
pub async fn make_sound(run: &mut SoundRun<'_>, deps: &dyn SoundDeps) -> Result<SoundMade, String> {
    let mut out = SoundMade::default();
    let spec = run.spec;
    for bed in &spec.sound.music {
        let (start, secs) = bed_span(bed, run.sections);
        let key = run.keys.music.get(&bed.id);
        if !is_done(run.music.get(&bed.id), key, deps).await {
            let file = make_bed(bed, secs, deps).await?;
            run.music.insert(
                bed.id.clone(),
                FileProgress {
                    key: key.cloned().unwrap_or_default(),
                    status: StepStatus::Done,
                    file: Some(file),
                },
            );
            deps.save_progress(&run.music, &run.narration).await?;
            out.made += 1;
        }
        out.beds.push(BedMade {
            id: bed.id.clone(),
            file: run.music[&bed.id].file.clone().unwrap_or_default(),
            start,
            secs,
        });
    }
    let count = spec.sound.narration.len();
    for (i, line) in spec.sound.narration.iter().enumerate() {
        let id = line_id(&line.section, i + 1);
        let key = run.keys.narration.get(&id);
        if !is_done(run.narration.get(&id), key, deps).await {
            deps.status(&format!("Narration {} of {count}", i + 1));
            let spoken = deps.speak(&line.text, line.voice.as_deref()).await?;
            let file = format!("narration/{id}.wav");
            deps.save(&spoken.hash, &file).await?;
            run.narration.insert(
                id.clone(),
                FileProgress {
                    key: key.cloned().unwrap_or_default(),
                    status: StepStatus::Done,
                    file: Some(file),
                },
            );
            deps.save_progress(&run.music, &run.narration).await?;
            out.made += 1;
        }
        let start = run.sections.get(&line.section).map_or(0.0, |s| s.start);
        out.lines.push(LineMade {
            file: run.narration[&id].file.clone().unwrap_or_default(),
            id,
            at: start + line.at_secs,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::plan::plan_clips;
    use super::super::progress::progress_keys;
    use super::super::spec::Narration;
    use super::super::test_specs::{fox_spec, ltx_model};
    use super::*;
    use crate::sync_util::LockExt;

    fn song(secs: u32, steps: &[u32]) -> SongPlan {
        SongPlan {
            secs,
            steps: steps.to_vec(),
        }
    }

    #[test]
    fn makes_a_bed_of_up_to_240_s_as_one_song() {
        assert_eq!(
            plan_bed(120.0, true),
            BedPlan {
                songs: vec![song(120, &[120])]
            }
        );
    }

    #[test]
    fn extends_a_300_s_bed_from_one_240_s_song() {
        assert_eq!(
            plan_bed(300.0, true),
            BedPlan {
                songs: vec![song(300, &[240, 300])]
            }
        );
        assert_eq!(plan_bed(600.0, true).songs[0].steps, [240, 480, 600]);
    }

    #[test]
    fn crossfades_two_songs_for_a_900_s_bed() {
        let plan = plan_bed(900.0, true);
        // Two songs of 451 s overlap by 2 s: 900 s in all.
        assert_eq!(
            plan.songs.iter().map(|s| s.secs).collect::<Vec<_>>(),
            [451, 451]
        );
        assert_eq!(plan.songs[0].steps, [240, 451]);
    }

    #[test]
    fn joins_songs_of_240_s_where_the_model_cant_extend() {
        let plan = plan_bed(300.0, false);
        assert_eq!(
            plan.songs
                .iter()
                .map(|s| s.steps.clone())
                .collect::<Vec<_>>(),
            [vec![151], vec![151]]
        );
    }

    /// A recording [`SoundDeps`]: songs are as long as asked, and a file
    /// exists once it was saved or joined.
    #[derive(Default)]
    struct Fake {
        requests: Mutex<Vec<SongRequest>>,
        saved: Mutex<Vec<String>>,
        joined: Mutex<Vec<(Vec<String>, u32, String)>>,
        spoken: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl SoundDeps for Fake {
        fn can_extend(&self) -> bool {
            true
        }
        async fn song(&self, request: &SongRequest) -> Result<Sound, String> {
            let mut requests = self.requests.lock_or_recover();
            requests.push(request.clone());
            Ok(Sound {
                hash: format!("h{}", requests.len()),
                secs: request.duration_sec,
            })
        }
        async fn speak(&self, text: &str, _voice: Option<&str>) -> Result<Sound, String> {
            self.spoken.lock_or_recover().push(text.to_string());
            Ok(Sound {
                hash: "speech".into(),
                secs: 3.0,
            })
        }
        async fn save(&self, _hash: &str, rel: &str) -> Result<(), String> {
            self.saved.lock_or_recover().push(rel.to_string());
            Ok(())
        }
        async fn join(&self, parts: &[String], secs: u32, out: &str) -> Result<(), String> {
            self.joined
                .lock_or_recover()
                .push((parts.to_vec(), secs, out.to_string()));
            Ok(())
        }
        async fn exists(&self, rel: &str) -> bool {
            self.saved.lock_or_recover().iter().any(|s| s == rel)
                || self.joined.lock_or_recover().iter().any(|j| j.2 == rel)
        }
        async fn save_progress(
            &self,
            _music: &BTreeMap<String, FileProgress>,
            _narration: &BTreeMap<String, FileProgress>,
        ) -> Result<(), String> {
            Ok(())
        }
        fn status(&self, _text: &str) {}
        fn seed(&self) -> u64 {
            5
        }
    }

    fn narrated() -> SequenceSpec {
        let mut spec = fox_spec();
        spec.sound.narration = vec![Narration {
            section: "forest".into(),
            at_secs: 4.0,
            text: "Summer comes.".into(),
            voice: None,
        }];
        spec
    }

    fn spans(list: [(&str, f64, f64); 2]) -> BTreeMap<String, Span> {
        list.into_iter()
            .map(|(id, start, end)| (id.to_string(), Span { start, end }))
            .collect()
    }

    #[tokio::test]
    async fn makes_a_300_s_bed_from_a_song_and_an_extend_of_it_and_speaks_each_line() {
        let spec = narrated();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let keys = progress_keys(&spec, &plan);
        let sections = spans([("snow", 0.0, 150.0), ("forest", 155.0, 300.0)]);
        let mut run = SoundRun {
            spec: &spec,
            sections: &sections,
            keys: &keys,
            music: BTreeMap::new(),
            narration: BTreeMap::new(),
        };
        let deps = Fake::default();
        let made = make_sound(&mut run, &deps).await.unwrap();
        {
            let requests = deps.requests.lock_or_recover();
            let asked: Vec<(bool, f64)> = requests
                .iter()
                .map(|q| (q.repaint.is_some(), q.duration_sec))
                .collect();
            assert_eq!(asked, [(false, 240.0), (true, 300.0)]);
            let repaint = requests[1].repaint.as_ref().unwrap();
            assert_eq!(repaint.source_hash, "h1");
            assert_eq!((repaint.start, repaint.end), (240.0, 300.0));
            assert_eq!(requests[1].caption, "gentle solo piano");
            assert_eq!(requests[1].lyrics, None);
        }
        assert_eq!(
            made.beds,
            [BedMade {
                id: "piano".into(),
                file: "music/piano.mp3".into(),
                start: 0.0,
                secs: 300.0
            }]
        );
        assert_eq!(*deps.spoken.lock_or_recover(), ["Summer comes."]);
        assert_eq!(
            made.lines,
            [LineMade {
                id: "forest-1".into(),
                file: "narration/forest-1.wav".into(),
                at: 159.0
            }]
        );
        // A second run finds both done.
        let again = make_sound(&mut run, &deps).await.unwrap();
        assert_eq!(again.made, 0);
        assert_eq!(deps.requests.lock_or_recover().len(), 2);
    }

    #[tokio::test]
    async fn joins_songs_for_a_long_bed_into_one_file() {
        let spec = narrated();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let keys = progress_keys(&spec, &plan);
        let sections = spans([("snow", 0.0, 450.0), ("forest", 450.0, 900.0)]);
        let mut run = SoundRun {
            spec: &spec,
            sections: &sections,
            keys: &keys,
            music: BTreeMap::new(),
            narration: BTreeMap::new(),
        };
        let deps = Fake::default();
        let made = make_sound(&mut run, &deps).await.unwrap();
        assert!(deps
            .saved
            .lock_or_recover()
            .iter()
            .any(|s| s == "music/piano-1.mp3"));
        assert_eq!(
            *deps.joined.lock_or_recover(),
            [(
                vec![
                    "music/piano-1.mp3".to_string(),
                    "music/piano-2.mp3".to_string()
                ],
                2,
                "music/piano.wav".to_string()
            )]
        );
        assert_eq!(made.beds[0].file, "music/piano.wav");
    }
}
