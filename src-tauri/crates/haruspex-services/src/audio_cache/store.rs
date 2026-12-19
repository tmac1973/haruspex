//! Tauri commands over the audio cache.
//!
//! Generated audio arrives by URL (a finished job on the server that made
//! it), so the store command downloads it here and streams it to disk: a
//! 40 MB WAV never crosses IPC as a number array.

use super::MAX_AUDIO_BYTES;
use super::{commit_file, link_best_effort, normalize_mime, StoreMeta};
use crate::blob_cache::{self, hash_bytes, is_valid_hash};
use crate::db::{AudioRow, UserDb};
use crate::http_util::{stream_to_file, DownloadError};
use log::debug;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// How long one download may take, start to finish.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// What a store returns: enough to build the player.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct StoredAudio {
    pub hash: String,
    pub mime: String,
    #[ts(type = "number")]
    pub bytes: u64,
}

/// [`audio_store_url`], with the cache it stores in passed in, so a caller
/// in Rust can be tested.
#[allow(clippy::too_many_arguments)]
pub async fn store_url_in(
    db: &UserDb,
    dir: &Path,
    url: &str,
    api_key: &str,
    mime_hint: Option<&str>,
    title: Option<String>,
    conversation_id: Option<&str>,
    code_session_id: Option<&str>,
) -> Result<StoredAudio, String> {
    let fetched = download(crate::http_util::lan_client(), url, api_key, dir).await?;
    store_download(
        db,
        dir,
        fetched,
        mime_hint,
        title,
        conversation_id,
        code_session_id,
    )
}

/// The most a kept score may be. ACE Music's request takes 64,000 bytes for
/// the score, lyrics and caption together, so a real one is far smaller.
pub const MAX_SCORE_BYTES: usize = 256 * 1024;

/// Fetch the ABC score at `url` (a toolchest job's `score_url`) and keep it
/// with the song `hash`, so a later cover can follow its tune. A score that
/// can't be fetched is logged and skipped: the song is kept either way.
pub async fn keep_score(db: &UserDb, hash: &str, url: &str, api_key: &str) {
    let fetched = async {
        let mut req = crate::http_util::lan_client()
            .get(url)
            .timeout(std::time::Duration::from_secs(30));
        if !api_key.trim().is_empty() {
            req = req.bearer_auth(api_key.trim());
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("status {}", resp.status()));
        }
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
        if bytes.len() > MAX_SCORE_BYTES {
            return Err(format!("{} bytes is too large", bytes.len()));
        }
        String::from_utf8(bytes.to_vec()).map_err(|_| "not text".to_string())
    }
    .await;
    match fetched {
        Ok(score) => {
            if let Err(e) = db.set_audio_score(hash, &score) {
                log::warn!("{e}");
            }
        }
        Err(e) => log::warn!("[audio] could not keep the song's score: {e}"),
    }
}

/// A finished download sitting in a temp file in the cache directory.
pub struct Downloaded {
    temp: PathBuf,
    hash: String,
    bytes: u64,
    content_type: Option<String>,
}

/// Stream `url` into a temp file in `dir`, then hash it. Refuses an empty
/// body or one over [`MAX_AUDIO_BYTES`], leaving nothing on disk.
pub async fn download(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    dir: &Path,
) -> Result<Downloaded, String> {
    let mut req = client.get(url).timeout(DOWNLOAD_TIMEOUT);
    if !api_key.trim().is_empty() {
        req = req.bearer_auth(api_key.trim());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Could not download the audio: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!(
            "The server refused the audio download ({}).",
            resp.status()
        ));
    }
    if resp.content_length().is_some_and(|n| n > MAX_AUDIO_BYTES) {
        return Err(too_large());
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let temp = dir.join(temp_name());
    // A failed stream has already removed the temp file.
    let bytes = stream_to_file(resp, &temp, Some(MAX_AUDIO_BYTES), |_| async { true })
        .await
        .map_err(|e| match e {
            DownloadError::TooLarge(_) => too_large(),
            DownloadError::Read(e) => format!("The audio download broke off: {}", e),
            DownloadError::Create(e) | DownloadError::Write(e) => {
                format!("Failed to write audio: {}", e)
            }
            DownloadError::Stopped => "The audio download was stopped.".to_string(),
        })?;
    let result = async {
        if bytes == 0 {
            return Err("The server sent no audio.".to_string());
        }
        let hash = crate::hash_util::sha256_file(&temp, |_| {})
            .await
            .map_err(|e| format!("Failed to read the audio: {}", e))?;
        Ok((hash, bytes))
    }
    .await;
    match result {
        Ok((hash, bytes)) => {
            let fetched = Downloaded {
                temp,
                hash,
                bytes,
                content_type,
            };
            match multipart_boundary(fetched.content_type.as_deref()) {
                Some(boundary) => keep_audio_part(fetched, &boundary, dir),
                None => Ok(fetched),
            }
        }
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            Err(e)
        }
    }
}

