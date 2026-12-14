//! The `image_resolve` command: turn URLs the frontend has already vetted into
//! cached images the renderer can display.
//!
//! **This command does not decide eligibility.** The caller does, against a
//! per-conversation allowlist built from that conversation's own tool results.
//! By the time a URL arrives here it is already approved; what happens here is
//! the fetching, the safety gates and the bookkeeping.
//!
//! Failures are omitted from the result rather than reported. An image that
//! cannot be fetched is one the reply simply will not show, and the renderer
//! already drops anything it has no entry for — so there is no error state to
//! design, no broken icon, and no retry the user could meaningfully make.

use super::{fetch, link_best_effort, ImageRequest};
use crate::db::{Database, ImageRow};
use crate::proxy::ProxyConfig;

/// How many images to fetch at once. Three is the per-message cap, so four
/// covers a full message plus a rehydrating conversation without opening a
/// burst of connections to one host.
pub const CONCURRENCY: usize = 4;

/// Fetch one image, carrying its request through so the caller still knows
/// which URL an outcome belongs to.
pub async fn fetch_one(
    req: ImageRequest,
    proxy: Option<&ProxyConfig>,
) -> (ImageRequest, Result<fetch::FetchedImage, String>) {
    let result = fetch::fetch_image(&req.url, proxy).await;
    (req, result)
}

/// An upscaled picture, kept: its hash and the size it was finished at.
#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct StoredUpscale {
    pub hash: String,
    pub width: u32,
    pub height: u32,
}

/// A picture to edit part of: a cached one by hash, or its bytes.
#[derive(serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct MaskSource {
    pub hash: Option<String>,
    pub bytes: Option<Vec<u8>>,
}

/// The canvas an edit to part of a picture runs on and the mask it is held
/// to, both kept in the image cache, and the canvas's size.
#[derive(serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct PreparedEdit {
    pub canvas: String,
    pub mask: String,
    pub width: u32,
    pub height: u32,
}

pub fn png_of(img: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("Could not encode the picture: {e}"))?;
    Ok(png)
}

/// The images a conversation's messages show by hash, linked to it.
///
/// A generated image's message holds its `haruspex-img` URL, not a source URL,
/// so the lookup by source URL that rehydrates fetched pictures misses it.
/// This looks it up by hash instead, and links it, so the startup sweep keeps
/// it however the earlier link went. Unknown hashes are skipped.
pub async fn image_rehydrate_local(
    db: &Database,
    conversation_id: String,
    hashes: Vec<String>,
) -> Result<Vec<ImageRow>, String> {
    rehydrate_local(db, &conversation_id, &hashes)
}

pub fn rehydrate_local(
    db: &Database,
    conversation_id: &str,
    hashes: &[String],
) -> Result<Vec<ImageRow>, String> {
    let mut rows = Vec::new();
    for hash in hashes {
        if !super::is_valid_hash(hash) {
            continue;
        }
        if let Some(row) = db.image_by_hash(hash)? {
            link_best_effort(db, Some(conversation_id), hash);
            rows.push(row);
        }
    }
    Ok(rows)
}

/// A cached picture's bytes by hash, or why not.
pub fn read_cached(db: &Database, dir: &std::path::Path, hash: &str) -> Result<Vec<u8>, String> {
    std::fs::read(cached_path(db, dir, hash)?).map_err(|_| NOT_FOUND.to_string())
}

const NOT_FOUND: &str = "Image not found";

pub fn cached_path(
    db: &Database,
    dir: &std::path::Path,
    hash: &str,
) -> Result<std::path::PathBuf, String> {
    crate::blob_cache::find(dir, hash, |h| Ok(db.image_by_hash(h)?.is_some()))?
        .ok_or_else(|| NOT_FOUND.to_string())
}

#[cfg(test)]
mod generated_tests {
    use super::*;
    use crate::image_cache::store_generated;
    use crate::test_util::{temp_dir, TestDir};

    fn png() -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn setup(name: &str) -> (Database, TestDir) {
        let db = Database::open_in_memory();
        db.user().create_conversation("chat-1", "Chat").unwrap();
        (db, temp_dir(name))
    }

    #[test]
    fn cached_bytes_read_back_and_unknown_hashes_do_not() {
        let (db, dir) = setup("read-cached");
        let hash =
            store_generated(&db, &dir, &png(), "image/png".into(), 4, 4, Some("chat-1")).unwrap();
        assert_eq!(read_cached(&db, &dir, &hash).unwrap(), png());
        assert_eq!(
            read_cached(&db, &dir, &"f".repeat(64)).unwrap_err(),
            "Image not found"
        );
        assert_eq!(
            read_cached(&db, &dir, "../x").unwrap_err(),
            "Image not found"
        );
    }

    #[test]
    fn a_generated_image_linked_to_its_chat_survives_the_sweep() {
        let (db, dir) = setup("linked");
        let hash =
            store_generated(&db, &dir, &png(), "image/png".into(), 4, 4, Some("chat-1")).unwrap();
        super::super::sweep_orphans(&db, &dir).unwrap();
        assert!(db.image_by_hash(&hash).unwrap().is_some(), "kept");
    }

    #[test]
    fn an_unlinked_one_is_swept_as_before() {
        let (db, dir) = setup("unlinked");
        let hash = store_generated(&db, &dir, &png(), "image/png".into(), 4, 4, None).unwrap();
        super::super::sweep_orphans(&db, &dir).unwrap();
        assert!(db.image_by_hash(&hash).unwrap().is_none(), "swept");
    }

    #[test]
    fn storing_the_same_picture_again_still_links_it() {
        let (db, dir) = setup("again");
        db.user().create_conversation("chat-2", "Other").unwrap();
        let hash =
            store_generated(&db, &dir, &png(), "image/png".into(), 4, 4, Some("chat-1")).unwrap();
        store_generated(&db, &dir, &png(), "image/png".into(), 4, 4, Some("chat-2")).unwrap();
        db.user().delete_conversation("chat-1").unwrap();
        super::super::sweep_orphans(&db, &dir).unwrap();
        assert!(db.image_by_hash(&hash).unwrap().is_some(), "still chat-2's");
    }

    #[test]
    fn a_chat_not_saved_yet_does_not_lose_the_picture() {
        let (db, dir) = setup("unsaved");
        let hash = store_generated(
            &db,
            &dir,
            &png(),
            "image/png".into(),
            4,
            4,
            Some("no-such-chat"),
        )
        .unwrap();
        assert!(db.image_by_hash(&hash).unwrap().is_some());
    }

    #[test]
    fn rehydrating_returns_what_it_has_and_links_it() {
        let (db, dir) = setup("rehydrate");
        let hash = store_generated(&db, &dir, &png(), "image/png".into(), 4, 4, None).unwrap();
        let rows = rehydrate_local(
            &db,
            "chat-1",
            &[hash.clone(), "f".repeat(64), "../x".into()],
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].hash, hash);
        super::super::sweep_orphans(&db, &dir).unwrap();
        assert!(
            db.image_by_hash(&hash).unwrap().is_some(),
            "linked by the rehydrate"
        );
    }
}
