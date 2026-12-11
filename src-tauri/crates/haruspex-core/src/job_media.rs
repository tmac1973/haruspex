//! Sound and the app's media commands, for jobs: what the video sequence job
//! reaches outside itself for, besides pictures (`job_images`) and clips
//! (`job_video`).
//!
//! - [`JobSoundHost`] makes a song with Settings → Music generation (and
//!   lengthens one with ACE-Step's `repaint`, as `edit_music` does), and
//!   speaks a line with Settings → Audio → Speech engine. Each lands in the
//!   app's audio cache, measured.
//! - [`JobMediaHost`] runs one of the app's video and audio commands
//!   ([`MEDIA_COMMANDS`]), taking and answering the JSON the window's
//!   `invoke` does. The app fills in `overrides` and `settings` (Settings →
//!   Video editing) when the job leaves them out, so the core never reads
//!   them.
//!
//! A core with no host for them has no sound and no media commands.

use async_trait::async_trait;
use serde_json::Value;

use crate::inference::CancellationToken;

/// The most one extend adds, in seconds (`MAX_EXTEND_SECONDS`).
pub const MAX_EXTEND_SECONDS: f64 = 240.0;

/// A stretch ACE-Step redoes on a source song (`repaint`); past either end
/// it lengthens the song.
#[derive(Clone, Debug, PartialEq)]
pub struct Repaint {
    /// The source song's hash in the audio cache, and its file name.
    pub source_hash: String,
    pub source_name: String,
    /// In seconds; a start below 0 adds an intro, and an end of -1 then
    /// means the source's start.
    pub start: f64,
    pub end: f64,
}

/// One song to make (`MusicRequest`, cut to what a job asks).
#[derive(Clone, Debug, PartialEq)]
pub struct SongRequest {
    /// What the audio cache calls it.
    pub title: String,
    pub caption: String,
    /// `None` for an instrumental.
    pub lyrics: Option<String>,
    /// For a plain song, its length; for a repaint, the length it ends at.
    pub duration_sec: f64,
    pub seed: u64,
    /// `mp3` or `wav`.
    pub format: String,
    /// Redo or lengthen a source song instead of making a new one.
    pub repaint: Option<Repaint>,
}

/// The fields that add `add` seconds to a song `len` seconds long
/// (`extendFields`): at its end, or at its start as an intro. The repaint
/// window, and the length the song ends at.
pub fn extend_fields(len: f64, add: f64, at_start: bool) -> (f64, f64, f64) {
    let round = |s: f64| (s * 10.0).round() / 10.0;
    let duration = round(len + add);
    if at_start {
        (-add, -1.0, duration)
    } else {
        (round(len), duration, duration)
    }
}

/// A song or a spoken line in the audio cache.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    pub hash: String,
    /// As measured from the file, else as the server said.
    pub secs: f64,
}

/// Where Settings → Music generation's songs can be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicPlace {
    /// No music generation is set up.
    None,
    /// The host makes them (a llama-toolchest server or an ace-server).
    Here,
    /// Only the window can (a music backend the host doesn't know).
    NeedsWindow,
}

/// Music and speech for a job.
#[async_trait]
pub trait JobSoundHost: Send + Sync {
    /// Where songs are made with Settings → Music generation as it is now.
    fn music(&self) -> MusicPlace;

    /// The tasks the music model takes (`tasks()`): `repaint` among them
    /// when it can lengthen a song.
    async fn music_tasks(&self, cancel: &CancellationToken) -> Result<Vec<String>, String>;

    /// Make one song, measured.
    async fn song(
        &self,
        request: &SongRequest,
        cancel: &CancellationToken,
    ) -> Result<Sound, String>;

    /// Speak `text` with Settings → Audio → Speech engine: in `voice` (a
    /// Kokoro voice, or a saved voice on a speech server), else the
    /// engine's own.
    async fn speak(
        &self,
        text: &str,
        voice: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Sound, String>;
}

/// The app commands a job may run through [`JobMediaHost`], by their
/// `invoke` names.
pub const MEDIA_COMMANDS: &[&str] = &[
    "fs_list_dir",
    "video_binaries_status",
    "video_probe_folder",
    "video_episode_ensure",
    "video_frames",
    "video_still_extract",
    "video_project_cut",
    "video_render_start",
    "task_list",
    "task_cancel",
    "task_take_notices",
    "audio_cache_import",
    "audio_save_in_folder",
    "audio_join",
    "audio_crossfade_join",
    "audio_silences",
];

/// The app's video and audio commands, for a job.
#[async_trait]
pub trait JobMediaHost: Send + Sync {
    /// Run `name`, one of [`MEDIA_COMMANDS`], with the arguments the
    /// window's `invoke` passes (camelCase); its answer as JSON. A stopped
    /// job drops the call.
    async fn command(
        &self,
        name: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> Result<Value, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extending_adds_at_the_end_or_as_an_intro() {
        assert_eq!(extend_fields(240.0, 240.0, false), (240.0, 480.0, 480.0));
        assert_eq!(extend_fields(239.96, 60.0, false), (240.0, 300.0, 300.0));
        assert_eq!(extend_fields(100.0, 20.0, true), (-20.0, -1.0, 120.0));
    }
}