/// The boundary of a `multipart/*` type, which ace-server's `/synth` result
/// is: the song, then its latent.
fn multipart_boundary(content_type: Option<&str>) -> Option<String> {
    let ct = content_type?;
    let (kind, params) = ct.split_once(';')?;
    if !kind.trim().to_ascii_lowercase().starts_with("multipart/") {
        return None;
    }
    params.split(';').find_map(|p| {
        let (k, v) = p.split_once('=')?;
        let v = v.trim().trim_matches('"');
        (k.trim().eq_ignore_ascii_case("boundary") && !v.is_empty()).then(|| v.to_string())
    })
}

/// The first `audio/*` part of a multipart body, and its type.
fn first_audio_part<'a>(body: &'a [u8], boundary: &str) -> Option<(&'a [u8], String)> {
    let delim = format!("--{boundary}").into_bytes();
    let find = |from: usize| {
        body.get(from..)?
            .windows(delim.len())
            .position(|w| w == delim.as_slice())
            .map(|i| from + i)
    };
    let mut at = find(0)?;
    while let Some(next) = find(at + delim.len()) {
        let part = &body[at + delim.len()..next];
        let part = part.strip_prefix(b"\r\n").unwrap_or(part);
        let part = part.strip_suffix(b"\r\n").unwrap_or(part);
        if let Some(split) = part.windows(4).position(|w| w == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&part[..split]);
            let kind = headers.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("content-type")
                    .then(|| v.trim().to_string())
            });
            if let Some(kind) = kind.filter(|k| k.to_ascii_lowercase().starts_with("audio/")) {
                return Some((&part[split + 4..], kind));
            }
        }
        at = next;
    }
    None
}

/// Swap a multipart download for its audio part, in a temp file of its own.
fn keep_audio_part(fetched: Downloaded, boundary: &str, dir: &Path) -> Result<Downloaded, String> {
    let read = std::fs::read(&fetched.temp);
    let _ = std::fs::remove_file(&fetched.temp);
    let body = read.map_err(|e| format!("Failed to read the audio: {}", e))?;
    let Some((audio, kind)) = first_audio_part(&body, boundary).filter(|(a, _)| !a.is_empty())
    else {
        return Err("The server's answer holds no audio.".to_string());
    };
    let temp = dir.join(temp_name());
    if let Err(e) = std::fs::write(&temp, audio) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("Failed to write audio: {}", e));
    }
    Ok(Downloaded {
        temp,
        hash: hash_bytes(audio),
        bytes: audio.len() as u64,
        content_type: Some(kind),
    })
}

/// Commit a download to the cache: check its type, then move, insert, link.
pub fn store_download(
    db: &UserDb,
    dir: &Path,
    fetched: Downloaded,
    mime_hint: Option<&str>,
    title: Option<String>,
    conversation_id: Option<&str>,
    code_session_id: Option<&str>,
) -> Result<StoredAudio, String> {
    let mime = fetched
        .content_type
        .as_deref()
        .and_then(normalize_mime)
        .or_else(|| mime_hint.and_then(normalize_mime));
    let Some(mime) = mime else {
        let _ = std::fs::remove_file(&fetched.temp);
        return Err(format!(
            "The server sent {}, not audio this cache stores (mp3, wav, ogg, flac).",
            fetched.content_type.as_deref().unwrap_or("no content type")
        ));
    };
    let meta = StoreMeta {
        mime,
        title,
        duration_ms: None,
        conversation_id,
        code_session_id,
    };
    commit_file(db, dir, &fetched.temp, &fetched.hash, fetched.bytes, &meta)?;
    debug!("stored audio {}", fetched.hash);
    Ok(StoredAudio {
        hash: fetched.hash,
        mime: mime.to_string(),
        bytes: fetched.bytes,
    })
}

