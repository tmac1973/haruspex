//! What the owner API serves from and keeps on disk: the image and audio
//! caches, notebook files, saved voices' clips and staged transfers. One
//! [`DataMedia`] answers core's `/api/v1/media` and `/api/v1/upload` routes
//! and the owner server's image and audio routes, from each user's folders
//! and a cache directory, so a process with no window serves the same files
//! the desktop app does.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::server::{Audio, Images, StoredImage};
use super::staging;
use crate::db::{ImageRow, UserDb};
use crate::{audio_cache, image_cache, notebook_files, voices};
use haruspex_core::scope::{UserScope, UserScopes};

/// The app's files, by the folders they live in.
#[derive(Clone)]
pub struct DataMedia {
    /// Each user's tables and folders: their image and audio caches
    /// (`images/`, `audio/`), notebook files and saved voices.
    scopes: UserScopes,
    /// The app cache directory: `browser-transfers/` (each user's in
    /// `browser-transfers/users/<id>/`).
    cache_dir: PathBuf,
}

impl DataMedia {
    pub fn new(scopes: UserScopes, cache_dir: PathBuf) -> Self {
        DataMedia { scopes, cache_dir }
    }

    /// `user`'s own staging folder.
    fn staging_dir(&self, user: Option<&str>) -> Result<PathBuf, String> {
        staging::user_dir_in(&self.cache_dir, user)
    }

    /// `user`'s scope; `None` when it can't be opened (logged).
    fn scope(&self, user: Option<&str>) -> Option<UserScope> {
        self.scopes
            .get(user)
            .map_err(|e| log::warn!("[owner] a user's data can't be opened: {e}"))
            .ok()
    }

    /// `user`'s tables.
    fn user(&self, user: Option<&str>) -> Option<UserDb> {
        self.scope(user).map(|s| s.db)
    }

    fn image(&self, user: Option<&str>, hash: &str) -> Option<(String, Vec<u8>)> {
        let scope = self.scope(user)?;
        let dir = image_cache::cache_dir_in(&scope.paths.root).ok()?;
        image_cache::load_in(&scope.db, &dir, hash).ok()
    }

    fn notebook_file(&self, user: Option<&str>, hash: &str) -> Option<(String, Vec<u8>)> {
        let scope = self.scope(user)?;
        let dir = notebook_files::dir(&scope.paths.root).ok()?;
        notebook_files::load_in(&scope.db, &dir, hash).ok()
    }

    fn audio(&self, user: Option<&str>, hash: &str) -> Option<(String, PathBuf)> {
        let scope = self.scope(user)?;
        let dir = audio_cache::cache_dir_in(&scope.paths.root).ok()?;
        audio_cache::locate_in(&scope.db, &dir, hash).ok()
    }

    /// A saved voice's reference clip.
    fn voice(&self, user: Option<&str>, id: &str) -> Option<Vec<u8>> {
        let root = voices::voices_dir_in(&self.scope(user)?.paths.root);
        voices::reference_path(&root, id)
            .ok()
            .and_then(|path| read(&path))
    }
}

