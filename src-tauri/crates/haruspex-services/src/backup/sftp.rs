//! Backups in a folder on another machine, over SFTP with a key: the
//! backup job's other target ([`haruspex_core::job_backup::SftpTarget`]).
//!
//! The archive streams straight to the server, as `<name>.partial` renamed
//! to `<name>` once it is whole, so a backup needs no room here beyond the
//! database's copy. The server's host key has to be the one the job trusts:
//! Test connection ([`probe`]) shows it, and the job keeps it. Nothing here
//! reads `~/.ssh/known_hosts` or an agent: a scheduled backup runs with
//! nobody to ask.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use haruspex_core::job_backup::SftpTarget;
use russh::client;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh_sftp::client::fs::File as RemoteFile;
use russh_sftp::client::SftpSession;
use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::runtime::Handle;

/// How long connecting and signing in may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long one SFTP request may take before the backup gives up.
const REQUEST_TIMEOUT_SECS: u64 = 60;
/// Writes to the server are gathered into pieces this big.
const WRITE_CHUNK: usize = 1024 * 1024;
/// What Test connection writes, and removes, to check the folder.
const PROBE_FILE: &str = ".haruspex-write-test.partial";

/// Checks the server's host key against the one the job trusts, and keeps
/// the one it saw.
struct Pin {
    expect: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl client::Handler for Pin {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let data = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.key_data().clone(),
            PublicKeyOrCertificate::Certificate(cert) => cert.public_key().clone(),
        };
        let fingerprint = data.fingerprint(HashAlg::Sha256).to_string();
        let ok = self.expect.as_deref().is_none_or(|e| e == fingerprint);
        *self.seen.lock().unwrap_or_else(|p| p.into_inner()) = Some(fingerprint);
        Ok(ok)
    }
}

/// A signed-in SFTP session.
pub struct Connection {
    // Held so the SSH connection stays up while `sftp` is used.
    _ssh: client::Handle<Pin>,
    sftp: SftpSession,
    /// The server's host key fingerprint.
    pub host_key: String,
}

/// Connect to `target` and sign in with its key. With `trust`, only a server
/// showing that host key; without, any (Test connection, which shows it).
async fn connect(target: &SftpTarget, trust: Option<&str>) -> Result<Connection, String> {
    let place = target.place();
    let key = russh::keys::load_secret_key(&target.key_file, target.key_passphrase.as_deref())
        .map_err(|e| match e {
            russh::keys::Error::KeyIsEncrypted => {
                "The key file has a passphrase. Type it in Key passphrase.".to_string()
            }
            e => format!("Can't read the key {}: {e}", target.key_file.display()),
        })?;
    let seen = Arc::new(Mutex::new(None));
    let pin = Pin {
        expect: trust.map(String::from),
        seen: seen.clone(),
    };
    let config = Arc::new(client::Config {
        inactivity_timeout: Some(Duration::from_secs(REQUEST_TIMEOUT_SECS * 2)),
        keepalive_interval: Some(Duration::from_secs(15)),
        ..Default::default()
    });
    let signed_in = async {
        let mut ssh = client::connect(config, (target.host.as_str(), target.port), pin)
            .await
            .map_err(|e| match e {
                russh::Error::UnknownKey => {
                    let now = seen.lock().ok().and_then(|s| s.clone()).unwrap_or_default();
                    format!(
                        "{place} showed a different host key ({now}) from the one the job \
                         trusts. If the server changed, click Test connection to trust the new one."
                    )
                }
                e => format!("Can't connect to {place}: {e}"),
            })?;
        let hash = ssh
            .best_supported_rsa_hash()
            .await
            .map_err(|e| format!("Can't sign in to {place}: {e}"))?
            .flatten();
        let auth = ssh
            .authenticate_publickey(
                target.user.clone(),
                PrivateKeyWithHashAlg::new(Arc::new(key), hash),
            )
            .await
            .map_err(|e| format!("Can't sign in to {place}: {e}"))?;
        if !auth.success() {
            return Err(format!(
                "{place} refused the key. Check the User and that the key is in its authorized_keys."
            ));
        }
        let channel = ssh
            .channel_open_session()
            .await
            .map_err(|e| format!("Can't open SFTP on {place}: {e}"))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| format!("Can't open SFTP on {place}: {e}"))?;
        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| format!("{place} has no SFTP: {e}"))?;
        sftp.set_timeout(REQUEST_TIMEOUT_SECS);
        Ok((ssh, sftp))
    };
    let (ssh, sftp) = tokio::time::timeout(CONNECT_TIMEOUT, signed_in)
        .await
        .map_err(|_| format!("{place} didn't answer in time."))??;
    let host_key = seen.lock().ok().and_then(|s| s.clone()).unwrap_or_default();
    Ok(Connection {
        _ssh: ssh,
        sftp,
        host_key,
    })
}