fn too_large() -> String {
    format!(
        "The audio is over the {} MB cache limit.",
        MAX_AUDIO_BYTES / (1024 * 1024)
    )
}

/// A temp file name no other download in this process is using.
pub fn temp_name() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!(
        "dl-{}-{}.part",
        crate::time_util::now_ms(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// Commit a file written in the cache directory (`temp_name`), such as
/// speech made here: hash it, then move, insert and link it.
#[allow(clippy::too_many_arguments)]
pub async fn store_file(
    db: &UserDb,
    dir: &Path,
    temp: &Path,
    mime: &'static str,
    title: Option<String>,
    duration_ms: Option<i64>,
    conversation_id: Option<&str>,
    code_session_id: Option<&str>,
) -> Result<StoredAudio, String> {
    let read = async {
        let bytes = std::fs::metadata(temp).map_err(|e| e.to_string())?.len();
        let hash = crate::hash_util::sha256_file(temp, |_| {})
            .await
            .map_err(|e| e.to_string())?;
        Ok::<_, String>((hash, bytes))
    };
    let (hash, bytes) = match read.await {
        Ok(got) => got,
        Err(e) => {
            let _ = std::fs::remove_file(temp);
            return Err(format!("Failed to read the audio: {}", e));
        }
    };
    let meta = StoreMeta {
        mime,
        title,
        duration_ms,
        conversation_id,
        code_session_id,
    };
    commit_file(db, dir, temp, &hash, bytes, &meta)?;
    Ok(StoredAudio {
        hash,
        mime: mime.to_string(),
        bytes,
    })
}

/// A percent-encoded `x-title`, decoded; none when it is empty or not UTF-8.
pub fn decode_title(raw: &str) -> Option<String> {
    let title = urlencoding::decode(raw).ok()?.trim().to_string();
    (!title.is_empty()).then_some(title)
}

pub fn store_bytes(
    db: &UserDb,
    dir: &Path,
    bytes: &[u8],
    mime: &str,
    conversation_id: Option<&str>,
    code_session_id: Option<&str>,
) -> Result<StoredAudio, String> {
    store_bytes_titled(db, dir, bytes, mime, None, conversation_id, code_session_id)
}

/// [`store_bytes`], with a title for the player and a saved file.
pub fn store_bytes_titled(
    db: &UserDb,
    dir: &Path,
    bytes: &[u8],
    mime: &str,
    title: Option<String>,
    conversation_id: Option<&str>,
    code_session_id: Option<&str>,
) -> Result<StoredAudio, String> {
    let Some(mime) = normalize_mime(mime) else {
        return Err(format!(
            "{mime} is not audio this cache stores (mp3, wav, ogg, flac)."
        ));
    };
    if bytes.is_empty() {
        return Err("The song is empty.".into());
    }
    if bytes.len() as u64 > MAX_AUDIO_BYTES {
        return Err(too_large());
    }
    let temp = dir.join(temp_name());
    if let Err(e) = std::fs::write(&temp, bytes) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("Failed to write audio: {}", e));
    }
    let hash = hash_bytes(bytes);
    let meta = StoreMeta {
        mime,
        title,
        duration_ms: None,
        conversation_id,
        code_session_id,
    };
    commit_file(db, dir, &temp, &hash, bytes.len() as u64, &meta)?;
    Ok(StoredAudio {
        hash,
        mime: mime.to_string(),
        bytes: bytes.len() as u64,
    })
}

/// The audio type a dropped file's extension names, or None.
pub fn dropped_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "flac" => Some("audio/flac"),
        "ogg" => Some("audio/ogg"),
        _ => None,
    }
}