fn read(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

impl haruspex_core::http_api::MediaResolver for DataMedia {
    fn load_media(&self, user: Option<&str>, kind: &str, id: &str) -> Option<(Vec<u8>, String)> {
        match kind {
            "images" => self.image(user, id).map(|(mime, bytes)| (bytes, mime)),
            "audio" => self
                .audio(user, id)
                .and_then(|(mime, path)| read(&path).map(|b| (b, mime))),
            "notebook-files" => self
                .notebook_file(user, id)
                .map(|(mime, bytes)| (bytes, mime)),
            "voices" => self
                .voice(user, id)
                .map(|bytes| (bytes, "audio/wav".to_string())),
            "staged" => self
                .staging_dir(user)
                .and_then(|dir| staging::path_in(&dir, id))
                .ok()
                .and_then(|path| read(&path))
                .map(|bytes| (bytes, staging::mime_for(id).to_string())),
            _ => None,
        }
    }
}

/// Files a browser uploads to `/api/v1/upload/{kind}`: `notebook-file` keeps
/// one for a picture or file card; `notebook-sheets` reads a spreadsheet's
/// sheets for an import; `staged` keeps one for a host command to read next.
impl haruspex_core::http_api::UploadResolver for DataMedia {
    fn upload(
        &self,
        user: Option<&str>,
        kind: &str,
        name: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> Option<Result<Value, String>> {
        match kind {
            "notebook-file" => Some(to_json(
                self.scopes
                    .get(user)
                    .and_then(|scope| notebook_files::dir(&scope.paths.root))
                    .and_then(|dir| notebook_files::keep_upload(&dir, name, mime, &bytes)),
            )),
            "notebook-sheets" => Some(to_json(notebook_files::read_sheets_from_bytes(bytes))),
            "staged" => Some(to_json(
                self.staging_dir(user)
                    .and_then(|dir| staging::put_in(&dir, name, &bytes))
                    .map(|id| serde_json::json!({ "id": id })),
            )),
            _ => None,
        }
    }
}

fn to_json<T: serde::Serialize>(v: Result<T, String>) -> Result<Value, String> {
    v.and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
}

/// The audio cache, for the server's audio route.
impl Audio for DataMedia {
    fn file(&self, user: Option<&str>, hash: &str) -> Option<(String, PathBuf)> {
        self.audio(user, hash)
    }
}

/// The image cache, for the server's image routes.
impl Images for DataMedia {
    fn lookup(&self, user: Option<&str>, urls: &[String]) -> Vec<(String, ImageRow)> {
        let Some(db) = self.user(user) else {
            return Vec::new();
        };
        urls.iter()
            .filter_map(|url| {
                let row = match image_cache::hash_from_url(url) {
                    Some(hash) => db.image_by_hash(&hash),
                    None => db.image_by_source_url(url),
                };
                row.ok().flatten().map(|row| (url.clone(), row))
            })
            .collect()
    }

    /// A cached picture, or else a notebook's kept file (its pictures and
    /// attachments) up to 25 MB.
    fn bytes(&self, user: Option<&str>, hash: &str) -> Option<(String, Vec<u8>)> {
        self.image(user, hash).or_else(|| {
            self.notebook_file(user, hash)
                .filter(|(_, b)| b.len() <= notebook_files::MAX_SHARED_BYTES)
        })
    }

    /// Kept as the app keeps a picture it drew: nothing was borrowed, and the
    /// message that carries it links it to its conversation.
    fn store(&self, user: Option<&str>, bytes: Vec<u8>) -> Result<StoredImage, String> {
        let image = image_cache::fetch::verify_bytes(bytes, "")?;
        if !image_cache::fetch::is_accepted_mime(&image.mime) {
            return Err(format!(
                "{} can't be attached: send a PNG, JPEG, WebP or GIF",
                image.mime
            ));
        }
        let scope = self.scopes.get(user)?;
        let dir = image_cache::cache_dir_in(&scope.paths.root)?;
        let hash = image_cache::store_generated(
            &scope.db,
            &dir,
            &image.bytes,
            image.mime.clone(),
            image.width,
            image.height,
            None,
        )?;
        Ok(StoredImage {
            hash,
            mime: image.mime,
            width: image.width,
            height: image.height,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{temp_dir, TestDir};
    use haruspex_core::http_api::{MediaResolver, UploadResolver};

    fn png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn media(name: &str) -> (DataMedia, TestDir, TestDir) {
        let data = temp_dir(&format!("{name}_data"));
        let cache = temp_dir(&format!("{name}_cache"));
        let db = haruspex_core::db::InstanceDb::open_in_memory();
        let scopes = UserScopes::new(
            std::sync::Arc::new(db.clone()),
            haruspex_core::events::EventBus::default(),
            data.to_path_buf(),
        );
        let m = DataMedia::new(scopes, cache.to_path_buf());
        (m, data, cache)
    }

    #[test]
    fn a_stored_picture_is_served_by_hash_and_by_its_own_url() {
        let (m, _d, _c) = media("media_picture");
        let stored = m.store(None, png()).unwrap();
        assert_eq!((stored.mime.as_str(), stored.width), ("image/png", 3));

        let (bytes, mime) = m.load_media(None, "images", &stored.hash).unwrap();
        assert_eq!((mime.as_str(), bytes), ("image/png", png()));
        assert_eq!(m.bytes(None, &stored.hash).unwrap().1, png());

        let url = format!("haruspex-img://localhost/{}", stored.hash);
        let found = m.lookup(None, &[url.clone(), "https://example.com/x.png".into()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, url);
    }

    #[test]
    fn what_is_not_a_picture_is_refused() {
        let (m, _d, _c) = media("media_refused");
        assert!(m.store(None, b"not an image".to_vec()).is_err());
    }

    #[test]
    fn a_notebook_upload_is_kept_and_served() {
        let (m, data, _c) = media("media_notebook");
        let kept = m
            .upload(
                None,
                "notebook-file",
                "notes.txt",
                "",
                b"some notes".to_vec(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(kept["mime"], "text/plain");
        assert_eq!(kept["size"], 10);
        let hash = kept["hash"].as_str().unwrap().to_string();
        let dir = notebook_files::dir(&data).unwrap();
        assert_eq!(std::fs::read(dir.join(&hash)).unwrap(), b"some notes");
        // Served only once a card refers to it, as the app's scheme is.
        assert!(m.load_media(None, "notebook-files", &hash).is_none());
    }

    #[test]
    fn a_staged_upload_comes_back_by_its_id() {
        let (m, _d, _c) = media("media_staged");
        let up = m
            .upload(None, "staged", "backup.zip", "", b"PK".to_vec())
            .unwrap()
            .unwrap();
        let id = up["id"].as_str().unwrap();
        assert!(id.ends_with(".zip"), "{id}");
        let (bytes, mime) = m.load_media(None, "staged", id).unwrap();
        assert_eq!(
            (bytes.as_slice(), mime.as_str()),
            (&b"PK"[..], "application/zip")
        );
        assert!(m.load_media(None, "staged", "../secret").is_none());
    }

    #[test]
    fn a_saved_voice_clip_is_served_and_a_bad_id_is_not() {
        let (m, data, _c) = media("media_voice");
        let dir = voices::voices_dir_in(&data).join("narrator");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("reference.wav"), b"RIFFwav").unwrap();
        let (bytes, mime) = m.load_media(None, "voices", "narrator").unwrap();
        assert_eq!(
            (bytes.as_slice(), mime.as_str()),
            (&b"RIFFwav"[..], "audio/wav")
        );
        assert!(m.load_media(None, "voices", "../narrator").is_none());
    }

    #[test]
    fn unknown_kinds_and_hashes_are_nothing() {
        let (m, _d, _c) = media("media_unknown");
        let hash = "a".repeat(64);
        assert!(m.load_media(None, "images", &hash).is_none());
        assert!(m.load_media(None, "audio", &hash).is_none());
        assert!(m.load_media(None, "video", &hash).is_none());
        assert!(m.file(None, &hash).is_none());
        assert!(m.upload(None, "other", "x", "", Vec::new()).is_none());
    }

    #[test]
    fn a_users_staged_file_is_theirs_alone() {
        let (m, _data, _cache) = media("staged_per_user");
        let ann = "6f1c2a4e-0b7d-4c3e-9a51-2d8e7f6b1c90";
        let bob = "0d3b9f7a-5c2e-4e81-b6a4-7f9c1e2d3a45";
        let up = m
            .upload(
                Some(ann),
                "staged",
                "notes.md",
                "text/markdown",
                b"mine".to_vec(),
            )
            .unwrap()
            .unwrap();
        let id = up["id"].as_str().unwrap();
        assert_eq!(m.load_media(Some(ann), "staged", id).unwrap().0, b"mine");
        assert!(m.load_media(Some(bob), "staged", id).is_none());
        assert!(m.load_media(None, "staged", id).is_none());
        // Nothing but a user id becomes a folder.
        assert!(m.load_media(Some("../x"), "staged", id).is_none());
    }
}
