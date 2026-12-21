//! A whole backup encrypted with its job's passphrase, before it leaves the
//! machine: `haruspex-backup-<time>.tar.gz.enc`.
//!
//! The file is [`MAGIC`], then the PBKDF2-HMAC-SHA256 round count (4 bytes,
//! big-endian), a 16-byte salt and a 7-byte nonce prefix; then the
//! `.tar.gz` in chunks of [`CHUNK`] bytes, each sealed with
//! ChaCha20-Poly1305 (16-byte tag) under the key stretched from the
//! passphrase. A chunk's nonce is the prefix, its number (4 bytes,
//! big-endian) and a byte that is 1 on the last chunk only, and every chunk
//! is checked against the whole header. So a chunk moved, dropped, changed
//! or cut off, or a file that stops before its last chunk, fails to open
//! rather than restoring part of a backup. The last chunk may be empty.
//!
//! Nothing about the backup is readable without the passphrase: not its
//! manifest, its file names or what they hold. A restore decrypts it as it
//! reads it ([`super::open_archive`]), so it needs no room for a plain copy.

use std::io::{Read, Write};
use std::path::Path;

use ring::aead::{Aad, LessSafeKey, Nonce, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};

/// What an encrypted backup starts with. Readable, so `head -c 28` says
/// what the file is.
pub const MAGIC: &[u8] = b"Haruspex encrypted backup 1\n";
/// What an encrypted backup's name ends with, after the archive's own.
pub const SUFFIX: &str = ".enc";
/// How much of the archive each chunk seals.
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const SALT: usize = 16;
const PREFIX: usize = 7;
const HEADER: usize = MAGIC.len() + 4 + SALT + PREFIX;

/// Whether `start`, a file's first bytes, is an encrypted backup's.
pub fn starts_encrypted(start: &[u8]) -> bool {
    start.starts_with(MAGIC)
}

/// Whether the file at `path` is an encrypted backup.
pub fn is_encrypted(path: &Path) -> Result<bool, String> {
    let mut f =
        std::fs::File::open(path).map_err(|e| format!("Can't open {}: {e}", path.display()))?;
    let mut start = vec![0u8; MAGIC.len()];
    let mut got = 0;
    while got < start.len() {
        match f.read(&mut start[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) => return Err(format!("Can't read {}: {e}", path.display())),
        }
    }
    Ok(starts_encrypted(&start[..got]))
}

fn nonce(prefix: &[u8; PREFIX], counter: u32, last: bool) -> Nonce {
    let mut n = [0u8; NONCE_LEN];
    n[..PREFIX].copy_from_slice(prefix);
    n[PREFIX..PREFIX + 4].copy_from_slice(&counter.to_be_bytes());
    n[NONCE_LEN - 1] = u8::from(last);
    Nonce::assume_unique_for_key(n)
}

/// An archive encrypted on its way into another sink.
pub struct EncryptSink {
    inner: Box<dyn super::Sink>,
    key: LessSafeKey,
    header: Vec<u8>,
    prefix: [u8; PREFIX],
    counter: u32,
    buf: Vec<u8>,
}

impl EncryptSink {
    /// Write the header to `inner`, with a key stretched from `passphrase`.
    pub fn new(mut inner: Box<dyn super::Sink>, passphrase: &str) -> Result<Self, String> {
        if passphrase.is_empty() {
            return Err("Encrypting a backup needs a passphrase.".into());
        }
        let rng = SystemRandom::new();
        let mut salt = [0u8; SALT];
        let mut prefix = [0u8; PREFIX];
        rng.fill(&mut salt).map_err(|_| "no randomness")?;
        rng.fill(&mut prefix).map_err(|_| "no randomness")?;
        let rounds = super::KDF_ROUNDS;
        let key = super::derive_key(passphrase, &salt, rounds)?;
        let mut header = Vec::with_capacity(HEADER);
        header.extend_from_slice(MAGIC);
        header.extend_from_slice(&rounds.to_be_bytes());
        header.extend_from_slice(&salt);
        header.extend_from_slice(&prefix);
        inner
            .write_all(&header)
            .map_err(|e| format!("Can't write the backup: {e}"))?;
        Ok(Self {
            inner,
            key,
            header,
            prefix,
            counter: 0,
            buf: Vec::with_capacity(CHUNK + TAG),
        })
    }

