//! On-disk cache for images the model puts in its answers.
//!
//! Images are fetched by Rust rather than by the webview, cached
//! content-addressed under `<app_data_dir>/images/`, and served back over the
//! `haruspex-img://` scheme. Three things fall out of that which a direct
//! `<img src="https://…">` cannot give:
//!
//!   - The user's HTTP proxy applies, because the fetch goes through
//!     `proxy::build_fetch_client` like every other egress in the app.
//!   - Re-opening an old conversation re-reads the disk instead of re-pinging
//!     third-party hosts, so a stored chat is not a beacon.
//!   - The bytes and their licence stay on disk, which is what a later
//!     document-embedding feature needs and cannot reconstruct from a URL.
//!
//! Layout: `db/images.rs` owns the SQL, `fetch.rs` the network and its safety
//! gates, `license.rs` the licence-to-`embeddable` mapping, `load_in` the
//! lookup every server of the bytes shares, and this file the files on disk.
//! The app's `image_cache` adds the `haruspex-img:` scheme and the commands.

pub mod fetch;
pub mod license;
pub mod store;

use crate::blob_cache;
use crate::db::{Database, ImageRow};
use axum::http::StatusCode;
use log::{debug, warn};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub use crate::blob_cache::{hash_bytes, is_valid_hash};

/// One image the caller wants resolved, carrying whatever provenance the tool
/// that surfaced it already knew.
///
/// `image_search` fills all of it. An `og:image` fills only `url` and a
/// `source` of `page_og`, and the licence rules then force that image to
/// display-only regardless of what any other field claims.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct ImageRequest {
    pub url: String,
    pub source: String,
    pub license: Option<String>,
    pub license_version: Option<String>,
    pub attribution: Option<String>,
    pub description_url: Option<String>,
}

/// Per-image ceiling, 5 MB. Comfortably above a full-resolution Commons
/// photograph and far below anything pathological. Tighter than
/// `fs_download_url`'s 50 MB because that path is user-requested and this one
/// fires automatically off model output.
pub const MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024;

/// Per-image ceiling for a picture we made, 64 MB: an upscaled one is a few
/// thousand pixels a side, 20 MB or more as a PNG. Nothing fetches these, so
/// the reason for the tighter limit on fetched images doesn't apply.
pub const MAX_GENERATED_BYTES: u64 = 64 * 1024 * 1024;

/// Total cache ceiling, 500 MB — thousands of images. A disk limit, not a
/// retention promise: eviction may take an image a stored conversation still
/// references, and because rehydration is lookup-only that image then stops
/// rendering rather than being silently re-fetched.
pub const MAX_CACHE_BYTES: i64 = 500 * 1024 * 1024;

/// `<data_dir>/images/`, created if absent.
pub fn cache_dir_in(data_dir: &Path) -> Result<PathBuf, String> {
    blob_cache::cache_dir_in(data_dir, "images", "image")
}

/// Path of one cached image. Callers must have validated the hash shape —
/// [`is_valid_hash`] — before calling this.
pub fn image_path(dir: &Path, hash: &str) -> PathBuf {
    dir.join(hash)
}

/// Write bytes to `<dir>/<hash>` via a `.part` file and an atomic rename.
///
/// The rename is the point: a crash mid-write leaves a `.part` the sweep
/// collects, never a truncated file at the real path that later reads would
/// treat as a valid image.
pub fn write_bytes(dir: &Path, hash: &str, bytes: &[u8]) -> Result<(), String> {
    let final_path = image_path(dir, hash);
    if final_path.exists() {
        return Ok(());
    }
    let part_path = dir.join(format!("{hash}.part"));
    std::fs::write(&part_path, bytes).map_err(|e| format!("Failed to write image bytes: {}", e))?;
    std::fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = std::fs::remove_file(&part_path);
        format!("Failed to commit image bytes: {}", e)
    })
}

