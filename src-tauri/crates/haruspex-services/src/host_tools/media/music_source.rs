//! A song a music tool works on (`src/lib/agent/tools/_musicSource.ts`): one
//! the user attached ("attached", "attached:2"), one made earlier in the
//! conversation by its `haruspex-audio://` URL, or a file in the working
//! folder. Its length is measured, and a song over ten minutes is refused.
//! The rules and sentences are the window's.

use std::path::{Path, PathBuf};

use haruspex_core::db::InstanceDb;
use haruspex_core::tools::ToolExecContext;

use crate::fs_tools::path::resolve_in_workdir;

/// ace-server's longest source: 15000 latent frames at 25 a second.
pub const MAX_SOURCE_SECONDS: f64 = 600.0;

/// A song read for upload: the name a server sees, its bytes, and how long
/// it is.
#[derive(Clone, PartialEq)]
pub struct Song {
    pub name: String,
    pub bytes: Vec<u8>,
    pub seconds: f64,
}

impl std::fmt::Debug for Song {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Song")
            .field("name", &self.name)
            .field("bytes", &self.bytes.len())
            .field("seconds", &self.seconds)
            .finish()
    }
}

impl Song {
    /// The song as the upload part `field` (`audio`, `ref_audio`).
    pub fn part(&self, field: &str) -> crate::comfy::FilePart {
        crate::comfy::FilePart {
            field: field.into(),
            filename: self.name.clone(),
            bytes: self.bytes.clone(),
        }
    }
}

/// A cached song's file name for the server, from its first bytes
/// (`cachedSongName`): the cache keeps WAV, FLAC and OGG too, and a server
/// may go by the extension.
pub fn cached_song_name(bytes: &[u8]) -> &'static str {
    match bytes.get(..4) {
        Some(b"RIFF") => "source.wav",
        Some(b"fLaC") => "source.flac",
        Some(b"OggS") => "source.ogg",
        _ => "source.mp3",
    }
}