    fn seal(&mut self, last: bool) -> std::io::Result<()> {
        let n = nonce(&self.prefix, self.counter, last);
        self.key
            .seal_in_place_append_tag(n, Aad::from(&self.header), &mut self.buf)
            .map_err(|_| std::io::Error::other("Can't encrypt the backup."))?;
        self.inner.write_all(&self.buf)?;
        self.buf.clear();
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| std::io::Error::other("The backup is too big to encrypt."))?;
        Ok(())
    }
}

impl Write for EncryptSink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let take = data.len().min(CHUNK - self.buf.len());
        self.buf.extend_from_slice(&data[..take]);
        if self.buf.len() == CHUNK {
            self.seal(false)?;
        }
        Ok(take)
    }

    /// Chunks go when they are full; the last goes at commit.
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl super::Sink for EncryptSink {
    fn commit(mut self: Box<Self>) -> Result<u64, String> {
        self.seal(true)
            .map_err(|e| format!("Can't finish the backup: {e}"))?;
        self.inner
            .flush()
            .map_err(|e| format!("Can't finish the backup: {e}"))?;
        self.inner.commit()
    }
}

/// An encrypted backup read back as its plain `.tar.gz`.
pub struct DecryptReader<R> {
    inner: R,
    key: LessSafeKey,
    header: Vec<u8>,
    prefix: [u8; PREFIX],
    counter: u32,
    /// The current chunk's plain bytes, and how many have been read.
    plain: Vec<u8>,
    at: usize,
    /// The next chunk's first byte, read to learn whether this one is last.
    ahead: Option<u8>,
    done: bool,
}