/// What went wrong with an SFTP request, in the server's words once:
/// russh-sftp's own text names the status and repeats its message.
fn why(e: russh_sftp::client::error::Error) -> String {
    match e {
        russh_sftp::client::error::Error::Status(status) if !status.error_message.is_empty() => {
            status.error_message
        }
        e => e.to_string(),
    }
}

/// `dir/name` on the server: `name` alone when the folder is the home one.
pub fn remote_path(dir: &str, name: &str) -> String {
    let given = dir.trim();
    let dir = given.trim_end_matches('/');
    if given.is_empty() || dir == "." {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// What Test connection found.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "SftpProbe")]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    /// The server's host key fingerprint, for the job to trust.
    pub host_key: String,
    /// The folder, as the server names it in full.
    pub dir: String,
    /// The job's backups there now.
    pub backups: u32,
}

/// Connect to `target` whatever its host key, sign in, and check that its
/// folder is there and takes a file.
pub async fn probe(target: &SftpTarget) -> Result<Probe, String> {
    let conn = connect(target, None).await?;
    let dir = if target.dir.trim().is_empty() {
        ".".to_string()
    } else {
        target.dir.trim().to_string()
    };
    let meta = conn
        .sftp
        .metadata(dir.clone())
        .await
        .map_err(|e| format!("Can't use the folder {dir}: {}", why(e)))?;
    if !meta.is_dir() {
        return Err(format!("{dir} isn't a folder."));
    }
    let test = remote_path(&target.dir, PROBE_FILE);
    let mut file = conn
        .sftp
        .create(test.clone())
        .await
        .map_err(|e| format!("Can't write in {dir}: {}", why(e)))?;
    let wrote = file.write_all(b"haruspex").await;
    let _ = file.shutdown().await;
    drop(file);
    let _ = conn.sftp.remove_file(test).await;
    wrote.map_err(|e| format!("Can't write in {dir}: {e}"))?;
    let full = conn
        .sftp
        .canonicalize(dir.clone())
        .await
        .unwrap_or(dir.clone());
    let backups = names(&conn, &target.dir).await?.len() as u32;
    Ok(Probe {
        host_key: conn.host_key.clone(),
        dir: full,
        backups,
    })
}

/// The job's backups in `dir`, oldest first.
async fn names(conn: &Connection, dir: &str) -> Result<Vec<String>, String> {
    let at = if dir.trim().is_empty() {
        "."
    } else {
        dir.trim()
    };
    let entries = conn
        .sftp
        .read_dir(at.to_string())
        .await
        .map_err(|e| format!("Can't read the folder {at}: {}", why(e)))?;
    let found = entries
        .filter(|e| e.file_type().is_file())
        .map(|e| e.file_name().to_string())
        .collect();
    Ok(super::job::oldest_first_of(found))
}

/// Connect to `target`, trusting only its host key.
async fn connect_trusted(target: &SftpTarget) -> Result<Connection, String> {
    let trust = target.host_key.as_deref().ok_or(
        "Click Test connection in the job's Back up section, so the job knows the server.",
    )?;
    connect(target, Some(trust)).await
}

/// The job's backups on `target`, newest first, each checked as a restore
/// would check it from its start. One that can't be read is left out and
/// logged. Each summary's `file` is the path on the server.
pub async fn list(target: &SftpTarget) -> Result<Vec<super::staged::Summary>, String> {
    use tokio::io::AsyncReadExt;
    let conn = connect_trusted(target).await?;
    let mut out = Vec::new();
    for name in names(&conn, &target.dir).await?.into_iter().rev() {
        let path = remote_path(&target.dir, &name);
        let read = async {
            let mut file = conn.sftp.open(path.clone()).await.map_err(why)?;
            let bytes = file.metadata().await.map_err(why)?.len();
            let mut start = Vec::with_capacity(super::MANIFEST_READ);
            (&mut file)
                .take(super::MANIFEST_READ as u64)
                .read_to_end(&mut start)
                .await
                .map_err(|e| e.to_string())?;
            super::staged::summary_of_start(path.clone(), start, bytes)
        };
        match read.await {
            Ok(summary) => out.push(summary),
            Err(e) => log::warn!("[backup] {name} on the server isn't listed: {e}"),
        }
    }
    Ok(out)
}

/// Download the job's backup `name` from `target` into `folder` here, as
/// `<name>.partial` renamed once it is whole. Anything else in `folder` goes
/// first: it holds one fetched backup at a time. The file.
pub async fn fetch(target: &SftpTarget, name: &str, folder: &Path) -> Result<PathBuf, String> {
    if !super::job::is_ours(name) {
        return Err(format!("{name} isn't a backup this job made."));
    }
    let conn = connect_trusted(target).await?;
    let _ = std::fs::remove_dir_all(folder);
    std::fs::create_dir_all(folder)
        .map_err(|e| format!("Can't create {}: {e}", folder.display()))?;
    let path = remote_path(&target.dir, name);
    let mut remote = conn
        .sftp
        .open(path.clone())
        .await
        .map_err(|e| format!("Can't open {path} on the server: {}", why(e)))?;
    let file = folder.join(name);
    let partial = super::with_suffix(&file, ".partial");
    let copied = async {
        let mut local = tokio::fs::File::create(&partial)
            .await
            .map_err(|e| format!("Can't create {}: {e}", partial.display()))?;
        tokio::io::copy(&mut remote, &mut local)
            .await
            .map_err(|e| format!("Can't download {path}: {e}"))?;
        local
            .sync_all()
            .await
            .map_err(|e| format!("Can't write {}: {e}", partial.display()))
    };
    if let Err(e) = copied.await {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    std::fs::rename(&partial, &file).map_err(|e| format!("Can't write {}: {e}", file.display()))?;
    Ok(file)
}

/// A backup on its way to the server.
pub struct SftpSink {
    rt: Handle,
    conn: Arc<Connection>,
    file: Option<RemoteFile>,
    buf: Vec<u8>,
    partial: String,
    path: String,
    written: u64,
}

impl SftpSink {
    fn send(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| std::io::Error::other("The backup on the server is closed."))?;
        let buf = std::mem::take(&mut self.buf);
        self.rt.block_on(file.write_all(&buf))?;
        self.written += buf.len() as u64;
        self.buf = buf;
        self.buf.clear();
        Ok(())
    }
}

impl Write for SftpSink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= WRITE_CHUNK {
            self.send()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.send()
    }
}

