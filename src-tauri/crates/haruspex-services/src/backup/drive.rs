//! Backups in a folder of the user's Google Drive: the backup job's fourth
//! target ([`haruspex_core::job_backup::DriveTarget`]).
//!
//! The job signs in with the user's own Google Cloud client, the desktop
//! client the Google Workspace card uses or one from a client file, asking
//! only for `drive.file`: Haruspex sees the files it made and nothing else.
//! Google holds each client to its own daily quota, which is why there is no
//! client of Haruspex's own (see `dav/google.rs`).
//!
//! The archive streams up as a resumable upload in chunks of [`CHUNK`], so a
//! backup needs no room here beyond the database's copy and one chunk in
//! memory. A chunk that fails is resent from where Google says it got to.
//! The file appears only when the last chunk lands; a failed or stopped
//! backup cancels the upload, which leaves nothing. Old backups past Keep go
//! to Drive's trash. Requests go through Settings → Network's proxy.
//!
//! An upload's session address takes chunks with no other credential, so,
//! like the token, it never goes into a message.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use haruspex_core::job_backup::DriveTarget;
use serde::Serialize;
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use crate::loopback::{self, Redirect};
use crate::proxy::ProxyConfig;
use crate::sync_util::LockExt;

/// What the sign-in asks for: the files Haruspex makes, and nothing else.
pub const SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
/// How long connecting may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a request may wait for the next bytes before it gives up.
const READ_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the browser consent may take.
const CONSENT_TIMEOUT: Duration = Duration::from_secs(300);
/// An access token lasts an hour; a new one is fetched before then.
const TOKEN_LIFE: Duration = Duration::from_secs(45 * 60);
/// The archive is uploaded in chunks this big. Every chunk but the last has
/// to be a multiple of 256 KiB.
#[cfg(not(test))]
pub const CHUNK: usize = 32 * 1024 * 1024;
/// Two of Google's 256 KiB steps, so a test can break one mid-chunk.
#[cfg(test)]
pub const CHUNK: usize = 512 * 1024;
/// How many times a chunk is sent before the backup gives up.
const CHUNK_TRIES: u32 = 4;
/// What Test connection writes, and removes, to check the folder.
const PROBE_FILE: &str = ".haruspex-write-test.partial";
const FOLDER_TYPE: &str = "application/vnd.google-apps.folder";

/// Where Google answers. Tests point it at a server of their own.
#[derive(Clone, Debug)]
pub struct Google {
    pub auth: String,
    pub token: String,
    pub api: String,
    pub upload: String,
}

