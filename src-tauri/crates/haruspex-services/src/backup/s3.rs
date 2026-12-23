//! Backups in a bucket of S3-compatible object storage, with an access key:
//! the backup job's third target ([`haruspex_core::job_backup::S3Target`]).
//! AWS, Backblaze B2, Cloudflare R2, Wasabi, MinIO and Garage all speak it.
//!
//! The archive streams to the bucket as a multipart upload, in parts of
//! [`PART`], so a backup needs no room here beyond the database's copy and
//! one part in memory. The object appears only once the upload completes;
//! a failed or stopped backup aborts it, which leaves nothing. Requests are
//! signed by `rusty-s3` and sent by `reqwest`, through Settings → Network's
//! proxy.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use haruspex_core::job_backup::S3Target;
use rusty_s3::actions::{CreateMultipartUpload, ListObjectsV2, ListObjectsV2Response, S3Action};
use rusty_s3::{Credentials, UrlStyle};
use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::runtime::Handle;

use crate::proxy::ProxyConfig;

/// How long each signed request stays good.
const SIGNED_FOR: Duration = Duration::from_secs(60 * 60);
/// How long connecting may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a request may wait for the next bytes before it gives up.
const READ_TIMEOUT: Duration = Duration::from_secs(120);
/// The archive is uploaded in parts this big. S3 takes at most 10,000 parts
/// to an object, so this allows backups up to about 320 GB.
#[cfg(not(test))]
pub const PART: usize = 32 * 1024 * 1024;
/// S3's smallest part but the last, so a test's backup takes several.
#[cfg(test)]
pub const PART: usize = 5 * 1024 * 1024;
/// The most parts one object may have.
const MAX_PARTS: usize = 10_000;
/// How many times a part is sent before the backup gives up.
const PART_TRIES: u32 = 3;
/// What Test connection writes, and removes, to check the bucket.
const PROBE_FILE: &str = ".haruspex-write-test.partial";

/// A bucket, its credentials and the client that reaches it.
pub struct Bucket {
    http: reqwest::Client,
    bucket: rusty_s3::Bucket,
    creds: Credentials,
    /// `prefix` with a `/` after it, or empty.
    prefix: String,
    host: String,
}

/// `haruspex/`, from what the user typed: no `/` before it, one after it.
fn folder_prefix(prefix: &str) -> String {
    let p = prefix.trim().trim_matches('/');
    if p.is_empty() {
        String::new()
    } else {
        format!("{p}/")
    }
}

/// An error and its causes, which is where reqwest says what went wrong.
fn chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        out.push_str(": ");
        out.push_str(&c.to_string());
        cause = c.source();
    }
    out
}

/// A reqwest error and its causes, without the URL it was for.
fn plain(e: reqwest::Error) -> String {
    chain(&e.without_url())
}

/// Code and Message from an S3 error's XML body.
fn error_parts(body: &str) -> (Option<&str>, Option<&str>) {
    let tag = |name: &str| {
        let open = format!("<{name}>");
        let start = body.find(&open)? + open.len();
        let end = body[start..].find("</")? + start;
        Some(body[start..end].trim())
    };
    (tag("Code"), tag("Message"))
}

impl Bucket {
    pub fn new(target: &S3Target, proxy: Option<&ProxyConfig>) -> Result<Self, String> {
        let endpoint = reqwest::Url::parse(target.endpoint.trim())
            .map_err(|e| format!("{} isn't an address: {e}", target.endpoint))?;
        let host = match (endpoint.host_str(), endpoint.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (h, _) => h.unwrap_or_default().to_string(),
        };
        // AWS wants the bucket in the host name; most others take it in the
        // path, and AWS still does for a name with a dot.
        let aws = endpoint
            .host_str()
            .is_some_and(|h| h.ends_with(".amazonaws.com"));
        let style = if aws && !target.bucket.contains('.') {
            UrlStyle::VirtualHost
        } else {
            UrlStyle::Path
        };
        let bucket = rusty_s3::Bucket::new(
            endpoint,
            style,
            target.bucket.trim().to_string(),
            target.region.trim().to_string(),
        )
        .map_err(|e| format!("Can't use the bucket {}: {e}", target.bucket))?;
        let http = crate::proxy::apply_proxy(
            reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(READ_TIMEOUT),
            proxy,
        )?
        .build()
        .map_err(|e| format!("Can't make an HTTP client: {e}"))?;
        Ok(Self {
            http,
            bucket,
            creds: Credentials::new(target.access_key.trim(), target.secret_key.trim()),
            prefix: folder_prefix(&target.prefix),
            host,
        })
    }