impl super::Sink for SftpSink {
    fn commit(mut self: Box<Self>) -> Result<u64, String> {
        self.send()
            .map_err(|e| format!("Can't write {}: {e}", self.partial))?;
        let mut file = self
            .file
            .take()
            .ok_or("The backup on the server is closed.")?;
        let (conn, partial, path) = (self.conn.clone(), self.partial.clone(), self.path.clone());
        self.rt.block_on(async {
            file.shutdown()
                .await
                .map_err(|e| format!("Can't write {partial}: {e}"))?;
            drop(file);
            let _ = conn.sftp.remove_file(path.clone()).await;
            conn.sftp
                .rename(partial.clone(), path.clone())
                .await
                .map_err(|e| format!("Can't name the backup {path}: {}", why(e)))
        })?;
        Ok(self.written)
    }
}

impl Drop for SftpSink {
    fn drop(&mut self) {
        let Some(file) = self.file.take() else {
            return;
        };
        let (conn, partial) = (self.conn.clone(), self.partial.clone());
        self.rt.block_on(async move {
            drop(file);
            let gone = tokio::time::timeout(
                Duration::from_secs(10),
                conn.sftp.remove_file(partial.clone()),
            );
            if !matches!(gone.await, Ok(Ok(()))) {
                log::warn!("[backup] couldn't remove the partial backup {partial} on the server");
            }
        });
    }
}