impl Default for Google {
    fn default() -> Self {
        Self {
            auth: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            api: "https://www.googleapis.com/drive/v3".into(),
            upload: "https://www.googleapis.com/upload/drive/v3".into(),
        }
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

/// A reqwest error and its causes, without the address it was for.
fn plain(e: reqwest::Error) -> String {
    chain(&e.without_url())
}

fn http(proxy: Option<&ProxyConfig>) -> Result<reqwest::Client, String> {
    crate::proxy::apply_proxy(
        reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT),
        proxy,
    )?
    .build()
    .map_err(|e| format!("Can't make an HTTP client: {e}"))
}

/// The sentence for a refused sign-in or token refresh, from the OAuth
/// error's code.
fn token_error(status: reqwest::StatusCode, body: &str) -> String {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    match parsed.get("error").and_then(Value::as_str) {
        Some("invalid_grant") => "Google refused the saved sign-in. Sign in to Google again in \
             the job's Back up section."
            .into(),
        Some("invalid_client" | "unauthorized_client") => {
            "Google doesn't accept the sign-in's client. Sign in to Google again with a client \
             from your Google Cloud project."
                .into()
        }
        Some(code) => format!("Google's sign-in failed: {code} ({status})."),
        None => format!("Google's sign-in answered {status}."),
    }
}

/// The sentence for a Drive error answer.
fn drive_error(status: reqwest::StatusCode, body: &str) -> String {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let error = parsed.get("error");
    let message = error
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let reason = error
        .and_then(|e| e.pointer("/errors/0/reason"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    match reason {
        "accessNotConfigured" => {
            // Google's message names the page that turns it on, for the
            // user's own project.
            let page = message
                .split_whitespace()
                .find(|w| w.starts_with("https://console.developers.google.com/"))
                .map(|w| w.trim_end_matches(['.', ',']));
            match page {
                Some(page) => format!(
                    "The Google Drive API is off in your Google Cloud project. Turn it on at \
                     {page}, then try again."
                ),
                None => "The Google Drive API is off in your Google Cloud project. Turn it on \
                         under APIs & Services in the Google Cloud console, then try again."
                    .into(),
            }
        }
        "storageQuotaExceeded" => "Your Google Drive is full.".into(),
        "insufficientPermissions" | "insufficientFilePermissions" => {
            "The Google sign-in isn't allowed to do this. Sign in to Google again.".into()
        }
        _ if status == reqwest::StatusCode::UNAUTHORIZED => {
            "Google refused the sign-in. Sign in to Google again in the job's Back up section."
                .into()
        }
        _ if !message.is_empty() => format!("Google Drive said: {message} ({status})"),
        _ => format!("Google Drive answered {status}."),
    }
}

/// Whether a failed request is worth sending again.
fn retryable(status: reqwest::StatusCode) -> bool {
    status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS
}

/// `name`, quoted for a Drive query.
fn quoted(name: &str) -> String {
    format!("'{}'", name.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// One of the job's backups in the folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub id: String,
    pub size: u64,
}

/// What an upload chunk came back with.
enum Sent {
    /// Google has the bytes up to here and wants more.
    Upto(u64),
    /// The file is whole; its id.
    Done(String),
}

/// A signed-in Drive and the folder the job uses there.
pub struct Drive {
    http: reqwest::Client,
    google: Google,
    target: DriveTarget,
    token: Mutex<Option<(String, Instant)>>,
    folder: Mutex<Option<String>>,
}

impl Drive {
    pub fn new(target: &DriveTarget, proxy: Option<&ProxyConfig>) -> Result<Self, String> {
        Self::at(target, proxy, Google::default())
    }

    pub fn at(
        target: &DriveTarget,
        proxy: Option<&ProxyConfig>,
        google: Google,
    ) -> Result<Self, String> {
        Ok(Self {
            http: http(proxy)?,
            google,
            target: target.clone(),
            token: Mutex::new(None),
            folder: Mutex::new(None),
        })
    }

    /// An access token, fetched with the refresh token when the last one is
    /// old.
    async fn token(&self) -> Result<String, String> {
        if let Some((token, at)) = self.token.lock_or_recover().as_ref() {
            if at.elapsed() < TOKEN_LIFE {
                return Ok(token.clone());
            }
        }
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &self.target.client_id)
            .append_pair("client_secret", &self.target.client_secret)
            .append_pair("refresh_token", &self.target.refresh_token)
            .append_pair("grant_type", "refresh_token")
            .finish();
        let res = self
            .http
            .post(&self.google.token)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| format!("Can't reach Google: {}", plain(e)))?;
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(token_error(status, &text));
        }
        let token = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("access_token")?.as_str().map(String::from))
            .ok_or("Google's sign-in sent no access token.")?;
        crate::secrets::note_values(std::slice::from_ref(&token));
        *self.token.lock_or_recover() = Some((token.clone(), Instant::now()));
        Ok(token)
    }