/// The hash in a `haruspex-audio:` URL, in either platform's form.
fn audio_hash(url: &str) -> Option<String> {
    let url = url.trim();
    let hash = url
        .strip_prefix("haruspex-audio://localhost/")
        .or_else(|| url.strip_prefix("http://haruspex-audio.localhost/"))?;
    (hash.len() == 64 && hash.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')))
        .then(|| hash.to_string())
}

/// `attached` (1) or `attached:N`, any case.
fn attached_number(raw: &str) -> Option<usize> {
    let lower = raw.to_lowercase();
    let rest = lower.strip_prefix("attached")?;
    if rest.is_empty() {
        return Some(1);
    }
    let digits = rest.strip_prefix(':')?;
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(digits.parse().unwrap_or(0))
}

/// The cache hash of the user's `n`th attached audio file, or why there is
/// none.
fn attached_hash(n: usize, what: &str, ctx: &ToolExecContext) -> Result<String, String> {
    let hashes = &ctx.user_audio;
    if hashes.is_empty() {
        return Err(format!("{what}: the user hasn't attached an audio file."));
    }
    if n < 1 || n > hashes.len() {
        return Err(if hashes.len() == 1 {
            format!("{what}: there is one attached audio file; use \"attached\".")
        } else {
            format!(
                "{what}: there are {} attached audio files; use attached:1 to attached:{}.",
                hashes.len(),
                hashes.len()
            )
        });
    }
    Ok(hashes[n - 1].clone())
}

/// True for `scheme:` that is not a Windows drive (`C:\`, `c:/`).
fn has_scheme(raw: &str) -> bool {
    let Some((scheme, rest)) = raw.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    let shaped = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
    let drive = scheme.len() == 1 && rest.starts_with(['\\', '/']);
    shaped && !drive
}

/// The song `raw` names, read but not measured: its name, bytes and file;
/// or why it can't be used. `what` names the argument (`source`,
/// `style_reference`).
pub fn read_song(
    raw: &str,
    what: &str,
    ctx: &ToolExecContext,
    db: &crate::db::UserDb,
    audio_dir: &Path,
) -> Result<(String, Vec<u8>, PathBuf), String> {
    let reference = raw.trim();
    if reference.is_empty() {
        return Err(format!("{what} is empty."));
    }
    let hash = match attached_number(reference) {
        Some(n) => Some(attached_hash(n, what, ctx)?),
        None => audio_hash(reference),
    };
    if let Some(hash) = hash {
        let gone = || {
            format!("{what} is no longer in the audio cache; make the song again or give a file.")
        };
        let bytes =
            crate::audio_cache::store::read_bytes(db, audio_dir, &hash).map_err(|_| gone())?;
        let path =
            crate::audio_cache::store::cached_path(db, audio_dir, &hash).map_err(|_| gone())?;
        return Ok((cached_song_name(&bytes).to_string(), bytes, path));
    }
    if has_scheme(reference) {
        return Err(format!(
            "{what} must be \"attached\", a haruspex-audio:// URL from this conversation, or a file in the working folder."
        ));
    }
    let Some(workdir) = ctx.workdir.as_ref() else {
        return Err(format!(
            "{what} is a path, but there is no working folder. In Chat, the user picks one with the folder button."
        ));
    };
    let lower = reference.to_lowercase();
    if ![".mp3", ".wav", ".flac", ".ogg"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        return Err(format!(
            "{what} must be an .mp3, .wav, .flac or .ogg file. For audio the user attached, pass \"attached\"."
        ));
    }
    let file = resolve_in_workdir(workdir, reference)
        .map_err(|e| format!("Could not read {reference}: {e}"))?;
    let bytes = std::fs::read(&file).map_err(|e| format!("Could not read {reference}: {e}"))?;
    let name = reference
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or("source.mp3")
        .to_string();
    Ok((name, bytes, file))
}

/// A song's length checked against what can be worked on.
pub fn checked_seconds(seconds: Option<f64>, what: &str) -> Result<f64, String> {
    let Some(seconds) = seconds else {
        return Err(format!("{what} could not be read as audio."));
    };
    if seconds > MAX_SOURCE_SECONDS {
        return Err(format!(
            "{what} is {} s long; songs up to {} s can be worked on.",
            seconds.round(),
            MAX_SOURCE_SECONDS
        ));
    }
    Ok(seconds)
}

/// The song `raw` names, read and measured (`resolveSong`).
pub async fn resolve_song(
    raw: &str,
    what: &str,
    ctx: &ToolExecContext,
    db: &InstanceDb,
    audio_dir: &Path,
) -> Result<Song, String> {
    let (name, bytes, file) = read_song(raw, what, ctx, &super::user_of(ctx)?, audio_dir)?;
    let measured = super::job_media::measured_file(db, &file, &bytes).await;
    let seconds = checked_seconds(measured, what)?;
    let tools = super::job_media::video_overrides(db);
    let (name, bytes) = sendable(name, bytes, &tools).await?;
    Ok(Song {
        name,
        bytes,
        seconds,
    })
}

/// A score a cover follows, and the length of the song it came from, when
/// it came from one (`MusicScore`).
#[derive(Clone, Debug, PartialEq)]
pub struct Score {
    pub text: String,
    pub seconds: Option<f64>,
}

/// The ABC score `raw` names (`resolveScore`): an `.abc` file in the working
/// folder, or a song in the audio cache whose model wrote one.
pub async fn resolve_score(
    raw: &str,
    ctx: &ToolExecContext,
    db: &InstanceDb,
    audio_dir: &Path,
) -> Result<Score, String> {
    let reference = raw.trim();
    if reference.to_lowercase().ends_with(".abc") {
        let Some(workdir) = ctx.workdir.as_ref() else {
            return Err("score is a path, but there is no working folder. In Chat, the user picks one with the folder button.".into());
        };
        let file = resolve_in_workdir(workdir, reference)
            .map_err(|e| format!("Could not read {reference}: {e}"))?;
        let text = std::fs::read_to_string(&file)
            .map_err(|e| format!("Could not read {reference}: {e}"))?;
        if text.trim().is_empty() {
            return Err(format!("{reference} is empty."));
        }
        return Ok(Score {
            text,
            seconds: None,
        });
    }
    let hash = match attached_number(reference) {
        Some(n) => attached_hash(n, "score", ctx)?,
        None => audio_hash(reference).ok_or_else(|| {
            "score must be an .abc file in the working folder, or the haruspex-audio:// URL of a song an ACE Music model made.".to_string()
        })?,
    };
    let user = super::user_of(ctx)?;
    let text = user
        .audio_score(&hash)
        .ok()
        .flatten()
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| {
            "That song has no score: only songs an ACE Music model made keep one. Give an .abc file instead.".to_string()
        })?;
    // The length is only a default; the score is what counts.
    let seconds = match (
        crate::audio_cache::store::read_bytes(&user, audio_dir, &hash),
        crate::audio_cache::store::cached_path(&user, audio_dir, &hash),
    ) {
        (Ok(bytes), Ok(file)) => super::job_media::measured_file(db, &file, &bytes).await,
        _ => None,
    };
    Ok(Score { text, seconds })
}