/// A connection to a backup job's SFTP server, for one run: write a backup,
/// then keep the newest few. Blocking: the job calls it off the async
/// threads, on a runtime's blocking pool.
pub struct SftpRun {
    rt: Handle,
    conn: Arc<Connection>,
    dir: String,
}

impl SftpRun {
    /// Connect to `target`, trusting only its host key.
    pub fn open(target: &SftpTarget) -> Result<Self, String> {
        let rt = Handle::try_current().map_err(|_| "Backups over SFTP need the app's runtime.")?;
        let conn = rt.block_on(connect_trusted(target))?;
        Ok(Self {
            rt,
            conn: Arc::new(conn),
            dir: target.dir.clone(),
        })
    }

    /// The path on the server a backup named `name` goes to.
    pub fn path(&self, name: &str) -> String {
        remote_path(&self.dir, name)
    }

    /// Start writing the backup `name`.
    pub fn create(&self, name: &str) -> Result<SftpSink, String> {
        let path = self.path(name);
        let partial = format!("{path}.partial");
        let file = self
            .rt
            .block_on(self.conn.sftp.create(partial.clone()))
            .map_err(|e| format!("Can't create {partial}: {}", why(e)))?;
        Ok(SftpSink {
            rt: self.rt.clone(),
            conn: self.conn.clone(),
            file: Some(file),
            buf: Vec::with_capacity(WRITE_CHUNK),
            partial,
            path,
            written: 0,
        })
    }

    /// The job's newest backup there, by its name.
    pub fn newest(&self) -> Result<Option<String>, String> {
        Ok(self.rt.block_on(names(&self.conn, &self.dir))?.pop())
    }

    /// Whether a backup named `name` is there already.
    pub fn exists(&self, name: &str) -> bool {
        self.rt
            .block_on(self.conn.sftp.try_exists(self.path(name)))
            .unwrap_or(false)
    }