    /// The object a backup named `name` is kept as.
    pub fn key(&self, name: &str) -> String {
        format!("{}{name}", self.prefix)
    }

    /// Send `req`, and turn an error answer into a sentence.
    async fn send(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response, String> {
        // A signed URL lets whoever has it do what it was signed for, for
        // an hour: it never goes into a message.
        let res = req
            .send()
            .await
            .map_err(|e| format!("Can't reach {}: {}", self.host, plain(e)))?;
        if res.status().is_success() {
            return Ok(res);
        }
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        Err(self.why(status, &body))
    }

    fn why(&self, status: reqwest::StatusCode, body: &str) -> String {
        let bucket = self.bucket.name();
        match error_parts(body) {
            (Some("NoSuchBucket"), _) => format!("{} has no bucket {bucket}.", self.host),
            (Some("InvalidAccessKeyId"), _) => "The service doesn't know the Access key.".into(),
            (Some("SignatureDoesNotMatch"), _) => {
                "The Secret key doesn't match the Access key.".into()
            }
            (Some("AccessDenied"), _) => format!(
                "The access key isn't allowed to do this in {bucket}. It needs to list, read, \
                 write and delete objects there."
            ),
            (_, Some(message)) if !message.is_empty() => {
                format!("{} said: {message} ({status})", self.host)
            }
            (Some(code), _) => format!("{} said {code} ({status}).", self.host),
            _ => format!("{} answered {status}.", self.host),
        }
    }

    /// The job's backups in the bucket, oldest first, with their sizes.
    pub async fn backups(&self) -> Result<Vec<(String, u64)>, String> {
        let mut found = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut list = ListObjectsV2::new(&self.bucket, Some(&self.creds));
            if !self.prefix.is_empty() {
                list.with_prefix(self.prefix.as_str());
            }
            // Only what is in the folder itself, not in one inside it.
            list.with_delimiter("/");
            if let Some(token) = &token {
                list.with_continuation_token(token.as_str());
            }
            let url = list.sign(SIGNED_FOR);
            let body = self
                .send(self.http.get(url))
                .await?
                .text()
                .await
                .map_err(|e| {
                    format!(
                        "Can't read the list of {}: {}",
                        self.bucket.name(),
                        plain(e)
                    )
                })?;
            let page: ListObjectsV2Response = ListObjectsV2::parse_response(&body)
                .map_err(|e| format!("Can't read the list of {}: {e}", self.bucket.name()))?;
            for object in page.contents {
                if let Some(name) = object.key.strip_prefix(&self.prefix) {
                    if super::job::is_ours(name) {
                        found.push((name.to_string(), object.size.unwrap_or(0)));
                    }
                }
            }
            match page.next_continuation_token {
                Some(next) if !next.is_empty() => token = Some(next),
                _ => break,
            }
        }
        let sizes: std::collections::HashMap<String, u64> = found.iter().cloned().collect();
        let names = super::job::oldest_first_of(found.into_iter().map(|(n, _)| n).collect());
        Ok(names
            .into_iter()
            .map(|n| {
                let size = sizes.get(&n).copied().unwrap_or(0);
                (n, size)
            })
            .collect())
    }

    async fn put(&self, key: &str, body: Vec<u8>) -> Result<(), String> {
        let url = self
            .bucket
            .put_object(Some(&self.creds), key)
            .sign(SIGNED_FOR);
        self.send(self.http.put(url).body(body)).await.map(drop)
    }

    async fn delete(&self, key: &str) -> Result<(), String> {
        let url = self
            .bucket
            .delete_object(Some(&self.creds), key)
            .sign(SIGNED_FOR);
        self.send(self.http.delete(url)).await.map(drop)
    }

    /// The object `key`, from its start; `first` bytes of it when given.
    async fn get(&self, key: &str, first: Option<usize>) -> Result<reqwest::Response, String> {
        let url = self
            .bucket
            .get_object(Some(&self.creds), key)
            .sign(SIGNED_FOR);
        let mut req = self.http.get(url);
        if let Some(n) = first {
            req = req.header(reqwest::header::RANGE, format!("bytes=0-{}", n - 1));
        }
        self.send(req).await
    }