/// Drop rows whose bytes push the cache past [`MAX_CACHE_BYTES`], oldest use
/// first. Files go before rows — see `db/images.rs` on why that order.
pub fn evict_to_cap(db: &Database, dir: &Path) -> Result<(), String> {
    let doomed = db.images_to_evict(MAX_CACHE_BYTES)?;
    if doomed.is_empty() {
        return Ok(());
    }
    debug!("image cache over cap; evicting {} images", doomed.len());
    blob_cache::remove_files(dir, &doomed, "image");
    db.delete_images(&doomed)
}

/// Reclaim everything no conversation points at any more, then reconcile the
/// directory against the table.
///
/// Run at startup and after a conversation is deleted. The `ON DELETE CASCADE`
/// on `conversation_images` unlinks; this is what actually frees the bytes,
/// and it is what makes "delete the chat, delete its images" true.
pub fn sweep_orphans(db: &Database, dir: &Path) -> Result<(), String> {
    let orphans = db.unreferenced_image_hashes()?;
    if !orphans.is_empty() {
        debug!("sweeping {} unreferenced images", orphans.len());
        blob_cache::remove_files(dir, &orphans, "image");
        db.delete_images(&orphans)?;
    }
    blob_cache::remove_strays(dir, &db.all_image_hashes()?, "image");
    Ok(())
}

/// Build the row for freshly fetched bytes, applying the licence rules.
pub fn row_for(hash: String, req: &ImageRequest, fetched: &fetch::FetchedImage) -> ImageRow {
    // A scraped image's licence is unknowable, so the page's claims about
    // itself are discarded rather than trusted.
    let verdict = if req.source == "page_og" {
        license::scraped()
    } else {
        license::normalize(req.license.as_deref(), req.license_version.as_deref())
    };

    ImageRow {
        hash,
        source_url: req.url.clone(),
        source: req.source.clone(),
        mime: fetched.mime.clone(),
        width: fetched.width,
        height: fetched.height,
        bytes: fetched.bytes.len() as i64,
        license: Some(verdict.code),
        attribution: req.attribution.clone(),
        description_url: req.description_url.clone(),
        embeddable: verdict.embeddable,
        // Overwritten by the insert, which stamps both timestamps itself.
        created_at: 0,
        last_used_at: 0,
    }
}

/// Keep a picture we made: write its bytes, insert or touch its row, and
/// link it to `conversation_id` when there is one. The app's
/// `image_store_bytes` command and the owner API's attachments both use it.
pub fn store_generated(
    db: &Database,
    dir: &std::path::Path,
    bytes: &[u8],
    mime: String,
    width: u32,
    height: u32,
    conversation_id: Option<&str>,
) -> Result<String, String> {
    check_storable(bytes)?;
    let hash = hash_bytes(bytes);

    // Identical bytes are the same image. Writing is already idempotent; this
    // keeps the row's timestamps honest too. Linked first: the same picture
    // drawn into a second conversation belongs to both.
    if let Some(row) = db.image_by_hash(&hash)? {
        write_bytes(dir, &hash, bytes)?;
        db.touch_images(std::slice::from_ref(&row.hash))?;
        link_best_effort(db, conversation_id, &hash);
        return Ok(hash);
    }

    write_bytes(dir, &hash, bytes)?;
    db.insert_image(&ImageRow {
        hash: hash.clone(),
        source_url: format!("haruspex-generated:{hash}"),
        source: "generated".into(),
        mime,
        width,
        height,
        bytes: bytes.len() as i64,
        license: None,
        attribution: None,
        description_url: None,
        embeddable: true,
        created_at: 0,
        last_used_at: 0,
    })?;
    link_best_effort(db, conversation_id, &hash);
    evict_to_cap(db, dir)?;
    debug!("stored generated image {hash}");
    Ok(hash)
}

/// Link an image to a conversation, logging rather than failing: a chat that
/// is not saved yet has no row to link to, and the image is linked again when
/// its message is shown (`image_rehydrate_local`).
pub fn link_best_effort(db: &Database, conversation_id: Option<&str>, hash: &str) {
    if let Some(id) = conversation_id {
        if let Err(e) = db.link_image(id, hash) {
            debug!("could not link generated image {hash} to {id} yet: {e}");
        }
    }
}