    /// Remove the job's backups beyond the newest `keep`, oldest first, and
    /// name them.
    pub fn prune(&self, keep: u32) -> Result<Vec<String>, String> {
        self.rt.block_on(async {
            let ours = names(&self.conn, &self.dir).await?;
            let extra = ours.len().saturating_sub(keep.max(1) as usize);
            let mut removed = Vec::new();
            for name in ours.into_iter().take(extra) {
                match self
                    .conn
                    .sftp
                    .remove_file(remote_path(&self.dir, &name))
                    .await
                {
                    Ok(()) => removed.push(name),
                    Err(e) => log::warn!("[backup] couldn't remove the old backup {name}: {e}"),
                }
            }
            Ok(removed)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    #[test]
    fn remote_paths_join_the_folder_and_the_name() {
        assert_eq!(remote_path("", "b.tar.gz"), "b.tar.gz");
        assert_eq!(remote_path(" . ", "b.tar.gz"), "b.tar.gz");
        assert_eq!(remote_path("backups/", "b.tar.gz"), "backups/b.tar.gz");
        assert_eq!(remote_path("/srv/b", "b.tar.gz"), "/srv/b/b.tar.gz");
        assert_eq!(remote_path("/", "b.tar.gz"), "/b.tar.gz");
    }

    /// A private OpenSSH server on 127.0.0.1, serving this user, with a new
    /// host key and client key. `None` where there is no `sshd` to run.
    struct Sshd {
        child: Child,
        port: u16,
        key: PathBuf,
        host_pub: PathBuf,
        _dir: tempfile::TempDir,
    }

    impl Drop for Sshd {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn sshd() -> Option<Sshd> {
        let bin = ["/usr/sbin/sshd", "/usr/bin/sshd"]
            .into_iter()
            .find(|p| Path::new(p).exists())?;
        let dir = tempfile::tempdir().ok()?;
        let keygen = |file: &Path| {
            Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(file)
                .status()
                .ok()
                .filter(|s| s.success())
        };
        let host = dir.path().join("host");
        let key = dir.path().join("client");
        keygen(&host)?;
        keygen(&key)?;
        std::fs::copy(
            key.with_extension("pub"),
            dir.path().join("authorized_keys"),
        )
        .ok()?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .ok()?
            .local_addr()
            .ok()?
            .port();
        let config = dir.path().join("sshd_config");
        std::fs::write(
            &config,
            format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile {}\n\
                 AuthorizedKeysFile {}\nStrictModes no\nUsePAM no\nPasswordAuthentication no\n\
                 Subsystem sftp internal-sftp\n",
                host.display(),
                dir.path().join("pid").display(),
                dir.path().join("authorized_keys").display(),
            ),
        )
        .ok()?;
        let child = Command::new(bin)
            .args(["-D", "-e", "-f"])
            .arg(&config)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        for _ in 0..50 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return Some(Sshd {
                    child,
                    port,
                    key,
                    host_pub: host.with_extension("pub"),
                    _dir: dir,
                });
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }

    fn fingerprint(public: &Path) -> String {
        let out = Command::new("ssh-keygen")
            .args(["-l", "-E", "sha256", "-f"])
            .arg(public)
            .output()
            .unwrap();
        String::from_utf8(out.stdout)
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .to_string()
    }

    fn target(sshd: &Sshd, dir: &Path, host_key: Option<String>) -> SftpTarget {
        SftpTarget {
            host: "127.0.0.1".into(),
            port: sshd.port,
            user: whoami(),
            dir: dir.display().to_string(),
            key_file: sshd.key.clone(),
            key_passphrase: None,
            host_key,
        }
    }

    fn whoami() -> String {
        std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .unwrap_or_else(|_| "root".into())
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        out.sort();
        out
    }

    /// Test connection, a backup over SFTP that keeps the newest one, one
    /// refused for a changed host key, and a stopped one that leaves nothing.
    #[test]
    fn backs_up_over_sftp_to_a_real_server() {
        use haruspex_core::job_backup::{BackupRequest, BackupTarget, JobBackupHost};
        let Some(sshd) = sshd() else {
            eprintln!("no sshd here: skipped");
            return;
        };
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let out = tempfile::tempdir().unwrap();
        std::fs::write(
            out.path().join("haruspex-backup-20200101-000000.tar.gz"),
            b"x",
        )
        .unwrap();
        std::fs::write(out.path().join("notes.txt"), b"mine").unwrap();
        let expected = fingerprint(&sshd.host_pub);

        let probe = rt
            .block_on(probe(&target(&sshd, out.path(), None)))
            .unwrap();
        assert_eq!(probe.host_key, expected);
        assert_eq!(probe.backups, 1);
        assert_eq!(
            names_in(out.path()),
            ["haruspex-backup-20200101-000000.tar.gz", "notes.txt"]
        );

        let data = tempfile::tempdir().unwrap();
        let db = crate::db::InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
        db.user().create_conversation("c1", "Sent").unwrap();
        let host = super::super::job::OsBackupHost::new(data.path(), db);
        let request = |host_key: Option<String>| BackupRequest {
            target: BackupTarget::Sftp(target(&sshd, out.path(), host_key)),
            user_id: None,
            keep: 1,
            with_models: false,
            passphrase: None,
            encrypt: false,
            own_run: None,
        };
        let done = rt.spawn_blocking({
            let (host, request) = (host, request(Some(expected.clone())));
            move || {
                let done = host.back_up(&request, Arc::default());
                (host, done)
            }
        });
        let (host, done) = rt.block_on(done).unwrap();
        let done = done.unwrap();
        assert_eq!(done.removed, ["haruspex-backup-20200101-000000.tar.gz"]);
        assert_eq!(
            done.place,
            Some(format!("{}@127.0.0.1:{}", whoami(), sshd.port))
        );
        let name = done
            .file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(names_in(out.path()), [name.clone(), "notes.txt".into()]);
        let sent = out.path().join(&name);
        assert_eq!(std::fs::metadata(&sent).unwrap().len(), done.bytes);
        assert!(
            !super::super::read_manifest(&sent, None)
                .unwrap()
                .with_models
        );
        // Nothing was left in the data folder on the way.
        assert!(!names_in(data.path())
            .iter()
            .any(|n| n.ends_with(".partial")));

        let host = std::sync::Arc::new(host);
        let refused = rt
            .block_on(rt.spawn_blocking({
                let (host, request) = (host.clone(), request(Some("SHA256:other".into())));
                move || host.back_up(&request, Arc::default())
            }))
            .unwrap()
            .unwrap_err();
        assert!(refused.contains("different host key"), "{refused}");

        let stopped = rt
            .block_on(rt.spawn_blocking({
                let (host, request) = (host.clone(), request(Some(expected.clone())));
                move || host.back_up(&request, Arc::new(std::sync::atomic::AtomicBool::new(true)))
            }))
            .unwrap()
            .unwrap_err();
        assert_eq!(stopped, super::super::STOPPED);
        assert_eq!(names_in(out.path()), [name.clone(), "notes.txt".into()]);

        // The server's backups are listed from their start, and one comes
        // back here to restore.
        let trusted = target(&sshd, out.path(), Some(expected.clone()));
        let listed = rt.block_on(list(&trusted)).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].file, remote_path(&trusted.dir, &name));
        assert_eq!(listed[0].bytes, done.bytes);
        let wrong = SftpTarget {
            host_key: Some("SHA256:other".into()),
            ..trusted.clone()
        };
        assert!(rt
            .block_on(list(&wrong))
            .unwrap_err()
            .contains("different host key"));
        assert!(rt
            .block_on(fetch(&trusted, "../notes.txt", Path::new("/nowhere")))
            .unwrap_err()
            .contains("isn't a backup"));

        let here = tempfile::tempdir().unwrap();
        let db = crate::db::InstanceDb::open(&here.path().join(super::super::DATABASE)).unwrap();
        db.user().create_conversation("c1", "Here now").unwrap();
        drop(db);
        let folder = super::super::staged::downloads(here.path());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("stale.tar.gz"), b"x").unwrap();
        let fetched = rt.block_on(fetch(&trusted, &name, &folder)).unwrap();
        assert_eq!(names_in(&folder), std::slice::from_ref(&name));
        assert_eq!(std::fs::metadata(&fetched).unwrap().len(), done.bytes);
        super::super::staged::stage(here.path(), &fetched, None).unwrap();
        let outcome = super::super::staged::run_staged(here.path()).unwrap();
        assert_eq!(outcome.error, None);
        let db = crate::db::InstanceDb::open(&here.path().join(super::super::DATABASE)).unwrap();
        assert_eq!(db.user().list_conversations().unwrap()[0].title, "Sent");
        assert!(!folder.exists());
    }
}