    /// Send `req` with the access token, and turn an error answer into a
    /// sentence.
    async fn send(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response, String> {
        let res = req
            .bearer_auth(self.token().await?)
            .send()
            .await
            .map_err(|e| format!("Can't reach Google Drive: {}", plain(e)))?;
        if res.status().is_success() {
            return Ok(res);
        }
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        Err(drive_error(status, &body))
    }

    async fn json(&self, req: reqwest::RequestBuilder) -> Result<Value, String> {
        self.send(req)
            .await?
            .json()
            .await
            .map_err(|e| format!("Can't read Google Drive's answer: {}", plain(e)))
    }

    /// The signed-in account's address.
    pub async fn account(&self) -> Result<String, String> {
        let about = self
            .json(
                self.http
                    .get(format!("{}/about", self.google.api))
                    .query(&[("fields", "user(emailAddress)")]),
            )
            .await?;
        Ok(about
            .pointer("/user/emailAddress")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    }

    /// The job's folder: the oldest one by its name Haruspex made, or, with
    /// `make`, a new one at the top of My Drive. `None` when there is none.
    async fn folder(&self, make: bool) -> Result<Option<String>, String> {
        if let Some(id) = self.folder.lock_or_recover().clone() {
            return Ok(Some(id));
        }
        let q = format!(
            "name = {} and mimeType = '{FOLDER_TYPE}' and trashed = false",
            quoted(&self.target.folder)
        );
        let found = self
            .json(self.http.get(format!("{}/files", self.google.api)).query(&[
                ("q", q.as_str()),
                ("fields", "files(id)"),
                ("orderBy", "createdTime"),
                ("pageSize", "10"),
            ]))
            .await?;
        let mut id = found
            .pointer("/files/0/id")
            .and_then(Value::as_str)
            .map(String::from);
        if id.is_none() && make {
            let made = self
                .json(
                    self.http
                        .post(format!("{}/files", self.google.api))
                        .query(&[("fields", "id")])
                        .json(&serde_json::json!({
                            "name": self.target.folder,
                            "mimeType": FOLDER_TYPE,
                        })),
                )
                .await
                .map_err(|e| format!("Can't make the folder {}: {e}", self.target.folder))?;
            id = made.get("id").and_then(Value::as_str).map(String::from);
        }
        if let Some(id) = &id {
            *self.folder.lock_or_recover() = Some(id.clone());
        }
        Ok(id)
    }

    /// The job's backups in the folder, oldest first, with their sizes.
    pub async fn backups(&self) -> Result<Vec<Found>, String> {
        let Some(folder) = self.folder(false).await? else {
            return Ok(Vec::new());
        };
        let q = format!("{} in parents and trashed = false", quoted(&folder));
        let mut found = HashMap::new();
        let mut page: Option<String> = None;
        loop {
            let mut query = vec![
                ("q", q.clone()),
                ("fields", "nextPageToken,files(id,name,size)".into()),
                ("pageSize", "1000".into()),
            ];
            if let Some(token) = &page {
                query.push(("pageToken", token.clone()));
            }
            let list = self
                .json(
                    self.http
                        .get(format!("{}/files", self.google.api))
                        .query(&query),
                )
                .await?;
            for file in list
                .get("files")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let name = file.get("name").and_then(Value::as_str).unwrap_or_default();
                let id = file.get("id").and_then(Value::as_str).unwrap_or_default();
                if super::job::is_ours(name) && !id.is_empty() {
                    let size = file
                        .get("size")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    found.insert(
                        name.to_string(),
                        Found {
                            name: name.to_string(),
                            id: id.to_string(),
                            size,
                        },
                    );
                }
            }
            match list.get("nextPageToken").and_then(Value::as_str) {
                Some(next) if !next.is_empty() => page = Some(next.to_string()),
                _ => break,
            }
        }
        let names = super::job::oldest_first_of(found.keys().cloned().collect());
        Ok(names.into_iter().filter_map(|n| found.remove(&n)).collect())
    }

    /// Start uploading `name` into the folder; the session's address.
    async fn start_upload(&self, name: &str) -> Result<String, String> {
        let folder = self
            .folder(true)
            .await?
            .ok_or("Google Drive made no folder.")?;
        let res = self
            .send(
                self.http
                    .post(format!("{}/files", self.google.upload))
                    .query(&[("uploadType", "resumable"), ("fields", "id")])
                    .header("X-Upload-Content-Type", "application/octet-stream")
                    .json(&serde_json::json!({ "name": name, "parents": [folder] })),
            )
            .await?;
        res.headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(String::from)
            .ok_or_else(|| "Google Drive didn't start the upload.".into())
    }

    /// What an upload answer says: more wanted, done, or an error.
    async fn sent(res: reqwest::Response) -> Result<Sent, (bool, String)> {
        let status = res.status();
        if status.as_u16() == 308 {
            let upto = res
                .headers()
                .get(reqwest::header::RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|r| r.rsplit('-').next())
                .and_then(|n| n.parse::<u64>().ok())
                .map_or(0, |last| last + 1);
            return Ok(Sent::Upto(upto));
        }
        let body = res.text().await.unwrap_or_default();
        if status.is_success() {
            let id = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v.get("id")?.as_str().map(String::from))
                .unwrap_or_default();
            return Ok(Sent::Done(id));
        }
        Err((retryable(status), drive_error(status, &body)))
    }

    /// Ask an upload how far it got.
    async fn upload_status(&self, session: &str, total: Option<u64>) -> Result<Sent, String> {
        let total = total.map_or("*".to_string(), |t| t.to_string());
        let res = self
            .http
            .put(session)
            .header(reqwest::header::CONTENT_RANGE, format!("bytes */{total}"))
            .body(Vec::new())
            .send()
            .await
            .map_err(|e| format!("Can't reach Google Drive: {}", plain(e)))?;
        Self::sent(res).await.map_err(|(_, e)| e)
    }

