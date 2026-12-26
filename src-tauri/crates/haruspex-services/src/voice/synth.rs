//! What a conversation speaks with: Pocket TTS, or Kokoro when that is
//! chosen or Pocket TTS can't speak.

use super::speech::{SampleSink, Synthesize, SPEECH_RATE};
use super::text_pieces::text_pieces;
use crate::pocket_tts::{self, PocketLease, PocketTts, VoiceChoice};
use crate::server_util::BoxFuture;
use crate::sidecar_util::SidecarHost;
use crate::sync_util::LockExt;
use crate::tts::KokoServer;
use log::warn;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Left before a sentence that is made again, when part of it was given
/// already (200 ms).
const BEFORE_AGAIN: usize = SPEECH_RATE as usize / 5;

/// Kokoro, in one of its voices and at its own pace.
pub struct KokoVoice {
    pub koko: Arc<KokoServer>,
    /// Settings → Audio's text-to-speech voice.
    pub voice: String,
    pub sidecars: SidecarHost,
    pub data_dir: Option<PathBuf>,
}

/// The voice that stands in for Pocket TTS. A trait for the tests.
trait StandIn: Send + Sync {
    /// Get it ready before a conversation, however long that takes.
    fn start(&self) -> BoxFuture<Result<(), String>>;
    fn speak(&self, text: String, sound: Sound) -> BoxFuture<Result<(), String>>;
    /// Start it again if it is gone. An error when it can't be up soon.
    fn revive(&self) -> BoxFuture<Result<(), String>>;
    /// Whether it is there, so that a failure was the sentence's.
    fn answers(&self) -> BoxFuture<bool>;
}

impl StandIn for KokoVoice {
    fn start(&self) -> BoxFuture<Result<(), String>> {
        let koko = Arc::clone(&self.koko);
        let (sidecars, data) = (self.sidecars.clone(), self.data_dir.clone());
        Box::pin(async move { koko.start_and_wait(&sidecars, data.as_deref()).await })
    }

    fn speak(&self, text: String, sound: Sound) -> BoxFuture<Result<(), String>> {
        let koko = Arc::clone(&self.koko);
        let voice = self.voice.clone();
        Box::pin(async move {
            let give = |samples| {
                sound.give(samples);
                true
            };
            koko.stream(&text, &voice, 1.0, give).await.map(drop)
        })
    }

    fn revive(&self) -> BoxFuture<Result<(), String>> {
        let koko = Arc::clone(&self.koko);
        let (sidecars, data) = (self.sidecars.clone(), self.data_dir.clone());
        // On a task of its own: a start that nobody waits for any more, since
        // the sentence was dropped, must still be kept track of.
        let work = tokio::spawn(async move { koko.revive(&sidecars, data.as_deref()).await });
        Box::pin(async move { work.await.map_err(|e| e.to_string())? })
    }

    fn answers(&self) -> BoxFuture<bool> {
        let koko = Arc::clone(&self.koko);
        Box::pin(async move { koko.answers().await })
    }
}

/// Where a sentence goes as it is made, through however many tries.
#[derive(Clone)]
struct Sound(Arc<Mutex<Given>>);

struct Given {
    on: SampleSink,
    /// Part of the sentence was given since it last began.
    any: bool,
}

impl Sound {
    fn new(on: SampleSink) -> Self {
        Self(Arc::new(Mutex::new(Given { on, any: false })))
    }

    fn give(&self, samples: Vec<f32>) {
        let mut given = self.0.lock_or_recover();
        given.any = true;
        (given.on)(samples);
    }

    /// The sentence comes again from its beginning. What the user heard of it
    /// must not run into that.
    fn again(&self) {
        let mut given = self.0.lock_or_recover();
        if std::mem::take(&mut given.any) {
            (given.on)(vec![0.0; BEFORE_AGAIN]);
        }
    }
}

/// The voice of a conversation. It speaks with Pocket TTS for as long as that
/// works, and then with Kokoro.
///
/// A sentence comes to its end only when one voice has said all of it: when
/// one breaks off, the sentence starts again. An approval rests on that.
pub struct ConversationVoice(Arc<Voices>);