    async fn start_upload(&self, key: &str) -> Result<String, String> {
        let url = self
            .bucket
            .create_multipart_upload(Some(&self.creds), key)
            .sign(SIGNED_FOR);
        let body = self
            .send(self.http.post(url))
            .await?
            .text()
            .await
            .map_err(|e| format!("Can't start the upload: {}", plain(e)))?;
        let started = CreateMultipartUpload::parse_response(&body)
            .map_err(|e| format!("Can't start the upload: {e}"))?;
        Ok(started.upload_id().to_string())
    }

    /// Send part `number` (from 1) of an upload; its ETag.
    async fn upload_part(
        &self,
        key: &str,
        upload: &str,
        number: u16,
        body: &[u8],
    ) -> Result<String, String> {
        let mut last = String::new();
        for attempt in 0..PART_TRIES {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(2u64.pow(attempt))).await;
            }
            let url = self
                .bucket
                .upload_part(Some(&self.creds), key, number, upload)
                .sign(SIGNED_FOR);
            match self.send(self.http.put(url).body(body.to_vec())).await {
                Ok(res) => {
                    return res
                        .headers()
                        .get(reqwest::header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(String::from)
                        .ok_or_else(|| format!("{} didn't confirm part {number}.", self.host));
                }
                Err(e) => {
                    log::warn!("[backup] part {number} failed (try {}): {e}", attempt + 1);
                    last = e;
                }
            }
        }
        Err(last)
    }

    async fn complete_upload(
        &self,
        key: &str,
        upload: &str,
        etags: &[String],
    ) -> Result<(), String> {
        let action = self.bucket.complete_multipart_upload(
            Some(&self.creds),
            key,
            upload,
            etags.iter().map(String::as_str),
        );
        let url = action.sign(SIGNED_FOR);
        let res = self.send(self.http.post(url).body(action.body())).await?;
        // S3 can answer 200 and still fail: the error is in the body then.
        let body = res.text().await.unwrap_or_default();
        if body.contains("<Error>") {
            return Err(self.why(reqwest::StatusCode::OK, &body));
        }
        Ok(())
    }

    async fn abort_upload(&self, key: &str, upload: &str) -> Result<(), String> {
        let url = self
            .bucket
            .abort_multipart_upload(Some(&self.creds), key, upload)
            .sign(SIGNED_FOR);
        self.send(self.http.delete(url)).await.map(drop)
    }
}

/// What Test connection found.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "S3Probe")]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    /// `bucket/prefix on host`.
    pub place: String,
    /// The job's backups there now.
    pub backups: u32,
}

/// Sign in to `target`, list its folder, and check that it takes a file.
pub async fn probe(target: &S3Target, proxy: Option<&ProxyConfig>) -> Result<Probe, String> {
    let bucket = Bucket::new(target, proxy)?;
    let backups = bucket.backups().await?.len() as u32;
    let test = bucket.key(PROBE_FILE);
    bucket
        .put(&test, b"haruspex".to_vec())
        .await
        .map_err(|e| format!("Can't write in {}: {e}", target.place()))?;
    if let Err(e) = bucket.delete(&test).await {
        return Err(format!(
            "Can't remove {test} from {}: {e} Backups past Keep wouldn't be removed either.",
            bucket.bucket.name()
        ));
    }
    Ok(Probe {
        place: target.place(),
        backups,
    })
}