    /// Send `bytes`, which start at `start` in the file, to an upload. With
    /// `total`, they are its last bytes. A chunk that fails is resent from
    /// where Google says it got to.
    async fn send_chunk(
        &self,
        session: &str,
        start: u64,
        bytes: &[u8],
        total: Option<u64>,
    ) -> Result<Sent, String> {
        let end = start + bytes.len() as u64;
        let mut from = start;
        let mut last = String::new();
        let mut tries = 0;
        while tries < CHUNK_TRIES {
            if tries > 0 {
                tokio::time::sleep(Duration::from_secs(2u64.pow(tries))).await;
                match self.upload_status(session, total).await {
                    Ok(Sent::Done(id)) => return Ok(Sent::Done(id)),
                    Ok(Sent::Upto(upto)) if (start..=end).contains(&upto) => from = upto,
                    Ok(Sent::Upto(_)) => return Err("Google Drive lost part of the upload.".into()),
                    Err(e) => {
                        last = e;
                        tries += 1;
                        continue;
                    }
                }
            }
            tries += 1;
            let body = bytes[(from - start) as usize..].to_vec();
            let total_text = total.map_or("*".to_string(), |t| t.to_string());
            let range = if body.is_empty() {
                format!("bytes */{total_text}")
            } else {
                format!("bytes {from}-{}/{total_text}", end - 1)
            };
            let res = self
                .http
                .put(session)
                .header(reqwest::header::CONTENT_RANGE, range)
                .body(body)
                .send()
                .await;
            let res = match res {
                Ok(res) => res,
                Err(e) => {
                    last = format!("Can't reach Google Drive: {}", plain(e));
                    log::warn!("[backup] a Drive chunk failed (try {tries}): {last}");
                    continue;
                }
            };
            match Self::sent(res).await {
                Ok(Sent::Upto(upto)) if total.is_none() && upto == end => {
                    return Ok(Sent::Upto(upto))
                }
                Ok(Sent::Done(id)) if total.is_some() => return Ok(Sent::Done(id)),
                Ok(Sent::Upto(upto)) if (from..end).contains(&upto) => {
                    // Google kept only some of it: send the rest, without
                    // counting that as a failure.
                    from = upto;
                    tries -= 1;
                }
                Ok(_) => return Err("Google Drive's upload answer didn't add up.".into()),
                Err((true, e)) => {
                    log::warn!("[backup] a Drive chunk failed (try {tries}): {e}");
                    last = e;
                }
                Err((false, e)) => return Err(e),
            }
        }
        Err(last)
    }

    /// Cancel an upload. Google answers 499 when it is gone.
    async fn cancel_upload(&self, session: &str) -> Result<(), String> {
        let res = self
            .http
            .delete(session)
            .send()
            .await
            .map_err(|e| format!("Can't reach Google Drive: {}", plain(e)))?;
        match res.status().as_u16() {
            499 | 404 | 200..=299 => Ok(()),
            other => Err(format!("Google Drive answered {other}.")),
        }
    }

    /// Move file `id` to Drive's trash.
    async fn trash(&self, id: &str) -> Result<(), String> {
        self.send(
            self.http
                .patch(format!("{}/files/{id}", self.google.api))
                .query(&[("fields", "id")])
                .json(&serde_json::json!({ "trashed": true })),
        )
        .await
        .map(drop)
    }

    /// Delete file `id` for good.
    async fn delete(&self, id: &str) -> Result<(), String> {
        self.send(self.http.delete(format!("{}/files/{id}", self.google.api)))
            .await
            .map(drop)
    }

    /// File `id`, from its start; `first` bytes of it when given.
    async fn get(&self, id: &str, first: Option<usize>) -> Result<reqwest::Response, String> {
        let mut req = self
            .http
            .get(format!("{}/files/{id}", self.google.api))
            .query(&[("alt", "media")]);
        if let Some(n) = first {
            req = req.header(reqwest::header::RANGE, format!("bytes=0-{}", n - 1));
        }
        self.send(req).await
    }

    /// Upload `bytes` as `name` in one go; the file's id.
    async fn put(&self, name: &str, bytes: &[u8]) -> Result<String, String> {
        let session = self.start_upload(name).await?;
        match self
            .send_chunk(&session, 0, bytes, Some(bytes.len() as u64))
            .await?
        {
            Sent::Done(id) => Ok(id),
            Sent::Upto(_) => Err("Google Drive didn't finish the upload.".into()),
        }
    }
}