pub fn store_dropped(
    db: &UserDb,
    dir: &Path,
    path: &Path,
    conversation_id: Option<&str>,
    code_session_id: Option<&str>,
) -> Result<StoredAudio, String> {
    let Some(mime) = dropped_mime(path) else {
        return Err(
            "Only .mp3, .wav, .flac, .ogg, .wma, .m4a, .aac and .opus files can be attached."
                .into(),
        );
    };
    let len = std::fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .ok_or("The dropped file could not be found.")?
        .len();
    if len > MAX_AUDIO_BYTES {
        return Err(too_large());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read the file: {e}"))?;
    store_bytes(db, dir, &bytes, mime, conversation_id, code_session_id)
}

/// The audio a chat's or Code session's messages show by hash, linked to it
/// so the sweep keeps it. Unknown and malformed hashes are skipped.
pub async fn audio_rehydrate(
    db: &UserDb,
    hashes: Vec<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
) -> Result<Vec<AudioRow>, String> {
    rehydrate(
        db,
        &hashes,
        conversation_id.as_deref(),
        code_session_id.as_deref(),
    )
}

pub fn rehydrate(
    db: &UserDb,
    hashes: &[String],
    conversation_id: Option<&str>,
    code_session_id: Option<&str>,
) -> Result<Vec<AudioRow>, String> {
    let mut rows = Vec::new();
    for hash in hashes.iter().filter(|h| is_valid_hash(h)) {
        if let Some(row) = db.audio_by_hash(hash)? {
            link_best_effort(db, conversation_id, code_session_id, hash);
            rows.push(row);
        }
    }
    Ok(rows)
}

pub fn read_bytes(db: &UserDb, dir: &Path, hash: &str) -> Result<Vec<u8>, String> {
    let path = cached_path(db, dir, hash)?;
    let len = std::fs::metadata(&path)
        .map_err(|_| "Audio not found".to_string())?
        .len();
    if len > MAX_AUDIO_BYTES {
        return Err(too_large());
    }
    std::fs::read(&path).map_err(|e| format!("Could not read the audio: {e}"))
}

pub fn save_in_folder(db: &UserDb, dir: &Path, hash: &str, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not make {}: {e}", parent.display()))?;
    }
    blob_cache::save_as(&cached_path(db, dir, hash)?, to, "file")
}

pub fn save_as(db: &UserDb, dir: &Path, hash: &str, to: &Path) -> Result<(), String> {
    blob_cache::save_as(&cached_path(db, dir, hash)?, to, "song")
}

pub fn cached_path(db: &UserDb, dir: &Path, hash: &str) -> Result<PathBuf, String> {
    blob_cache::find(dir, hash, |h| Ok(db.audio_by_hash(h)?.is_some()))?
        .ok_or_else(|| "Audio not found".to_string())
}

