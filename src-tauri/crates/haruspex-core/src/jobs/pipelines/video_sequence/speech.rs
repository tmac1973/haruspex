//! The Speech stage: every speaking section's lines spoken into
//! `narration/<section>-line-NN.wav`, with their lengths and pauses, before
//! the clip plan is built from them; then each speaking window's slice of
//! the speech joined into `narration/<section>-win-NN.wav`.
//!
//! A line already spoken, whose file is there and whose text and voice are
//! unchanged, isn't spoken again, so a re-run gets the same lengths and the
//! same windows. A window's WAV is joined again only when its parts changed.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/speech.ts`. The stage
//! reaches outside itself through [`SpeechDeps`].

use std::collections::BTreeMap;

use async_trait::async_trait;

use super::plan::ClipPlan;
use super::progress::{parts_key, LineProgress, SequenceProgress, WindowProgress};
use super::speaking::{line_file, LineSpeech, Silence};
use super::spec::{Section, SequenceSpec, SpeakingSection};
use super::stage_error::StageError;

/// A line spoken into the audio cache: its hash and length.
#[derive(Clone, Debug, PartialEq)]
pub struct Spoken {
    pub hash: String,
    pub secs: f64,
}

/// A stretch of a file to join (the `join` parts).
#[derive(Clone, Debug, PartialEq)]
pub struct JoinPart {
    pub path: String,
    pub from_secs: f64,
    pub to_secs: f64,
}

/// What the Speech stage reaches outside itself for (`SpeechDeps`). Paths
/// are relative to the episode folder.
#[async_trait]
pub trait SpeechDeps: Send + Sync {
    /// Speak a line into the audio cache, in `voice` (the default for `None`).
    async fn speak(&self, text: &str, voice: Option<&str>) -> Result<Spoken, String>;

    /// A sound from the audio cache, into the episode folder.
    async fn save(&self, hash: &str, rel: &str) -> Result<(), String>;

    async fn exists(&self, rel: &str) -> bool;

    /// The pauses in a WAV.
    async fn silences(&self, rel: &str) -> Result<Vec<Silence>, String>;

    /// Join stretches of files into `out`.
    async fn join(&self, parts: &[JoinPart], out: &str) -> Result<(), String>;

    /// Write the progress file as it is now.
    async fn save_progress(&self, progress: &SequenceProgress) -> Result<(), String>;

    fn status(&self, text: &str);
}

/// The spec's speaking sections, in order (`speakingSections`).
pub fn speaking_sections(spec: &SequenceSpec) -> Vec<&SpeakingSection> {
    spec.sections
        .iter()
        .filter_map(|s| match s {
            Section::Speaking(sp) => Some(sp),
            _ => None,
        })
        .collect()
}

/// Speak what isn't spoken yet (`speakLines`); how many lines were spoken
/// now.
pub async fn speak_lines(
    spec: &SequenceSpec,
    progress: &mut SequenceProgress,
    deps: &dyn SpeechDeps,
) -> Result<usize, StageError> {
    progress.speech.get_or_insert_with(BTreeMap::new);
    let lines: Vec<_> = speaking_sections(spec)
        .into_iter()
        .flat_map(|s| {
            s.lines
                .iter()
                .enumerate()
                .map(|(i, line)| (line, line_file(&s.id, i + 1)))
        })
        .collect();
    let mut spoken = 0;
    for (k, (line, file)) in lines.iter().enumerate() {
        let voice = line.voice.clone().unwrap_or_default();
        let was = progress.speech.as_ref().and_then(|s| s.get(&line.id));
        if let Some(was) = was.filter(|w| w.text == line.text && w.voice == voice) {
            if deps.exists(&was.file).await {
                continue;
            }
        }
        deps.status(&format!("Speaking line {} of {}", k + 1, lines.len()));
        let made = deps.speak(&line.text, line.voice.as_deref()).await?;
        deps.save(&made.hash, file).await?;
        let silences = deps.silences(file).await?;
        let entry = LineProgress {
            file: file.clone(),
            secs: made.secs,
            hash: made.hash,
            text: line.text.clone(),
            voice,
            silences,
        };
        progress
            .speech
            .get_or_insert_with(BTreeMap::new)
            .insert(line.id.clone(), entry);
        deps.save_progress(progress).await?;
        spoken += 1;
    }
    Ok(spoken)
}