/// A Google sign-in made for a Back up job.
pub struct SignedIn {
    pub refresh_token: String,
    /// The account's address; may be empty.
    pub account: String,
}

fn random_text() -> Result<String, String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "Can't make a random sign-in code.")?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

/// Sign-ins waiting for the browser, by the job's sign-in reference, so a
/// Cancel or a second click ends the first instead of leaving it holding a
/// port until it times out. Each carries its attempt's number, so an attempt
/// that ends removes only its own entry.
type Pending = Mutex<HashMap<String, (u64, oneshot::Sender<()>)>>;

fn pending() -> &'static Pending {
    static PENDING: OnceLock<Pending> = OnceLock::new();
    PENDING.get_or_init(Default::default)
}

static NEXT_ATTEMPT: AtomicU64 = AtomicU64::new(0);

/// Stop the sign-in for `key` that is waiting for the browser. Nothing
/// happens when none is.
pub fn cancel_sign_in(key: &str) {
    if let Some((_, stop)) = pending().lock_or_recover().remove(key) {
        let _ = stop.send(());
    }
}

/// Sign in to Google in the browser with the client `client_id`, asking for
/// [`SCOPE`] only, and come back with a refresh token. `key` names the
/// sign-in for [`cancel_sign_in`]; a second sign-in with it ends the first.
pub async fn sign_in(
    key: &str,
    client_id: &str,
    client_secret: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<SignedIn, String> {
    sign_in_at(
        key,
        client_id,
        client_secret,
        proxy,
        Google::default(),
        crate::links::open_in_browser,
    )
    .await
}

async fn sign_in_at(
    key: &str,
    client_id: &str,
    client_secret: &str,
    proxy: Option<&ProxyConfig>,
    google: Google,
    open: impl FnOnce(&str) -> Result<(), String>,
) -> Result<SignedIn, String> {
    let client_id = client_id.trim();
    if client_id.is_empty() {
        return Err("The client has no ID.".into());
    }
    let (listener, port) = loopback::bind("Google").await?;
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let verifier = random_text()?;
    let state = random_text()?;
    let challenge = {
        use sha2::Digest;
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(sha2::Sha256::digest(verifier.as_bytes()))
    };
    let mut consent = reqwest::Url::parse(&google.auth).map_err(|e| e.to_string())?;
    consent
        .query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("response_type", "code")
        .append_pair("scope", SCOPE)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state)
        .append_pair("access_type", "offline")
        // Without it, Google sends a refresh token only the first time.
        .append_pair("prompt", "consent");
    let (stop, stopped) = oneshot::channel();
    cancel_sign_in(key);
    let attempt = NEXT_ATTEMPT.fetch_add(1, Ordering::Relaxed);
    pending()
        .lock_or_recover()
        .insert(key.to_string(), (attempt, stop));
    let answer = async {
        open(consent.as_str())?;
        tokio::select! {
            answer = tokio::time::timeout(
                CONSENT_TIMEOUT,
                loopback::receive(&listener, "/callback", Some(&state), "Google"),
            ) => answer.map_err(|_| "Sign-in timed out. Try again.".to_string())?,
            _ = stopped => Err("Sign-in was cancelled.".to_string()),
        }
    }
    .await;
    {
        let mut waiting = pending().lock_or_recover();
        if waiting.get(key).is_some_and(|(a, _)| *a == attempt) {
            waiting.remove(key);
        }
    }
    let answer = answer?;
    let params = match answer {
        Redirect::Answer(params) => params,
        Redirect::Denied => return Err("Sign-in was cancelled.".into()),
        Redirect::Failed(error) => return Err(format!("Google refused the sign-in: {error}")),
    };
    let code = params.get("code").ok_or("Google sent no sign-in code.")?;
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", client_id)
        .append_pair("client_secret", client_secret.trim())
        .append_pair("code", code)
        .append_pair("code_verifier", &verifier)
        .append_pair("grant_type", "authorization_code")
        .append_pair("redirect_uri", &redirect)
        .finish();
    let client = http(proxy)?;
    let res = client
        .post(&google.token)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("Can't reach Google: {}", plain(e)))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(token_error(status, &text));
    }
    let tokens: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let granted = tokens.get("scope").and_then(Value::as_str).unwrap_or(SCOPE);
    if !granted.split_whitespace().any(|s| s == SCOPE) {
        return Err("Google didn't grant access to Drive. Sign in again and allow it.".into());
    }
    let refresh_token = tokens
        .get("refresh_token")
        .and_then(Value::as_str)
        .ok_or("Google sent no refresh token. Sign in again.")?
        .to_string();
    let target = DriveTarget {
        folder: String::new(),
        account: String::new(),
        client_id: client_id.to_string(),
        client_secret: client_secret.trim().to_string(),
        refresh_token: refresh_token.clone(),
    };
    let drive = Drive::at(&target, proxy, google)?;
    if let Some(token) = tokens.get("access_token").and_then(Value::as_str) {
        *drive.token.lock_or_recover() = Some((token.to_string(), Instant::now()));
    }
    // A sign-in that works but can't reach Drive says so now, not at 3am.
    let account = drive.account().await?;
    Ok(SignedIn {
        refresh_token,
        account,
    })
}