/// Bytes the cache holds, linked or not.
pub async fn audio_cache_size(db: &UserDb) -> Result<i64, String> {
    db.audio_total_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_cache::sweep_orphans;
    use crate::db::AudioCredit;
    use crate::test_util::temp_dir;
    use axum::http::header::CONTENT_TYPE;
    use axum::routing::get;

    /// A server with `/song` (a small mp3), `/page` (HTML), `/big` (over the
    /// limit, with no length up front), `/empty` and `/secret` (needs a key).
    async fn serve() -> String {
        let app = axum::Router::new()
            .route(
                "/song",
                get(|| async { ([(CONTENT_TYPE, "audio/mpeg")], vec![7u8; 1024]) }),
            )
            .route(
                "/page",
                get(|| async { ([(CONTENT_TYPE, "text/html")], "<html>") }),
            )
            .route(
                "/big",
                get(|| async {
                    let chunk = vec![0u8; 1024 * 1024];
                    let chunks = (0..60).map(move |_| Ok::<_, std::io::Error>(chunk.clone()));
                    (
                        [(CONTENT_TYPE, "audio/wav")],
                        axum::body::Body::from_stream(futures_util::stream::iter(chunks)),
                    )
                }),
            )
            .route(
                "/synth",
                get(|| async {
                    let mut body = b"--b\r\nContent-Type: audio/mpeg\r\n\r\n".to_vec();
                    body.extend([7u8; 1024]);
                    body.extend(b"\r\n--b\r\nContent-Type: application/octet-stream\r\n");
                    body.extend(b"Content-Disposition: form-data; name=\"latent\"\r\n\r\n");
                    body.extend([9u8; 64]);
                    body.extend(b"\r\n--b--\r\n");
                    ([(CONTENT_TYPE, "multipart/mixed; boundary=b")], body)
                }),
            )
            .route(
                "/latent-only",
                get(|| async {
                    (
                        [(CONTENT_TYPE, "multipart/mixed; boundary=b")],
                        b"--b\r\nContent-Type: application/octet-stream\r\n\r\nxx\r\n--b--\r\n"
                            .to_vec(),
                    )
                }),
            )
            .route(
                "/empty",
                get(|| async { ([(CONTENT_TYPE, "audio/mpeg")], Vec::<u8>::new()) }),
            )
            .route(
                "/secret",
                get(|headers: axum::http::HeaderMap| async move {
                    if headers.get("authorization").and_then(|v| v.to_str().ok())
                        == Some("Bearer k")
                    {
                        Ok(([(CONTENT_TYPE, "audio/wav")], vec![1u8; 10]))
                    } else {
                        Err(axum::http::StatusCode::UNAUTHORIZED)
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn setup(name: &str) -> (UserDb, crate::test_util::TestDir) {
        let db = UserDb::open_in_memory();
        db.create_conversation("chat-1", "Chat").unwrap();
        (db, temp_dir(name))
    }

    fn files(dir: &Path) -> usize {
        std::fs::read_dir(dir).unwrap().count()
    }

    #[tokio::test]
    async fn a_song_is_downloaded_stored_and_linked() {
        let base = serve().await;
        let (db, dir) = setup("audio-dl");
        let client = reqwest::Client::new();
        let got = download(&client, &format!("{base}/song"), "", &dir)
            .await
            .unwrap();
        let stored = store_download(
            &db,
            &dir,
            got,
            None,
            Some("Rain".into()),
            Some("chat-1"),
            None,
        )
        .unwrap();
        assert_eq!(stored.mime, "audio/mpeg");
        assert_eq!(stored.bytes, 1024);
        let row = db.audio_by_hash(&stored.hash).unwrap().unwrap();
        assert_eq!(row.title.as_deref(), Some("Rain"));
        assert_eq!(files(&dir), 1, "only the cached file, no .part");
    }

    #[tokio::test]
    async fn a_multipart_answer_keeps_only_its_audio_part() {
        let base = serve().await;
        let (db, dir) = setup("audio-dl-multipart");
        let client = reqwest::Client::new();
        let got = download(&client, &format!("{base}/synth"), "", &dir)
            .await
            .unwrap();
        let stored = store_download(&db, &dir, got, None, None, None, None).unwrap();
        assert_eq!(stored.mime, "audio/mpeg");
        assert_eq!(
            read_bytes(&db, &dir, &stored.hash).unwrap(),
            vec![7u8; 1024]
        );
        assert_eq!(files(&dir), 1, "only the cached file, no .part");

        let none = download(&client, &format!("{base}/latent-only"), "", &dir).await;
        assert!(none.err().unwrap().contains("no audio"));
        assert_eq!(files(&dir), 1);
    }

    #[test]
    fn the_boundary_is_read_from_a_multipart_type_only() {
        assert_eq!(
            multipart_boundary(Some("multipart/mixed; boundary=\"x y\"")).as_deref(),
            Some("x y")
        );
        assert_eq!(multipart_boundary(Some("audio/mpeg")), None);
        assert_eq!(multipart_boundary(Some("audio/mpeg; boundary=x")), None);
        assert_eq!(multipart_boundary(None), None);
    }

    #[tokio::test]
    async fn too_large_or_empty_bodies_leave_nothing_behind() {
        let base = serve().await;
        let (_db, dir) = setup("audio-dl-big");
        let client = reqwest::Client::new();
        let big = download(&client, &format!("{base}/big"), "", &dir).await;
        assert!(big.err().unwrap().contains("50 MB"));
        let empty = download(&client, &format!("{base}/empty"), "", &dir).await;
        assert!(empty.is_err());
        assert_eq!(files(&dir), 0);
    }

    #[tokio::test]
    async fn a_body_that_is_not_audio_is_refused() {
        let base = serve().await;
        let (db, dir) = setup("audio-dl-html");
        let client = reqwest::Client::new();
        let got = download(&client, &format!("{base}/page"), "", &dir)
            .await
            .unwrap();
        let err = store_download(&db, &dir, got, None, None, None, None).unwrap_err();
        assert!(err.contains("text/html"), "{err}");
        assert_eq!(files(&dir), 0);
    }

    #[tokio::test]
    async fn the_key_goes_as_a_bearer_token() {
        let base = serve().await;
        let (_db, dir) = setup("audio-dl-key");
        let client = reqwest::Client::new();
        assert!(download(&client, &format!("{base}/secret"), "", &dir)
            .await
            .is_err());
        assert!(download(&client, &format!("{base}/secret"), "k", &dir)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn stored_bytes_read_back_and_unknown_hashes_do_not() {
        let base = serve().await;
        let (db, dir) = setup("audio-read");
        let client = reqwest::Client::new();
        let got = download(&client, &format!("{base}/song"), "", &dir)
            .await
            .unwrap();
        let stored = store_download(&db, &dir, got, None, None, None, None).unwrap();
        assert_eq!(
            read_bytes(&db, &dir, &stored.hash).unwrap(),
            vec![7u8; 1024]
        );
        assert_eq!(
            read_bytes(&db, &dir, &"f".repeat(64)).unwrap_err(),
            "Audio not found"
        );
        assert_eq!(
            read_bytes(&db, &dir, "../x").unwrap_err(),
            "Audio not found"
        );
    }

    #[tokio::test]
    async fn save_as_copies_a_cached_song_and_nothing_else() {
        let base = serve().await;
        let (db, dir) = setup("audio-save-as");
        let client = reqwest::Client::new();
        let got = download(&client, &format!("{base}/song"), "", &dir)
            .await
            .unwrap();
        let stored = store_download(&db, &dir, got, None, None, None, None).unwrap();
        let out = temp_dir("audio-save-as-out");
        let to = out.join("song.mp3");
        save_as(&db, &dir, &stored.hash, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), vec![7u8; 1024]);
        assert_eq!(
            save_as(&db, &dir, &"f".repeat(64), &out.join("x.mp3")).unwrap_err(),
            "Audio not found"
        );
        assert_eq!(
            save_as(&db, &dir, "../x", &out.join("y.mp3")).unwrap_err(),
            "Audio not found"
        );
    }

    #[tokio::test]
    async fn save_in_folder_makes_the_folder_and_replaces_a_file() {
        let base = serve().await;
        let (db, dir) = setup("audio-save-in-folder");
        let client = reqwest::Client::new();
        let got = download(&client, &format!("{base}/song"), "", &dir)
            .await
            .unwrap();
        let stored = store_download(&db, &dir, got, None, None, None, None).unwrap();
        let out = temp_dir("audio-save-in-folder-out");
        let to = out.join("ep1/generated/snow-01.webm");
        save_in_folder(&db, &dir, &stored.hash, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), vec![7u8; 1024]);
        std::fs::write(&to, b"old").unwrap();
        save_in_folder(&db, &dir, &stored.hash, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap().len(), 1024);
    }

    #[test]
    fn bytes_are_stored_linked_and_checked() {
        let (db, dir) = setup("audio-bytes");
        let stored =
            store_bytes(&db, &dir, &[7u8; 512], "audio/mp3", Some("chat-1"), None).unwrap();
        assert_eq!(stored.mime, "audio/mpeg");
        assert_eq!(read_bytes(&db, &dir, &stored.hash).unwrap(), vec![7u8; 512]);
        let later = crate::time_util::now_ms() + 2 * super::super::UNLINKED_GRACE_MS;
        sweep_orphans(&db, &dir, later).unwrap();
        assert!(
            db.audio_by_hash(&stored.hash).unwrap().is_some(),
            "linked to the chat"
        );
        assert!(store_bytes(&db, &dir, &[1u8; 8], "text/html", None, None).is_err());
        assert!(store_bytes(&db, &dir, &[], "audio/wav", None, None).is_err());
    }

    #[test]
    fn a_song_keeps_its_credit_and_others_have_none() {
        let (db, dir) = setup("audio-credit");
        let stored = store_bytes(&db, &dir, &[5u8; 64], "audio/wav", Some("chat-1"), None).unwrap();
        assert_eq!(db.audio_credit(&stored.hash).unwrap(), None);
        let credit = AudioCredit {
            text: "ACE Music".into(),
            url: "https://acemusic.ai".into(),
        };
        db.set_audio_credit(&stored.hash, &credit).unwrap();
        assert_eq!(db.audio_credit(&stored.hash).unwrap(), Some(credit));
        // Only an https link is kept.
        let other = store_bytes(&db, &dir, &[6u8; 64], "audio/wav", None, None).unwrap();
        let plain = AudioCredit {
            text: "x".into(),
            url: "javascript:alert(1)".into(),
        };
        db.set_audio_credit(&other.hash, &plain).unwrap();
        assert_eq!(db.audio_credit(&other.hash).unwrap(), None);
        assert_eq!(db.audio_credit("no-such-song").unwrap(), None);
    }

    #[test]
    fn a_song_keeps_its_score_and_others_have_none() {
        let (db, dir) = setup("audio-score");
        let stored = store_bytes(&db, &dir, &[8u8; 64], "audio/wav", Some("chat-1"), None).unwrap();
        assert_eq!(db.audio_score(&stored.hash).unwrap(), None);
        db.set_audio_score(&stored.hash, "   ").unwrap();
        assert_eq!(db.audio_score(&stored.hash).unwrap(), None);
        db.set_audio_score(&stored.hash, "X:1\nK:C\nCDEF|").unwrap();
        assert_eq!(
            db.audio_score(&stored.hash).unwrap().as_deref(),
            Some("X:1\nK:C\nCDEF|")
        );
        assert_eq!(db.audio_score("no-such-song").unwrap(), None);
    }

    #[test]
    fn titled_bytes_keep_their_title() {
        let (db, dir) = setup("audio-bytes-titled");
        let title = decode_title("Lighthouse%20at%20dusk%20%E2%80%94%20take%202");
        assert_eq!(title.as_deref(), Some("Lighthouse at dusk — take 2"));
        let stored = store_bytes_titled(
            &db,
            &dir,
            &[3u8; 64],
            "video/mp4",
            title,
            Some("chat-1"),
            None,
        )
        .unwrap();
        assert_eq!(stored.mime, "video/mp4");
        let row = db.audio_by_hash(&stored.hash).unwrap().unwrap();
        assert_eq!(row.title.as_deref(), Some("Lighthouse at dusk — take 2"));
        assert_eq!(decode_title("%20"), None);
    }

    #[test]
    fn a_dropped_file_is_stored_by_its_extension() {
        let (db, dir) = setup("audio-dropped");
        let src = temp_dir("audio-dropped-src");
        let song = src.join("Song.MP3");
        std::fs::write(&song, [5u8; 256]).unwrap();
        let stored = store_dropped(&db, &dir, &song, Some("chat-1"), None).unwrap();
        assert_eq!(stored.mime, "audio/mpeg");
        assert_eq!(read_bytes(&db, &dir, &stored.hash).unwrap(), vec![5u8; 256]);

        let flac = src.join("take.flac");
        std::fs::write(&flac, [6u8; 16]).unwrap();
        assert_eq!(
            store_dropped(&db, &dir, &flac, None, None).unwrap().mime,
            "audio/flac"
        );

        let text = src.join("notes.txt");
        std::fs::write(&text, b"hi").unwrap();
        assert!(store_dropped(&db, &dir, &text, None, None).is_err());
        assert!(store_dropped(&db, &dir, &src.join("gone.wav"), None, None).is_err());
        let folder = src.join("album.wav");
        std::fs::create_dir(&folder).unwrap();
        assert!(store_dropped(&db, &dir, &folder, None, None).is_err());
    }

    #[tokio::test]
    async fn rehydrating_links_what_exists_and_skips_the_rest() {
        let base = serve().await;
        let (db, dir) = setup("audio-rehydrate");
        let client = reqwest::Client::new();
        let got = download(&client, &format!("{base}/song"), "", &dir)
            .await
            .unwrap();
        let stored = store_download(&db, &dir, got, None, None, None, None).unwrap();
        let rows = rehydrate(
            &db,
            &[stored.hash.clone(), "f".repeat(64), "../x".into()],
            Some("chat-1"),
            None,
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        let later = crate::time_util::now_ms() + 2 * super::super::UNLINKED_GRACE_MS;
        sweep_orphans(&db, &dir, later).unwrap();
        assert!(
            db.audio_by_hash(&stored.hash).unwrap().is_some(),
            "linked by the rehydrate"
        );
    }
}