/// The song as every music server can decode it: ACE-Step reads only WAV
/// and MP3 (llama-toolchest answers a FLAC with "Failed to decode audio"),
/// so a FLAC or OGG, such as every dropped WMA, M4A, AAC or Opus file, is
/// made a 16-bit WAV here, before it is sent anywhere.
async fn sendable(
    name: String,
    bytes: Vec<u8>,
    tools: &crate::video::binaries::BinaryOverrides,
) -> Result<(String, Vec<u8>), String> {
    let part = crate::comfy::FilePart {
        field: "audio".into(),
        filename: name,
        bytes,
    };
    let mut parts = crate::ace::songs_readable(vec![part], tools, "the music server")
        .await
        .map_err(|e| e.to_string())?;
    let part = parts.remove(0);
    Ok((part.filename, part.bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::inference::CancellationToken;

    fn ctx(workdir: Option<&Path>, user_audio: Vec<String>) -> ToolExecContext {
        use haruspex_core::tools::{
            HeadlessInteractionDelegate, NoopScreenCaptureService, ToolModeProfile,
        };
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio,
            skills: None,
            session_id: "s".into(),
            turn_id: "t".into(),
            profile: ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: workdir.map(Path::to_path_buf),
            db: None,
            user_db: None,
            user_paths: None,
            bus: haruspex_core::events::EventBus::default(),
            redactor: haruspex_core::secrets::SecretRedactor::new(),
            screen: std::sync::Arc::new(NoopScreenCaptureService),
            interaction: std::sync::Arc::new(HeadlessInteractionDelegate),
            external: None,
            cancel: CancellationToken::new(),
        }
    }

    /// A silent mono WAV `secs` long, at 100 samples a second.
    fn wav(secs: usize) -> Vec<u8> {
        crate::wav::wav_from_pcm16(&vec![0; secs * 200], 100)
    }

    #[tokio::test]
    async fn a_wav_or_mp3_is_sent_as_it_is() {
        // An ffmpeg that isn't there: it must not be looked for.
        let none = crate::video::binaries::BinaryOverrides {
            ffmpeg: "/nonexistent/ffmpeg".into(),
            ..Default::default()
        };
        let (name, bytes) = sendable("a.wav".into(), wav(1), &none).await.unwrap();
        assert_eq!((name.as_str(), bytes), ("a.wav", wav(1)));
        let mp3 = b"ID3\x04\0\0".to_vec();
        let (name, bytes) = sendable("b.mp3".into(), mp3.clone(), &none).await.unwrap();
        assert_eq!((name.as_str(), bytes), ("b.mp3", mp3));
    }

    /// Needs an ffmpeg on PATH; skipped where there is none.
    #[tokio::test]
    async fn a_flac_is_sent_as_a_wav() {
        use crate::video::binaries::{self, BinaryOverrides};
        let Some(ffmpeg) = binaries::resolve(&BinaryOverrides::default()).await.ffmpeg else {
            return;
        };
        let made = tokio::process::Command::new(&ffmpeg.path)
            .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
            .args([
                "sine=frequency=440:duration=1",
                "-c:a",
                "flac",
                "-f",
                "flac",
                "pipe:1",
            ])
            .output()
            .await
            .unwrap();
        assert!(made.status.success() && made.stdout.starts_with(b"fLaC"));
        let (name, bytes) = sendable("song.flac".into(), made.stdout, &BinaryOverrides::default())
            .await
            .unwrap();
        assert_eq!(name, "song.wav");
        assert!(crate::ace::ace_decodes(&bytes));
    }

    #[test]
    fn a_cached_song_is_named_by_its_first_bytes() {
        assert_eq!(cached_song_name(b"RIFF...."), "source.wav");
        assert_eq!(cached_song_name(b"fLaC...."), "source.flac");
        assert_eq!(cached_song_name(b"OggS...."), "source.ogg");
        assert_eq!(cached_song_name(b"ID3\x04"), "source.mp3");
        assert_eq!(cached_song_name(b""), "source.mp3");
    }

    #[tokio::test]
    async fn a_score_is_read_from_an_abc_file_or_kept_with_a_song() {
        let db = InstanceDb::open_in_memory();
        let cache = crate::test_util::temp_dir("music_source_score");
        let work = crate::test_util::temp_dir("music_source_score_work");
        std::fs::write(work.join("tune.abc"), "X:1\nK:C\nCDEF|").unwrap();
        std::fs::write(work.join("blank.abc"), "  ").unwrap();
        let user = db.user();
        let with =
            crate::audio_cache::store::store_bytes(&user, &cache, &wav(4), "audio/wav", None, None)
                .unwrap()
                .hash;
        user.set_audio_score(&with, "X:2\nK:G\nGABc|").unwrap();
        let without =
            crate::audio_cache::store::store_bytes(&user, &cache, &wav(2), "audio/wav", None, None)
                .unwrap()
                .hash;
        let mut c = ctx(Some(&work), vec![]);
        c.user_db = Some(user);

        let file = resolve_score("tune.abc", &c, &db, &cache).await.unwrap();
        assert_eq!(
            (file.text.as_str(), file.seconds),
            ("X:1\nK:C\nCDEF|", None)
        );
        assert_eq!(
            resolve_score("blank.abc", &c, &db, &cache)
                .await
                .unwrap_err(),
            "blank.abc is empty."
        );
        let song = format!("haruspex-audio://localhost/{with}");
        let kept = resolve_score(&song, &c, &db, &cache).await.unwrap();
        assert_eq!(
            (kept.text.as_str(), kept.seconds),
            ("X:2\nK:G\nGABc|", Some(4.0))
        );
        let plain = format!("haruspex-audio://localhost/{without}");
        assert!(resolve_score(&plain, &c, &db, &cache)
            .await
            .unwrap_err()
            .starts_with("That song has no score"));
        assert!(resolve_score("song.mp3", &c, &db, &cache)
            .await
            .unwrap_err()
            .starts_with("score must be an .abc file"));
    }

    #[tokio::test]
    async fn an_attached_song_is_read_from_the_cache_by_its_number() {
        let db = InstanceDb::open_in_memory();
        let cache = crate::test_util::temp_dir("music_source_attached");
        let store = |bytes: &[u8]| {
            crate::audio_cache::store::store_bytes(
                &db.user(),
                &cache,
                bytes,
                "audio/wav",
                None,
                None,
            )
            .unwrap()
            .hash
        };
        let (one, two) = (store(&wav(3)), store(&wav(5)));
        let mut c = ctx(None, vec![one.clone(), two]);
        c.user_db = Some(db.user());
        let song = resolve_song("attached", "style_reference", &c, &db, &cache)
            .await
            .unwrap();
        assert_eq!(song.name, "source.wav");
        assert_eq!(song.seconds, 3.0);
        let second = resolve_song(" Attached:2 ", "style_reference", &c, &db, &cache)
            .await
            .unwrap();
        assert_eq!(second.seconds, 5.0);
        let by_url = format!("haruspex-audio://localhost/{one}");
        let song = resolve_song(&by_url, "source", &c, &db, &cache)
            .await
            .unwrap();
        assert_eq!(
            (song.seconds, song.part("ref_audio").field.as_str()),
            (3.0, "ref_audio")
        );

        let wrong = |raw: &str, c: &ToolExecContext| {
            read_song(raw, "style_reference", c, &db.user(), &cache).unwrap_err()
        };
        assert_eq!(
            wrong("attached:3", &c),
            "style_reference: there are 2 attached audio files; use attached:1 to attached:2."
        );
        let single = ctx(None, vec![one]);
        assert_eq!(
            wrong("attached:2", &single),
            "style_reference: there is one attached audio file; use \"attached\"."
        );
        assert_eq!(
            wrong("attached", &ctx(None, Vec::new())),
            "style_reference: the user hasn't attached an audio file."
        );
        let gone = format!("http://haruspex-audio.localhost/{}", "c".repeat(64));
        assert_eq!(
            wrong(&gone, &c),
            "style_reference is no longer in the audio cache; make the song again or give a file."
        );
    }

    #[tokio::test]
    async fn a_file_is_read_from_the_working_folder() {
        let db = InstanceDb::open_in_memory();
        let cache = crate::test_util::temp_dir("music_source_file");
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("songs")).unwrap();
        std::fs::write(dir.path().join("songs/Mine.WAV"), wav(4)).unwrap();
        std::fs::write(dir.path().join("long.wav"), wav(601)).unwrap();
        let mut c = ctx(Some(dir.path()), Vec::new());
        c.user_db = Some(db.user());
        let song = resolve_song("songs/Mine.WAV", "source", &c, &db, &cache)
            .await
            .unwrap();
        assert_eq!((song.name.as_str(), song.seconds), ("Mine.WAV", 4.0));

        let wrong = |raw: &'static str, mut c: ToolExecContext| {
            let (db, cache) = (&db, &cache);
            c.user_db = Some(db.user());
            async move {
                resolve_song(raw, "source", &c, db, cache)
                    .await
                    .unwrap_err()
            }
        };
        assert_eq!(
            wrong("long.wav", ctx(Some(dir.path()), Vec::new())).await,
            "source is 601 s long; songs up to 600 s can be worked on."
        );
        assert_eq!(
            wrong("song.m4a", ctx(Some(dir.path()), Vec::new())).await,
            "source must be an .mp3, .wav, .flac or .ogg file. For audio the user attached, pass \"attached\"."
        );
        assert_eq!(
            wrong("song.mp3", ctx(None, Vec::new())).await,
            "source is a path, but there is no working folder. In Chat, the user picks one with the folder button."
        );
        assert_eq!(
            wrong("https://example.com/a.mp3", ctx(Some(dir.path()), Vec::new())).await,
            "source must be \"attached\", a haruspex-audio:// URL from this conversation, or a file in the working folder."
        );
        assert_eq!(wrong("  ", ctx(None, Vec::new())).await, "source is empty.");
        assert!(wrong("gone.mp3", ctx(Some(dir.path()), Vec::new()))
            .await
            .starts_with("Could not read gone.mp3: "));
        assert!(wrong("../out.mp3", ctx(Some(dir.path()), Vec::new()))
            .await
            .starts_with("Could not read ../out.mp3: "));
    }

    #[test]
    fn a_windows_drive_is_a_path_and_a_scheme_is_not() {
        assert!(!has_scheme(r"C:\music\a.mp3"));
        assert!(!has_scheme("c:/music/a.mp3"));
        assert!(!has_scheme("songs/a.mp3"));
        assert!(has_scheme("file:///a.mp3"));
        assert!(has_scheme("data:audio/mpeg;base64,AA"));
    }

    #[test]
    fn a_song_that_cannot_be_measured_is_refused() {
        assert_eq!(
            checked_seconds(None, "source").unwrap_err(),
            "source could not be read as audio."
        );
        assert_eq!(checked_seconds(Some(600.0), "source"), Ok(600.0));
    }
}