/// Who signed in, for the job's settings to show.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DriveAccount {
    /// The Google account's address; may be empty.
    pub account: String,
}

/// What Test connection found.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "DriveProbe")]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    /// `folder in account's Google Drive`.
    pub place: String,
    /// The signed-in account.
    pub account: String,
    /// The job's backups there now.
    pub backups: u32,
}

/// Reach the job's folder, making it when it isn't there, and check that it
/// takes a file.
pub async fn probe(target: &DriveTarget, proxy: Option<&ProxyConfig>) -> Result<Probe, String> {
    probe_with(&Drive::new(target, proxy)?).await
}

async fn probe_with(drive: &Drive) -> Result<Probe, String> {
    let account = drive.account().await?;
    let backups = drive.backups().await?.len() as u32;
    let place = DriveTarget {
        account: account.clone(),
        ..drive.target.clone()
    }
    .place();
    let id = drive
        .put(PROBE_FILE, b"haruspex")
        .await
        .map_err(|e| format!("Can't write in {place}: {e}"))?;
    if let Err(e) = drive.delete(&id).await {
        return Err(format!(
            "Can't remove {PROBE_FILE} from {place}: {e} Backups past Keep wouldn't be removed \
             either."
        ));
    }
    Ok(Probe {
        place,
        account,
        backups,
    })
}

