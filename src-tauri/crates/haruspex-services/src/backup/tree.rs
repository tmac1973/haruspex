//! Files and folders added to an archive while Haruspex works in them: one
//! deleted since its folder was listed is left out, and one that grows or
//! shrinks goes in at the size its header says, so the archive still reads.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

/// Add `path`, a file or a whole folder, to `tar` as `name`. A link inside a
/// folder goes in as a link; `path` itself may be a link to a folder, whose
/// files go in.
pub(crate) fn append<W: Write>(
    tar: &mut tar::Builder<W>,
    name: impl AsRef<Path>,
    path: &Path,
) -> Result<(), String> {
    let added = if path.is_dir() {
        append_dir(tar, name.as_ref(), path)
    } else {
        append_file(tar, name.as_ref(), path)
    };
    added.map_err(|e| format!("Can't add {}: {e}", path.display()))
}

/// `result`, or `None` when what it was about is no longer there.
fn unless_gone<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn append_dir<W: Write>(tar: &mut tar::Builder<W>, name: &Path, path: &Path) -> io::Result<()> {
    let Some(entries) = unless_gone(std::fs::read_dir(path))? else {
        return Ok(());
    };
    if unless_gone(tar.append_dir(name, path))?.is_none() {
        return Ok(());
    }
    for entry in entries {
        let entry = entry?;
        let Some(kind) = unless_gone(entry.file_type())? else {
            continue;
        };
        let name = name.join(entry.file_name());
        if kind.is_dir() {
            append_dir(tar, &name, &entry.path())?;
        } else if !is_download(&name) {
            append_file(tar, &name, &entry.path())?;
        }
    }
    Ok(())
}

/// Whether `name` is a song, clip or speech the audio cache is still
/// writing ([`crate::audio_cache::store::temp_name`]).
fn is_download(name: &Path) -> bool {
    let text = |s: Option<&std::ffi::OsStr>| s.unwrap_or_default().to_string_lossy().into_owned();
    let file = text(name.file_name());
    text(name.parent().and_then(Path::file_name)) == "audio"
        && file.starts_with("dl-")
        && file.ends_with(".part")
}

fn append_file<W: Write>(tar: &mut tar::Builder<W>, name: &Path, path: &Path) -> io::Result<()> {
    let Some(kind) = unless_gone(std::fs::symlink_metadata(path))?.map(|m| m.file_type()) else {
        return Ok(());
    };
    if kind.is_symlink() {
        return unless_gone(tar.append_path_with_name(path, name)).map(drop);
    }
    if !kind.is_file() {
        log::warn!("[backup] skipped {}: not a file", path.display());
        return Ok(());
    }
    let Some(file) = unless_gone(File::open(path))? else {
        return Ok(());
    };
    let meta = file.metadata()?;
    let mut header = tar::Header::new_gnu();
    header.set_metadata(&meta);
    let size = meta.len();
    let exactly = file.take(size).chain(io::repeat(0)).take(size);
    tar.append_data(&mut header, name, exactly)
}

#[cfg(test)]
mod tests {
    use crate::backup::{backup_into, restore, FileSink, Sink, Stop, DATABASE};
    use std::fs::File;
    use std::io::Write;
    use std::path::Path;

    /// A file sink that runs `then` once `after` bytes have gone out.
    struct During {
        inner: Box<FileSink>,
        out: usize,
        after: usize,
        then: Option<Box<dyn FnOnce() + Send>>,
    }

    impl Write for During {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.out += buf.len();
            if self.out > self.after {
                if let Some(then) = self.then.take() {
                    then();
                }
            }
            self.inner.write(buf)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }

    impl Sink for During {
        fn commit(self: Box<Self>) -> Result<u64, String> {
            assert!(self.then.is_none(), "nothing changed during the backup");
            self.inner.commit()
        }
    }

    /// Bytes that don't compress, so the archive grows as they are read.
    fn noise(len: usize, mut x: u64) -> Vec<u8> {
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        };
        (0..len).map(|_| next()).collect()
    }

    /// Back up `data`, running `then` part way, and restore it elsewhere.
    fn round_trip(data: &Path, then: impl FnOnce() + Send + 'static) -> tempfile::TempDir {
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        let sink = During {
            inner: Box::new(FileSink::create(&file).unwrap()),
            out: 0,
            after: 1_000_000,
            then: Some(Box::new(then)),
        };
        let scratch = out.path().join("db.partial");
        let never = Stop::never();
        backup_into(data, Box::new(sink), &scratch, false, None, None, &never).unwrap();
        let to = tempfile::tempdir().unwrap();
        restore(to.path(), &file, None).unwrap();
        to
    }

    fn instance() -> tempfile::TempDir {
        let data = tempfile::tempdir().unwrap();
        crate::db::InstanceDb::open(&data.path().join(DATABASE)).unwrap();
        data
    }

    #[test]
    fn a_file_that_changes_size_during_a_backup_still_restores() {
        for len in [3_200_000u64, 2_000_000] {
            let data = instance();
            let song = data.path().join("audio/song");
            std::fs::create_dir_all(data.path().join("audio")).unwrap();
            std::fs::create_dir_all(data.path().join("skills")).unwrap();
            let bytes = noise(3_000_000, 7);
            std::fs::write(&song, &bytes).unwrap();
            std::fs::write(data.path().join("skills/a.md"), "mine").unwrap();
            let to = round_trip(data.path(), move || {
                let f = File::options().write(true).open(song).unwrap();
                f.set_len(len).unwrap();
            });
            let song = std::fs::read(to.path().join("audio/song")).unwrap();
            assert_eq!(song.len(), bytes.len());
            assert!(song[..2_000_000] == bytes[..2_000_000]);
            let skill = std::fs::read_to_string(to.path().join("skills/a.md")).unwrap();
            assert_eq!(skill, "mine");
        }
    }

    #[test]
    fn a_file_or_folder_deleted_during_a_backup_is_left_out() {
        let data = instance();
        let images = data.path().join("images");
        // Folders of their own, so some are listed before they go.
        for i in 0..60u64 {
            let dir = images.join(format!("{}", i % 2));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{i}")), noise(65536, i + 1)).unwrap();
        }
        std::fs::create_dir_all(data.path().join("skills")).unwrap();
        std::fs::write(data.path().join("skills/a.md"), "mine").unwrap();
        let to = round_trip(data.path(), move || {
            std::fs::remove_dir_all(images).unwrap();
        });
        assert!(to.path().join("skills/a.md").is_file());
    }

    #[test]
    fn an_unfinished_download_is_left_out() {
        let data = instance();
        for folder in ["audio", "notebook_files"] {
            let dir = data.path().join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("dl-1-1.part"), noise(1_100_000, 3)).unwrap();
            std::fs::write(dir.join("kept"), "x").unwrap();
        }
        let to = round_trip(data.path(), || {});
        assert!(!to.path().join("audio/dl-1-1.part").exists());
        assert!(to.path().join("audio/kept").is_file());
        // Only the cache names its downloads so.
        assert!(to.path().join("notebook_files/dl-1-1.part").is_file());
    }
}