/// The job's backups in `target`'s folder, newest first, each checked as a
/// restore would check it from its start. One that can't be read is left
/// out and logged. Each summary's `file` is the object's key.
pub async fn list(
    target: &S3Target,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<super::staged::Summary>, String> {
    let bucket = Bucket::new(target, proxy)?;
    let mut out = Vec::new();
    for (name, bytes) in bucket.backups().await?.into_iter().rev() {
        let key = bucket.key(&name);
        let read = async {
            let start = bucket
                .get(&key, Some(super::MANIFEST_READ))
                .await?
                .bytes()
                .await
                .map_err(plain)?;
            super::staged::summary_of_start(key.clone(), start.to_vec(), bytes)
        };
        match read.await {
            Ok(summary) => out.push(summary),
            Err(e) => log::warn!("[backup] {name} in the bucket isn't listed: {e}"),
        }
    }
    Ok(out)
}

/// Download the job's backup `name` from `target` into `folder` here, as
/// `<name>.partial` renamed once it is whole. Anything else in `folder` goes
/// first: it holds one fetched backup at a time. The file.
pub async fn fetch(
    target: &S3Target,
    proxy: Option<&ProxyConfig>,
    name: &str,
    folder: &Path,
) -> Result<PathBuf, String> {
    if !super::job::is_ours(name) {
        return Err(format!("{name} isn't a backup this job made."));
    }
    let bucket = Bucket::new(target, proxy)?;
    let key = bucket.key(name);
    let mut res = bucket
        .get(&key, None)
        .await
        .map_err(|e| format!("Can't download {key}: {e}"))?;
    let _ = std::fs::remove_dir_all(folder);
    std::fs::create_dir_all(folder)
        .map_err(|e| format!("Can't create {}: {e}", folder.display()))?;
    let file = folder.join(name);
    let partial = super::with_suffix(&file, ".partial");
    let copied = async {
        let mut local = tokio::fs::File::create(&partial)
            .await
            .map_err(|e| format!("Can't create {}: {e}", partial.display()))?;
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|e| format!("Can't download {key}: {}", plain(e)))?
        {
            local
                .write_all(&chunk)
                .await
                .map_err(|e| format!("Can't write {}: {e}", partial.display()))?;
        }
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

/// A backup on its way to the bucket, as a multipart upload.
pub struct S3Sink {
    rt: Handle,
    bucket: Arc<Bucket>,
    key: String,
    /// The upload; `None` once it is completed or aborted.
    upload: Option<String>,
    etags: Vec<String>,
    buf: Vec<u8>,
    written: u64,
}

impl S3Sink {
    fn send_part(&mut self) -> std::io::Result<()> {
        let upload = self
            .upload
            .clone()
            .ok_or_else(|| std::io::Error::other("The upload is closed."))?;
        if self.etags.len() >= MAX_PARTS {
            return Err(std::io::Error::other(
                "The backup is too big for one object in the bucket.",
            ));
        }
        let number = self.etags.len() as u16 + 1;
        let etag = self
            .rt
            .block_on(
                self.bucket
                    .upload_part(&self.key, &upload, number, &self.buf),
            )
            .map_err(std::io::Error::other)?;
        self.etags.push(etag);
        self.written += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }
}

impl Write for S3Sink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let room = PART - self.buf.len();
        let take = data.len().min(room);
        self.buf.extend_from_slice(&data[..take]);
        if self.buf.len() >= PART {
            self.send_part()?;
        }
        Ok(take)
    }

    /// Parts go when they are full: every part but the last has to be at
    /// least 5 MiB.
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl super::Sink for S3Sink {
    fn commit(mut self: Box<Self>) -> Result<u64, String> {
        if !self.buf.is_empty() || self.etags.is_empty() {
            self.send_part()
                .map_err(|e| format!("Can't upload {}: {e}", self.key))?;
        }
        let upload = self.upload.clone().ok_or("The upload is closed.")?;
        self.rt
            .block_on(self.bucket.complete_upload(&self.key, &upload, &self.etags))
            .map_err(|e| format!("Can't finish uploading {}: {e}", self.key))?;
        self.upload = None;
        Ok(self.written)
    }
}

impl Drop for S3Sink {
    fn drop(&mut self) {
        let Some(upload) = self.upload.take() else {
            return;
        };
        let (bucket, key) = (self.bucket.clone(), self.key.clone());
        self.rt.block_on(async move {
            let gone =
                tokio::time::timeout(Duration::from_secs(20), bucket.abort_upload(&key, &upload));
            if !matches!(gone.await, Ok(Ok(()))) {
                log::warn!(
                    "[backup] couldn't abort the upload of {key}; the bucket may keep its parts"
                );
            }
        });
    }
}

/// A bucket for one backup job run: write a backup, then keep the newest
/// few. Blocking: the job calls it off the async threads, on a runtime's
/// blocking pool.
pub struct S3Run {
    rt: Handle,
    bucket: Arc<Bucket>,
    /// The job's backups when the run began.
    names: Vec<String>,
}

impl S3Run {
    /// Reach `target` and list what is there.
    pub fn open(target: &S3Target, proxy: Option<&ProxyConfig>) -> Result<Self, String> {
        let rt = Handle::try_current().map_err(|_| "Backups to S3 need the app's runtime.")?;
        let bucket = Bucket::new(target, proxy)?;
        let names = rt
            .block_on(bucket.backups())?
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        Ok(Self {
            rt,
            bucket: Arc::new(bucket),
            names,
        })
    }

    /// The key a backup named `name` is kept as.
    pub fn key(&self, name: &str) -> String {
        self.bucket.key(name)
    }

    /// The job's newest backup when the run began, by its name.
    pub fn newest(&self) -> Option<&str> {
        self.names.last().map(String::as_str)
    }

    /// Whether a backup named `name` was there when the run began.
    pub fn exists(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }

    /// Start uploading the backup `name`.
    pub fn create(&self, name: &str) -> Result<S3Sink, String> {
        let key = self.key(name);
        let upload = self
            .rt
            .block_on(self.bucket.start_upload(&key))
            .map_err(|e| format!("Can't start uploading {key}: {e}"))?;
        Ok(S3Sink {
            rt: self.rt.clone(),
            bucket: self.bucket.clone(),
            key,
            upload: Some(upload),
            etags: Vec::new(),
            buf: Vec::with_capacity(PART),
            written: 0,
        })
    }

    /// Remove the job's backups beyond the newest `keep`, oldest first, and
    /// name them.
    pub fn prune(&self, keep: u32) -> Result<Vec<String>, String> {
        self.rt.block_on(async {
            let ours = self.bucket.backups().await?;
            let extra = ours.len().saturating_sub(keep.max(1) as usize);
            let mut removed = Vec::new();
            for (name, _) in ours.into_iter().take(extra) {
                match self.bucket.delete(&self.bucket.key(&name)).await {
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

    #[test]
    fn a_prefix_is_a_folder_with_one_slash_after_it() {
        assert_eq!(folder_prefix(""), "");
        assert_eq!(folder_prefix(" / "), "");
        assert_eq!(folder_prefix("haruspex"), "haruspex/");
        assert_eq!(folder_prefix("/a/b/"), "a/b/");
    }

    #[test]
    fn an_error_body_gives_its_code_and_message() {
        let body = "<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code>\
                    <Message>The key does not exist.</Message></Error>";
        assert_eq!(
            error_parts(body),
            (Some("NoSuchKey"), Some("The key does not exist."))
        );
        assert_eq!(error_parts("nothing"), (None, None));
    }

    const ACCESS: &str = "AKTEST";
    const SECRET: &str = "secret-test-key";

    /// An S3 server on 127.0.0.1 keeping its buckets as folders in `root`,
    /// for the life of `rt`. Its port.
    fn s3_server(rt: &tokio::runtime::Runtime, root: &Path) -> u16 {
        use hyper_util::rt::{TokioExecutor, TokioIo};
        use hyper_util::server::conn::auto::Builder;
        let fs = s3s_fs::FileSystem::new(root).unwrap();
        let mut b = s3s::service::S3ServiceBuilder::new(fs);
        b.set_auth(s3s::auth::SimpleAuth::from_single(ACCESS, SECRET));
        let service = b.build();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        rt.spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let service = service.clone();
                tokio::spawn(async move {
                    let _ = Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(socket), service)
                        .await;
                });
            }
        });
        port
    }

    fn target(port: u16) -> S3Target {
        S3Target {
            endpoint: format!("http://127.0.0.1:{port}"),
            region: "us-east-1".into(),
            bucket: "bkt".into(),
            prefix: "/haruspex".into(),
            access_key: ACCESS.into(),
            secret_key: SECRET.into(),
        }
    }

    /// Bytes that don't compress, so the archive takes several parts.
    fn noise(len: usize) -> Vec<u8> {
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    /// Every file under `dir`, relative to it, bar the test server's notes
    /// on objects, which it keeps after they are deleted.
    fn files_under(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    todo.push(e.path());
                } else {
                    let rel = e.path().strip_prefix(dir).unwrap().to_owned();
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    if !rel.starts_with(".bucket-") {
                        out.push(rel);
                    }
                }
            }
        }
        out.sort();
        out
    }

    /// Test connection, a backup in several parts that keeps the newest one,
    /// listing and fetching it to restore, refusals for a wrong key and a
    /// missing bucket, and a stopped backup that leaves nothing.
    #[test]
    fn backs_up_to_an_s3_bucket() {
        use haruspex_core::job_backup::{BackupRequest, BackupTarget, JobBackupHost};
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("bkt")).unwrap();
        let port = s3_server(&rt, root.path());
        let t = target(port);
        let bucket = Bucket::new(&t, None).unwrap();
        let old = "haruspex-backup-20200101-000000.tar.gz";
        for key in [
            bucket.key(old),
            bucket.key("notes.txt"),
            "haruspex/deeper/haruspex-backup-20200101-000000.tar.gz".into(),
            "haruspex-backup-20200101-000000.tar.gz".into(),
        ] {
            rt.block_on(bucket.put(&key, b"x".to_vec())).unwrap();
        }
        let before = files_under(root.path());

        let found = rt.block_on(probe(&t, None)).unwrap();
        assert_eq!(found.backups, 1);
        assert_eq!(found.place, format!("bkt/haruspex on 127.0.0.1:{port}"));
        assert_eq!(files_under(root.path()), before);
        let wrong = S3Target {
            secret_key: "nope".into(),
            ..t.clone()
        };
        let e = rt.block_on(probe(&wrong, None)).unwrap_err();
        assert!(e.contains("Secret key"), "{e}");
        let gone = S3Target {
            bucket: "gone".into(),
            ..t.clone()
        };
        let e = rt.block_on(probe(&gone, None)).unwrap_err();
        assert!(e.contains("no bucket gone"), "{e}");
        let nowhere = S3Target {
            endpoint: "http://127.0.0.1:1".into(),
            ..t.clone()
        };
        let e = rt.block_on(probe(&nowhere, None)).unwrap_err();
        assert!(e.starts_with("Can't reach 127.0.0.1:1:"), "{e}");
        assert!(!e.contains("Signature") && !e.contains(ACCESS), "{e}");

        let data = tempfile::tempdir().unwrap();
        let db = crate::db::InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
        db.user().create_conversation("c1", "Sent").unwrap();
        std::fs::create_dir(data.path().join("notebooks")).unwrap();
        std::fs::write(data.path().join("notebooks/noise.bin"), noise(12 << 20)).unwrap();
        let host = Arc::new(super::super::job::OsBackupHost::new(data.path(), db));
        let request = |target: S3Target| BackupRequest {
            target: BackupTarget::S3(target),
            user_id: None,
            keep: 1,
            with_models: false,
            passphrase: None,
            encrypt: false,
            own_run: None,
        };
        let back_up = |target: S3Target, stop: bool| {
            let host = host.clone();
            let request = request(target);
            rt.block_on(rt.spawn_blocking(move || {
                host.back_up(&request, Arc::new(std::sync::atomic::AtomicBool::new(stop)))
            }))
            .unwrap()
        };
        let done = back_up(t.clone(), false).unwrap();
        assert_eq!(done.removed, [old]);
        assert_eq!(done.place, Some(t.place()));
        assert!(done.bytes > 2 * PART as u64, "{} bytes", done.bytes);
        let name = done
            .file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let backups = rt.block_on(bucket.backups()).unwrap();
        assert_eq!(backups, [(name.clone(), done.bytes)]);
        // Nothing was left in the data folder or the bucket on the way.
        assert!(!files_under(data.path())
            .iter()
            .any(|n| n.ends_with(".partial")));
        let after = files_under(root.path());
        assert!(after.iter().all(|f| !f.contains("upload")), "{after:?}");
        assert!(after.contains(&"bkt/haruspex/notes.txt".to_string()));
        assert!(after.contains(&"bkt/haruspex-backup-20200101-000000.tar.gz".to_string()));

        let e = back_up(wrong.clone(), false).unwrap_err();
        assert!(e.contains("Secret key"), "{e}");
        let e = back_up(t.clone(), true).unwrap_err();
        assert_eq!(e, super::super::STOPPED);
        assert_eq!(files_under(root.path()), after);

        // Listed from its start, and fetched to restore.
        let listed = rt.block_on(list(&t, None)).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].file, format!("haruspex/{name}"));
        assert_eq!(listed[0].bytes, done.bytes);
        assert!(rt
            .block_on(fetch(&t, None, "../notes.txt", Path::new("/nowhere")))
            .unwrap_err()
            .contains("isn't a backup"));
        let here = tempfile::tempdir().unwrap();
        let db = crate::db::InstanceDb::open(&here.path().join(super::super::DATABASE)).unwrap();
        db.user().create_conversation("c1", "Here now").unwrap();
        drop(db);
        let folder = super::super::staged::downloads(here.path());
        let fetched = rt.block_on(fetch(&t, None, &name, &folder)).unwrap();
        assert_eq!(std::fs::metadata(&fetched).unwrap().len(), done.bytes);
        super::super::staged::stage(here.path(), &fetched, None).unwrap();
        let outcome = super::super::staged::run_staged(here.path()).unwrap();
        assert_eq!(outcome.error, None);
        let db = crate::db::InstanceDb::open(&here.path().join(super::super::DATABASE)).unwrap();
        assert_eq!(db.user().list_conversations().unwrap()[0].title, "Sent");
        assert_eq!(
            std::fs::read(here.path().join("notebooks/noise.bin"))
                .unwrap()
                .len(),
            12 << 20
        );
        assert!(!folder.exists());
    }
}