/// The job's backups in its Drive folder, newest first, each checked as a
/// restore would check it from its start. One that can't be read is left out
/// and logged. Each summary's `file` is the backup's name.
pub async fn list(
    target: &DriveTarget,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<super::staged::Summary>, String> {
    list_with(&Drive::new(target, proxy)?).await
}

async fn list_with(drive: &Drive) -> Result<Vec<super::staged::Summary>, String> {
    let mut out = Vec::new();
    for found in drive.backups().await?.into_iter().rev() {
        let read = async {
            let start = drive
                .get(&found.id, Some(super::MANIFEST_READ))
                .await?
                .bytes()
                .await
                .map_err(plain)?;
            super::staged::summary_of_start(found.name.clone(), start.to_vec(), found.size)
        };
        match read.await {
            Ok(summary) => out.push(summary),
            Err(e) => log::warn!("[backup] {} in Drive isn't listed: {e}", found.name),
        }
    }
    Ok(out)
}

/// Download the job's backup `name` from its Drive folder into `folder`
/// here, as `<name>.partial` renamed once it is whole. Anything else in
/// `folder` goes first: it holds one fetched backup at a time. The file.
pub async fn fetch(
    target: &DriveTarget,
    proxy: Option<&ProxyConfig>,
    name: &str,
    folder: &Path,
) -> Result<PathBuf, String> {
    fetch_with(&Drive::new(target, proxy)?, name, folder).await
}

async fn fetch_with(drive: &Drive, name: &str, folder: &Path) -> Result<PathBuf, String> {
    if !super::job::is_ours(name) {
        return Err(format!("{name} isn't a backup this job made."));
    }
    let found = drive
        .backups()
        .await?
        .into_iter()
        .find(|f| f.name == name)
        .ok_or_else(|| format!("{name} isn't in {} any more.", drive.target.place()))?;
    let mut res = drive
        .get(&found.id, None)
        .await
        .map_err(|e| format!("Can't download {name}: {e}"))?;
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
            .map_err(|e| format!("Can't download {name}: {}", plain(e)))?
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

/// A backup on its way to Drive, as a resumable upload.
pub struct DriveSink {
    rt: Handle,
    drive: Arc<Drive>,
    name: String,
    /// The upload's session; `None` once it is finished or cancelled.
    session: Option<String>,
    buf: Vec<u8>,
    /// What Google has so far.
    written: u64,
}

impl DriveSink {
    fn send_chunk(&mut self) -> std::io::Result<()> {
        let session = self
            .session
            .clone()
            .ok_or_else(|| std::io::Error::other("The upload is closed."))?;
        self.rt
            .block_on(
                self.drive
                    .send_chunk(&session, self.written, &self.buf, None),
            )
            .map_err(std::io::Error::other)?;
        self.written += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }
}

impl Write for DriveSink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let room = CHUNK - self.buf.len();
        let take = data.len().min(room);
        self.buf.extend_from_slice(&data[..take]);
        if self.buf.len() >= CHUNK {
            self.send_chunk()?;
        }
        Ok(take)
    }

    /// Chunks go when they are full: every chunk but the last has to be a
    /// multiple of 256 KiB.
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl super::Sink for DriveSink {
    fn commit(mut self: Box<Self>) -> Result<u64, String> {
        let session = self.session.clone().ok_or("The upload is closed.")?;
        let total = self.written + self.buf.len() as u64;
        let sent = self
            .rt
            .block_on(
                self.drive
                    .send_chunk(&session, self.written, &self.buf, Some(total)),
            )
            .map_err(|e| format!("Can't finish uploading {}: {e}", self.name))?;
        if !matches!(sent, Sent::Done(_)) {
            return Err(format!("Google Drive didn't finish {}.", self.name));
        }
        self.session = None;
        Ok(total)
    }
}

impl Drop for DriveSink {
    fn drop(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        let (drive, name) = (self.drive.clone(), self.name.clone());
        self.rt.block_on(async move {
            let gone = tokio::time::timeout(Duration::from_secs(20), drive.cancel_upload(&session));
            if !matches!(gone.await, Ok(Ok(()))) {
                log::warn!(
                    "[backup] couldn't cancel the upload of {name}; Google drops it within a week"
                );
            }
        });
    }
}

/// A Drive folder for one backup job run: write a backup, then keep the
/// newest few. Blocking: the job calls it off the async threads, on a
/// runtime's blocking pool.
pub struct DriveRun {
    rt: Handle,
    drive: Arc<Drive>,
    /// The job's backups when the run began.
    names: Vec<String>,
}

impl DriveRun {
    /// Sign in to `target` and list what is in its folder.
    pub fn open(target: &DriveTarget, proxy: Option<&ProxyConfig>) -> Result<Self, String> {
        Self::open_with(Drive::new(target, proxy)?)
    }

    pub(super) fn open_with(drive: Drive) -> Result<Self, String> {
        let rt = Handle::try_current().map_err(|_| "Backups to Drive need the app's runtime.")?;
        let names = rt
            .block_on(drive.backups())?
            .into_iter()
            .map(|f| f.name)
            .collect();
        Ok(Self {
            rt,
            drive: Arc::new(drive),
            names,
        })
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
    pub fn create(&self, name: &str) -> Result<DriveSink, String> {
        let session = self
            .rt
            .block_on(self.drive.start_upload(name))
            .map_err(|e| format!("Can't start uploading {name}: {e}"))?;
        Ok(DriveSink {
            rt: self.rt.clone(),
            drive: self.drive.clone(),
            name: name.to_string(),
            session: Some(session),
            buf: Vec::with_capacity(CHUNK),
            written: 0,
        })
    }

    /// Move the job's backups beyond the newest `keep` to Drive's trash,
    /// oldest first, and name them.
    pub fn prune(&self, keep: u32) -> Result<Vec<String>, String> {
        self.rt.block_on(async {
            let ours = self.drive.backups().await?;
            let extra = ours.len().saturating_sub(keep.max(1) as usize);
            let mut removed = Vec::new();
            for found in ours.into_iter().take(extra) {
                match self.drive.trash(&found.id).await {
                    Ok(()) => removed.push(found.name),
                    Err(e) => log::warn!(
                        "[backup] couldn't move the old backup {} to the trash: {e}",
                        found.name
                    ),
                }
            }
            Ok(removed)
        })
    }
}

#[cfg(test)]
#[path = "drive_tests.rs"]
mod tests;