struct Voices {
    /// None once Kokoro speaks.
    pocket: Mutex<Option<Arc<PocketLease>>>,
    kokoro: Box<dyn StandIn>,
    /// Why Kokoro took over, until it has spoken and the user is told.
    untold: Mutex<Option<String>>,
    /// Tells the user that Kokoro speaks from now on, and why.
    tell: Box<dyn Fn(String) + Send + Sync>,
    /// Nothing can speak any more.
    gone: Box<dyn Fn() + Send + Sync>,
}

/// What a conversation's voice is made of.
pub struct VoiceParts<'a> {
    pub pocket: &'a PocketTts,
    pub kokoro: KokoVoice,
    pub models_dir: &'a std::path::Path,
    /// The user's saved voices.
    pub voices_root: &'a std::path::Path,
}

impl ConversationVoice {
    /// The voice that `setting` names, ready to speak. Its files have to be
    /// here ([`pocket_tts::download`]). When Pocket TTS doesn't start, Kokoro
    /// speaks and `tell` hears why. `gone` is called when neither can speak
    /// any more: end the conversation then.
    pub async fn ready(
        setting: &str,
        parts: VoiceParts<'_>,
        tell: impl Fn(String) + Send + Sync + 'static,
        gone: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let file = VoiceChoice::of(setting, parts.voices_root)
            .file(parts.models_dir, parts.voices_root)
            .filter(|_| pocket_tts::unavailable().is_none());
        let pocket = match file {
            Some(file) => {
                let sidecars = parts.kokoro.sidecars.clone();
                Some(parts.pocket.lease(sidecars, parts.models_dir, &file).await)
            }
            None => None,
        };
        Self::with(
            pocket,
            Box::new(parts.kokoro),
            Box::new(tell),
            Box::new(gone),
        )
        .await
    }

    async fn with(
        pocket: Option<Result<PocketLease, String>>,
        kokoro: Box<dyn StandIn>,
        tell: Box<dyn Fn(String) + Send + Sync>,
        gone: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let pocket = match pocket {
            Some(Ok(lease)) => Some(Arc::new(lease)),
            Some(Err(why)) => {
                kokoro.start().await?;
                tell(stands_in("didn't start", &why));
                None
            }
            None => {
                kokoro.start().await?;
                None
            }
        };
        Ok(Self(Arc::new(Voices {
            pocket: Mutex::new(pocket),
            kokoro,
            untold: Mutex::new(None),
            tell,
            gone,
        })))
    }
}

fn stands_in(what: &str, why: &str) -> String {
    format!("Kokoro is speaking, because the conversation voice {what}: {why}")
}

impl Synthesize for ConversationVoice {
    fn stream(&self, text: String, on: SampleSink) -> BoxFuture<Result<(), String>> {
        let voices = Arc::clone(&self.0);
        Box::pin(async move { voices.speak(text, Sound::new(on)).await })
    }
}

impl Voices {
    async fn speak(&self, text: String, sound: Sound) -> Result<(), String> {
        // Neither voice can say this, and neither is broken for it.
        if !text.contains(char::is_alphanumeric) {
            return Err("No text to speak".into());
        }
        let pocket = self.pocket.lock_or_recover().clone();
        if let Some(pocket) = pocket {
            let mut on = |samples| sound.give(samples);
            let pieces = text_pieces(&text, &|piece| pocket.says_whole(piece));
            let spoken = pocket.speak(&pieces, &mut on, || sound.again());
            let Err(why) = spoken.await else {
                return Ok(());
            };
            // The last use of it stops its server.
            if self.pocket.lock_or_recover().take().is_some() {
                *self.untold.lock_or_recover() = Some(stands_in("stopped working", &why));
            }
            sound.again();
        }
        self.kokoro_speaks(text, sound).await?;
        let untold = self.untold.lock_or_recover().take();
        if let Some(notice) = untold {
            (self.tell)(notice);
        }
        Ok(())
    }

    async fn kokoro_speaks(&self, text: String, sound: Sound) -> Result<(), String> {
        let Err(why) = self.kokoro.speak(text.clone(), sound.clone()).await else {
            return Ok(());
        };
        warn!("Kokoro didn't speak, trying once more: {why}");
        if let Err(why) = self.kokoro.revive().await {
            (self.gone)();
            return Err(why);
        }
        sound.again();
        let spoken = self.kokoro.speak(text, sound).await;
        if spoken.is_err() && !self.kokoro.answers().await {
            (self.gone)();
        }
        spoken
    }
}

#[cfg(test)]
#[path = "synth_tests.rs"]
mod tests;