/// The spoken lines as the plan takes them (`speechMap`).
pub fn speech_map(progress: &SequenceProgress) -> BTreeMap<String, LineSpeech> {
    progress
        .speech
        .iter()
        .flatten()
        .map(|(id, l)| {
            let speech = LineSpeech {
                file: l.file.clone(),
                secs: l.secs,
                hash: l.hash.clone(),
                silences: l.silences.clone(),
            };
            (id.clone(), speech)
        })
        .collect()
}

/// Join each window's speech that isn't joined from these parts yet
/// (`joinWindows`); how many were joined now.
pub async fn join_windows(
    plan: &ClipPlan,
    progress: &mut SequenceProgress,
    deps: &dyn SpeechDeps,
) -> Result<usize, StageError> {
    progress.windows.get_or_insert_with(BTreeMap::new);
    let mut joined = 0;
    for item in plan.generated() {
        let Some(audio) = &item.audio else {
            continue;
        };
        let key = parts_key(&audio.parts);
        let was = progress.windows.as_ref().and_then(|w| w.get(&item.id));
        if let Some(was) = was.filter(|w| w.parts_key == key && w.file == audio.out) {
            if deps.exists(&was.file).await {
                continue;
            }
        }
        let parts: Vec<JoinPart> = audio
            .parts
            .iter()
            .map(|p| JoinPart {
                path: p.file.clone(),
                from_secs: p.from_secs,
                to_secs: p.to_secs,
            })
            .collect();
        deps.join(&parts, &audio.out).await?;
        let entry = WindowProgress {
            file: audio.out.clone(),
            parts_key: key,
        };
        progress
            .windows
            .get_or_insert_with(BTreeMap::new)
            .insert(item.id.clone(), entry);
        deps.save_progress(progress).await?;
        joined += 1;
    }
    Ok(joined)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    use super::super::plan::plan_clips;
    use super::super::progress::empty_progress;
    use super::super::speaking::Speaking;
    use super::super::test_specs::*;
    use super::*;
    use crate::sync_util::LockExt;

    /// What the fake saw.
    #[derive(Default)]
    struct Log {
        files: BTreeSet<String>,
        takes: u32,
        spoken: Vec<(String, Option<String>)>,
        saved: Vec<(String, String)>,
    }

    /// A voice and episode folder that record what they are asked; each
    /// line is as long as `lengths` says, else 3 s.
    #[derive(Default)]
    struct Fake {
        lengths: BTreeMap<&'static str, f64>,
        log: Mutex<Log>,
    }

    impl Fake {
        fn with(lengths: &[(&'static str, f64)]) -> Self {
            Self {
                lengths: lengths.iter().copied().collect(),
                ..Self::default()
            }
        }

        fn log(&self) -> std::sync::MutexGuard<'_, Log> {
            self.log.lock_or_recover()
        }
    }

    #[async_trait]
    impl SpeechDeps for Fake {
        async fn speak(&self, text: &str, voice: Option<&str>) -> Result<Spoken, String> {
            let mut log = self.log();
            log.takes += 1;
            log.spoken.push((text.into(), voice.map(str::to_string)));
            Ok(Spoken {
                hash: format!("take-{}", log.takes),
                secs: self.lengths.get(text).copied().unwrap_or(3.0),
            })
        }

        async fn save(&self, hash: &str, rel: &str) -> Result<(), String> {
            let mut log = self.log();
            log.saved.push((hash.into(), rel.into()));
            log.files.insert(rel.into());
            Ok(())
        }

        async fn exists(&self, rel: &str) -> bool {
            self.log().files.contains(rel)
        }

        async fn silences(&self, _: &str) -> Result<Vec<Silence>, String> {
            Ok(vec![Silence {
                start: 1.0,
                end: 1.2,
            }])
        }

        async fn join(&self, _: &[JoinPart], out: &str) -> Result<(), String> {
            self.log().files.insert(out.into());
            Ok(())
        }

        async fn save_progress(&self, _: &SequenceProgress) -> Result<(), String> {
            Ok(())
        }

        fn status(&self, _: &str) {}
    }

    fn plan_of(spec: &SequenceSpec, progress: &SequenceProgress) -> ClipPlan {
        let speaking = Speaking {
            limits: s2v_10s(),
            speech: Some(speech_map(progress)),
        };
        plan_clips(spec, &ltx_model(), true, Some(&speaking))
    }

    #[tokio::test]
    async fn speaks_each_line_into_its_file_with_its_length_and_pauses() {
        let fake = Fake::with(&[("Then they jump.", 1.4)]);
        let mut progress = empty_progress("x");
        let spoken = speak_lines(&presenter_spec(), &mut progress, &fake).await;
        assert_eq!(spoken, Ok(3));
        assert_eq!(
            progress.speech.as_ref().unwrap()["l3"],
            LineProgress {
                file: "narration/host-line-03.wav".into(),
                secs: 1.4,
                hash: "take-3".into(),
                text: "Then they jump.".into(),
                voice: String::new(),
                silences: vec![Silence {
                    start: 1.0,
                    end: 1.2
                }],
            }
        );
        let log = fake.log();
        assert!(log.spoken.contains(&(
            "They hear a mouse under a metre of snow.".into(),
            Some("Tim".into())
        )));
        assert_eq!(
            log.saved[0],
            ("take-1".into(), "narration/host-line-01.wav".into())
        );
    }

    #[tokio::test]
    async fn speaks_nothing_on_a_rerun_and_plans_the_same_windows() {
        let fake = Fake::default();
        let mut progress = empty_progress("x");
        speak_lines(&presenter_spec(), &mut progress, &fake)
            .await
            .unwrap();
        let before = plan_of(&presenter_spec(), &progress);
        fake.log().spoken.clear();
        let again = speak_lines(&presenter_spec(), &mut progress, &fake).await;
        assert_eq!(again, Ok(0));
        assert!(fake.log().spoken.is_empty());
        let after = plan_of(&presenter_spec(), &progress);
        assert_eq!(after, before);
    }

    #[tokio::test]
    async fn speaks_a_changed_line_again_rejoins_its_window_and_changes_that_window_only() {
        let fake = Fake::with(&[("Foxes hunt by sound.", 4.0), ("Then they jump.", 9.0)]);
        let mut progress = empty_progress("x");
        let spec = presenter_spec();
        speak_lines(&spec, &mut progress, &fake).await.unwrap();
        let first = plan_of(&spec, &progress);
        assert_eq!(join_windows(&first, &mut progress, &fake).await, Ok(2));
        assert_eq!(join_windows(&first, &mut progress, &fake).await, Ok(0));
        let mut changed = presenter_spec();
        let Section::Speaking(host) = &mut changed.sections[1] else {
            panic!("no host");
        };
        host.lines[2].voice = Some("Narrator".into());
        assert_eq!(speak_lines(&changed, &mut progress, &fake).await, Ok(1));
        let second = plan_of(&changed, &progress);
        let win = |p: &ClipPlan, id: &str| p.items.iter().find(|i| i.id() == id).cloned();
        assert_eq!(win(&second, "host-01"), win(&first, "host-01"));
        assert_ne!(win(&second, "host-02"), win(&first, "host-02"));
        assert_eq!(join_windows(&second, &mut progress, &fake).await, Ok(1));
    }
}