/// Fill `buf` from `r` as far as it goes; how much.
pub(crate) fn fill<R: Read>(r: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

const WRONG: &str = "Wrong passphrase, or the encrypted backup is damaged.";

impl<R: Read> DecryptReader<R> {
    /// Read the header from `inner` and stretch `passphrase` into its key.
    pub fn new(mut inner: R, passphrase: &str) -> Result<Self, String> {
        let mut header = vec![0u8; HEADER];
        let got = fill(&mut inner, &mut header).map_err(|e| e.to_string())?;
        if got < HEADER || !starts_encrypted(&header) {
            return Err("This isn't an encrypted Haruspex backup.".into());
        }
        let at = MAGIC.len();
        let rounds = u32::from_be_bytes(header[at..at + 4].try_into().unwrap());
        if rounds == 0 || rounds > 10_000_000 {
            return Err("The encrypted backup is damaged.".into());
        }
        let salt = &header[at + 4..at + 4 + SALT];
        let mut prefix = [0u8; PREFIX];
        prefix.copy_from_slice(&header[at + 4 + SALT..]);
        let key = super::derive_key(passphrase, salt, rounds)?;
        let mut first = [0u8; 1];
        let ahead = match fill(&mut inner, &mut first).map_err(|e| e.to_string())? {
            0 => None,
            _ => Some(first[0]),
        };
        Ok(Self {
            inner,
            key,
            header,
            prefix,
            counter: 0,
            plain: Vec::new(),
            at: 0,
            ahead,
            done: false,
        })
    }

    /// Open the next chunk into `plain`.
    fn next_chunk(&mut self) -> std::io::Result<()> {
        let Some(first) = self.ahead.take() else {
            // The file ended without a last chunk: cut short.
            return Err(std::io::Error::other(
                "The encrypted backup is cut short.".to_string(),
            ));
        };
        let mut sealed = vec![0u8; CHUNK + TAG];
        sealed[0] = first;
        let got = 1 + fill(&mut self.inner, &mut sealed[1..])?;
        sealed.truncate(got);
        let mut one = [0u8; 1];
        let last = match fill(&mut self.inner, &mut one)? {
            0 => true,
            _ => {
                self.ahead = Some(one[0]);
                false
            }
        };
        let n = nonce(&self.prefix, self.counter, last);
        let plain = self
            .key
            .open_in_place(n, Aad::from(&self.header), &mut sealed)
            .map_err(|_| std::io::Error::other(WRONG))?;
        let len = plain.len();
        sealed.truncate(len);
        self.plain = sealed;
        self.at = 0;
        self.counter += 1;
        self.done = last;
        Ok(())
    }
}

impl<R: Read> Read for DecryptReader<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.plain.len() {
            if self.done {
                return Ok(0);
            }
            self.next_chunk()?;
        }
        let n = out.len().min(self.plain.len() - self.at);
        out[..n].copy_from_slice(&self.plain[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sink into a shared buffer, for the tests.
    #[derive(Clone, Default)]
    struct Mem(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl Write for Mem {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl super::super::Sink for Mem {
        fn commit(self: Box<Self>) -> Result<u64, String> {
            Ok(self.0.lock().unwrap().len() as u64)
        }
    }

    fn encrypt(plain: &[u8], pass: &str) -> Vec<u8> {
        let mem = Mem::default();
        let mut sink = Box::new(EncryptSink::new(Box::new(mem.clone()), pass).unwrap());
        // In odd pieces, as gzip writes.
        for piece in plain.chunks(1000) {
            sink.write_all(piece).unwrap();
        }
        let bytes = super::super::Sink::commit(sink).unwrap();
        let out = mem.0.lock().unwrap().clone();
        assert_eq!(bytes as usize, out.len());
        out
    }

    fn decrypt(sealed: &[u8], pass: &str) -> Result<Vec<u8>, String> {
        let mut r = DecryptReader::new(sealed, pass)?;
        let mut out = Vec::new();
        r.read_to_end(&mut out).map_err(|e| e.to_string())?;
        Ok(out)
    }

    fn bytes(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 % 251) as u8).collect()
    }

    #[test]
    fn reads_back_what_it_writes_at_every_size() {
        for len in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK, 3 * CHUNK + 17] {
            let plain = bytes(len);
            let sealed = encrypt(&plain, "pass");
            assert!(starts_encrypted(&sealed));
            let chunks = len / CHUNK + 1;
            assert_eq!(sealed.len(), HEADER + len + chunks * TAG, "len {len}");
            assert_eq!(decrypt(&sealed, "pass").unwrap(), plain, "len {len}");
        }
    }

    #[test]
    fn refuses_a_wrong_passphrase_and_any_change() {
        let plain = bytes(3 * CHUNK + 5);
        let sealed = encrypt(&plain, "pass");
        assert_eq!(decrypt(&sealed, "wrong").unwrap_err(), WRONG);
        // Nothing of the archive shows.
        assert!(!sealed
            .windows(64)
            .any(|w| plain.windows(64).next() == Some(w)));
        let mut flipped = sealed.clone();
        flipped[HEADER + CHUNK + 40] ^= 1;
        assert!(decrypt(&flipped, "pass").is_err());
        let mut header = sealed.clone();
        header[MAGIC.len() + 6] ^= 1;
        assert!(decrypt(&header, "pass").is_err());
        // Cut after a whole chunk, or partway through one.
        let whole = HEADER + 2 * (CHUNK + TAG);
        assert!(decrypt(&sealed[..whole], "pass").is_err());
        assert!(decrypt(&sealed[..whole + 100], "pass").is_err());
        // Two chunks swapped.
        let mut swapped = sealed[..HEADER].to_vec();
        swapped.extend_from_slice(&sealed[HEADER + CHUNK + TAG..HEADER + 2 * (CHUNK + TAG)]);
        swapped.extend_from_slice(&sealed[HEADER..HEADER + CHUNK + TAG]);
        swapped.extend_from_slice(&sealed[HEADER + 2 * (CHUNK + TAG)..]);
        assert!(decrypt(&swapped, "pass").is_err());
        assert!(decrypt(b"not a backup", "pass")
            .unwrap_err()
            .contains("isn't an encrypted"));
    }
}