/// The guards on [`store_generated`].
///
/// An empty body is refused rather than stored: it would hash, write a
/// zero-byte file, and serve a broken image forever, which is worse than a
/// visible error at the point of failure. The limit is the one for pictures we
/// made ([`MAX_GENERATED_BYTES`]), which an upscaled one needs.
pub fn check_storable(bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("Refusing to store an empty image.".into());
    }
    if bytes.len() as u64 > MAX_GENERATED_BYTES {
        return Err(format!(
            "Image is {} bytes, over the {} byte cache limit.",
            bytes.len(),
            MAX_GENERATED_BYTES
        ));
    }
    Ok(())
}

/// One cached image's type and bytes, by an already validated hash, from the
/// cache in `dir`, marked as used.
pub fn load_in(db: &Database, dir: &Path, hash: &str) -> Result<(String, Vec<u8>), StatusCode> {
    let row = match db.image_by_hash(hash) {
        Ok(Some(row)) => row,
        Ok(None) => return Err(StatusCode::NOT_FOUND),
        Err(e) => {
            warn!("image lookup failed for {}: {}", hash, e);
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };

    // A row without its file: the sweep will collect it on next launch.
    // Until then this is simply an image that does not render.
    let bytes = std::fs::read(image_path(dir, hash)).map_err(|e| {
        warn!("cached image file missing for {}: {}", hash, e);
        StatusCode::NOT_FOUND
    })?;

    // Display counts as use. Without this, eviction would rank an image
    // fetched once and viewed daily below one fetched yesterday and never
    // looked at. Failure here is not worth failing the response over.
    if let Err(e) = db.touch_images(&[hash.to_string()]) {
        warn!("failed to touch image {}: {}", hash, e);
    }
    Ok((row.mime, bytes))
}

/// The hash in one of our own image URLs, in either platform's form, or
/// `None` for any other URL.
pub fn hash_from_url(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("haruspex-img://localhost/")
        .or_else(|| url.strip_prefix("http://haruspex-img.localhost/"))?;
    is_valid_hash(rest).then(|| rest.to_string())
}

/// Pull the hash out of a request path, rejecting anything that is not exactly
/// 64 lowercase hex characters.
///
/// This is the path-traversal guard. Because the shape is checked before the
/// value is ever joined to the cache directory, `..`, separators and absolute
/// paths cannot survive it — so the caller may treat the result as a safe
/// filename with no further sanitising.
pub fn hash_from_path(path: &str) -> Option<String> {
    let candidate = path.rsplit('/').next()?;
    is_valid_hash(candidate).then(|| candidate.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    /// Matches the `temp_repo` idiom in `code_tools.rs` — a named directory
    /// under the system temp dir, wiped on entry, rather than a new dependency
    /// just for tests.
    #[test]
    fn write_is_atomic_and_idempotent() {
        let dir = temp_dir("write");
        let hash = hash_bytes(b"payload");

        write_bytes(&dir, &hash, b"payload").unwrap();
        assert_eq!(std::fs::read(image_path(&dir, &hash)).unwrap(), b"payload");

        // A second write of the same hash is a no-op, not an error.
        write_bytes(&dir, &hash, b"payload").unwrap();

        // No .part file survives a successful write.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
            .collect();
        assert!(leftovers.is_empty(), "a .part file was left behind");
    }

    #[test]
    fn scraped_source_ignores_any_licence_the_page_claims() {
        let fetched = fetch::FetchedImage {
            bytes: vec![1, 2, 3],
            mime: "image/png".to_string(),
            width: 10,
            height: 10,
        };
        let row = row_for(
            "h".to_string(),
            &ImageRequest {
                url: "https://example.com/x.png".to_string(),
                source: "page_og".to_string(),
                license: Some("CC BY 4.0".to_string()),
                license_version: None,
                attribution: None,
                description_url: None,
            },
            &fetched,
        );
        assert_eq!(row.license.as_deref(), Some("unknown"));
        assert!(
            !row.embeddable,
            "a scraped image must never be marked embeddable"
        );
    }

    #[test]
    fn commons_licence_flows_into_the_row() {
        let fetched = fetch::FetchedImage {
            bytes: vec![1, 2, 3],
            mime: "image/jpeg".to_string(),
            width: 10,
            height: 10,
        };
        let row = row_for(
            "h".to_string(),
            &ImageRequest {
                url: "https://upload.wikimedia.org/x.jpg".to_string(),
                source: "commons".to_string(),
                license: Some("CC BY-SA 4.0".to_string()),
                license_version: None,
                attribution: Some("A Photographer".to_string()),
                description_url: Some("https://commons.wikimedia.org/wiki/File:X.jpg".to_string()),
            },
            &fetched,
        );
        assert_eq!(row.license.as_deref(), Some("cc-by-sa-4.0"));
        assert!(row.embeddable);
        assert_eq!(row.attribution.as_deref(), Some("A Photographer"));
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;

    #[test]
    fn refuses_an_empty_body() {
        let err = check_storable(&[]).unwrap_err();
        assert!(err.contains("empty"), "{err}");
    }

    #[test]
    fn refuses_a_body_over_the_cache_ceiling() {
        let too_big = vec![0u8; (MAX_GENERATED_BYTES + 1) as usize];
        let err = check_storable(&too_big).unwrap_err();
        assert!(err.contains("over the"), "{err}");
    }

    #[test]
    fn accepts_a_body_exactly_at_the_ceiling() {
        let exact = vec![0u8; MAX_GENERATED_BYTES as usize];
        assert!(check_storable(&exact).is_ok());
    }

    #[test]
    fn accepts_an_ordinary_png() {
        assert!(check_storable(&[137, 80, 78, 71]).is_ok());
    }
}

#[cfg(test)]
mod lookup_tests {
    use super::*;

    #[test]
    fn accepts_a_real_hash_in_either_platform_url_shape() {
        let hash = "0123456789abcdef".repeat(4);
        // Linux/macOS: haruspex-img://localhost/<hash>
        assert_eq!(hash_from_path(&format!("/{hash}")), Some(hash.clone()));
        // Windows: http://haruspex-img.localhost/<hash> — same path.
        assert_eq!(
            hash_from_path(&format!("/{hash}")).as_deref(),
            Some(hash.as_str())
        );
    }

    #[test]
    fn reads_the_hash_from_our_own_urls_only() {
        let hash = "ab".repeat(32);
        assert_eq!(
            hash_from_url(&format!("haruspex-img://localhost/{hash}")),
            Some(hash.clone())
        );
        assert_eq!(
            hash_from_url(&format!("http://haruspex-img.localhost/{hash}")),
            Some(hash.clone())
        );
        assert_eq!(hash_from_url(&format!("https://example.com/{hash}")), None);
        assert_eq!(hash_from_url("haruspex-img://localhost/../secret"), None);
    }

    #[test]
    fn rejects_traversal_and_malformed_hashes() {
        for path in [
            "/../../etc/passwd",
            "/..%2f..%2fetc%2fpasswd",
            "/",
            "",
            "/short",
            // Uppercase is not the shape we emit; refusing it keeps exactly
            // one spelling of any given path.
            &format!("/{}", "A".repeat(64)),
            &format!("/{}", "a".repeat(63)),
            &format!("/{}", "a".repeat(65)),
            &format!("/{}", "g".repeat(64)),
        ] {
            assert_eq!(hash_from_path(path), None, "should reject {path:?}");
        }
    }

    /// A path with extra segments still resolves to its last one, and that
    /// segment is validated — so a nested path cannot smuggle anything past.
    #[test]
    fn only_the_final_segment_is_considered_and_it_is_still_validated() {
        let hash = "a".repeat(64);
        assert_eq!(
            hash_from_path(&format!("/anything/else/{hash}")),
            Some(hash)
        );
        assert_eq!(hash_from_path("/deadbeef/../../secret"), None);
    }
}
