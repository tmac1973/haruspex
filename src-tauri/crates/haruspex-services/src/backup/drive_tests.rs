use super::*;
use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use std::collections::BTreeMap;

const REFRESH: &str = "refresh-test";
const ACCESS: &str = "access-test";

#[test]
fn drive_errors_say_what_to_do() {
    let off = r#"{"error":{"code":403,"message":"Google Drive API has not been used in project 9 before or it is disabled. Enable it by visiting https://console.developers.google.com/apis/api/drive.googleapis.com/overview?project=9 then retry.","errors":[{"reason":"accessNotConfigured"}]}}"#;
    let e = drive_error(StatusCode::FORBIDDEN, off);
    assert!(
        e.contains("Turn it on at https://console.developers.google.com/apis/api/drive.googleapis.com/overview?project=9, then"),
        "{e}"
    );
    let full = r#"{"error":{"code":403,"message":"The user's Drive storage quota has been exceeded.","errors":[{"reason":"storageQuotaExceeded"}]}}"#;
    assert_eq!(
        drive_error(StatusCode::FORBIDDEN, full),
        "Your Google Drive is full."
    );
    let auth = r#"{"error":{"code":401,"message":"Request had invalid authentication credentials.","errors":[{"reason":"authError"}]}}"#;
    assert!(drive_error(StatusCode::UNAUTHORIZED, auth).contains("Sign in to Google again"));
    assert_eq!(
        drive_error(StatusCode::BAD_GATEWAY, "<html>"),
        "Google Drive answered 502 Bad Gateway."
    );
    assert!(
        token_error(StatusCode::BAD_REQUEST, r#"{"error":"invalid_grant"}"#)
            .contains("refused the saved sign-in")
    );
    assert!(
        token_error(StatusCode::UNAUTHORIZED, r#"{"error":"invalid_client"}"#)
            .contains("doesn't accept the sign-in's client")
    );
}

#[test]
fn a_query_quotes_a_name() {
    assert_eq!(quoted("Tim's backups"), r"'Tim\'s backups'");
    assert_eq!(quoted(r"a\b"), r"'a\\b'");
}

/// A file in the fake Drive.
#[derive(Clone, Default)]
struct File {
    name: String,
    parent: Option<String>,
    folder: bool,
    trashed: bool,
    bytes: Vec<u8>,
}

/// An upload under way.
#[derive(Default)]
struct Session {
    name: String,
    parent: Option<String>,
    bytes: Vec<u8>,
    cancelled: bool,
}

#[derive(Default)]
struct Fake {
    files: BTreeMap<String, File>,
    sessions: BTreeMap<String, Session>,
    next: u32,
    port: u16,
    /// The Drive API is off in the project.
    off: bool,
    /// Chunk PUT number `.0` (from 1) keeps `.1` bytes of what it was sent,
    /// then answers 503.
    break_at: Option<(u32, usize)>,
    /// Chunk PUTs seen, and those that broke.
    puts: u32,
    broken: u32,
    /// Requests to an upload session that carried a token.
    session_auth: u32,
}

type Shared = Arc<Mutex<Fake>>;

fn json(status: StatusCode, v: Value) -> Response {
    (status, axum::Json(v)).into_response()
}

fn api_error(status: StatusCode, reason: &str, message: &str) -> Response {
    json(
        status,
        serde_json::json!({"error": {"code": status.as_u16(), "message": message,
            "errors": [{"reason": reason}]}}),
    )
}

fn form(body: &[u8]) -> HashMap<String, String> {
    url::form_urlencoded::parse(body).into_owned().collect()
}

fn query(uri: &Uri) -> HashMap<String, String> {
    url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .into_owned()
        .collect()
}

/// A quoted name after `key` in a Drive query, unescaped.
fn quoted_after(q: &str, key: &str) -> Option<String> {
    let rest = &q[q.find(key)? + key.len()..];
    let rest = rest.trim_start().strip_prefix('\'')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?),
            '\'' => return Some(out),
            c => out.push(c),
        }
    }
    None
}

fn upload_put(fake: &mut Fake, id: &str, headers: &HeaderMap, body: Bytes) -> Response {
    if headers.contains_key("authorization") {
        fake.session_auth += 1;
    }
    let range = headers
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let rest = range.strip_prefix("bytes ").unwrap_or_default();
    let (span, total) = rest.split_once('/').unwrap_or_default();
    let total: Option<usize> = total.parse().ok();
    match fake.sessions.get(id) {
        None => return StatusCode::NOT_FOUND.into_response(),
        Some(s) if s.cancelled => return StatusCode::from_u16(499).unwrap().into_response(),
        Some(_) => {}
    }
    let mut broken = None;
    if span != "*" {
        fake.puts += 1;
        broken = match fake.break_at {
            Some((n, keep)) if n == fake.puts => Some(keep),
            _ => None,
        };
    }
    let session = fake.sessions.get_mut(id).unwrap();
    if span != "*" {
        let start: usize = span.split('-').next().unwrap().parse().unwrap();
        assert_eq!(start, session.bytes.len(), "a chunk out of order");
        if total.is_none() {
            assert_eq!(
                (start + body.len()) % (256 * 1024),
                0,
                "a chunk that doesn't end on 256 KiB"
            );
        }
        let keep = broken.map_or(body.len(), |k: usize| k.min(body.len()));
        session.bytes.extend_from_slice(&body[..keep]);
    }
    let have = session.bytes.len();
    if broken.is_some() {
        fake.broken += 1;
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if total == Some(have) {
        let session = fake.sessions.remove(id).unwrap();
        fake.next += 1;
        let file = format!("f{}", fake.next);
        fake.files.insert(
            file.clone(),
            File {
                name: session.name,
                parent: session.parent,
                bytes: session.bytes,
                ..File::default()
            },
        );
        return json(StatusCode::OK, serde_json::json!({ "id": file }));
    }
    let mut res = StatusCode::PERMANENT_REDIRECT.into_response();
    if have > 0 {
        res.headers_mut()
            .insert("range", format!("bytes=0-{}", have - 1).parse().unwrap());
    }
    res
}

async fn google(
    axum::extract::State(fake): axum::extract::State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut fake = fake.lock().unwrap();
    let path = uri.path().to_string();
    if path == "/token" {
        let f = form(&body);
        return match f.get("grant_type").map(String::as_str) {
            Some("refresh_token")
                if f.get("refresh_token").map(String::as_str) == Some(REFRESH) =>
            {
                json(
                    StatusCode::OK,
                    serde_json::json!({"access_token": ACCESS, "expires_in": 3599}),
                )
            }
            Some("authorization_code") if f.get("code").map(String::as_str) == Some("the-code") => {
                json(
                    StatusCode::OK,
                    serde_json::json!({"access_token": ACCESS, "refresh_token": REFRESH,
                        "scope": SCOPE, "expires_in": 3599}),
                )
            }
            _ => json(
                StatusCode::BAD_REQUEST,
                serde_json::json!({"error": "invalid_grant"}),
            ),
        };
    }
    if let Some(id) = path.strip_prefix("/session/") {
        let id = id.to_string();
        if method == Method::DELETE {
            if let Some(s) = fake.sessions.get_mut(&id) {
                s.cancelled = true;
            }
            return StatusCode::from_u16(499).unwrap().into_response();
        }
        return upload_put(&mut fake, &id, &headers, body);
    }
    let authed = headers.get("authorization").and_then(|v| v.to_str().ok())
        == Some(&format!("Bearer {ACCESS}"));
    if !authed {
        return api_error(StatusCode::UNAUTHORIZED, "authError", "Invalid Credentials");
    }
    if fake.off {
        return api_error(
            StatusCode::FORBIDDEN,
            "accessNotConfigured",
            "Google Drive API has not been used in project 9 before or it is disabled. Enable it \
             by visiting https://console.developers.google.com/apis/api/drive.googleapis.com/overview?project=9 then retry.",
        );
    }
    let q = query(&uri);
    match (method, path.as_str()) {
        (Method::GET, "/api/about") => json(
            StatusCode::OK,
            serde_json::json!({"user": {"emailAddress": "me@example.com"}}),
        ),
        (Method::GET, "/api/files") => {
            let query = q.get("q").cloned().unwrap_or_default();
            let name = quoted_after(&query, "name =");
            let parent = quoted_after(&query, "");
            let files: Vec<Value> = fake
                .files
                .iter()
                .filter(|(_, f)| !f.trashed)
                .filter(|(_, f)| match &name {
                    Some(n) => f.folder && &f.name == n,
                    None => f.parent == parent,
                })
                .map(|(id, f)| {
                    serde_json::json!({"id": id, "name": f.name,
                        "size": f.bytes.len().to_string()})
                })
                .collect();
            json(StatusCode::OK, serde_json::json!({ "files": files }))
        }
        (Method::POST, "/api/files") => {
            let v: Value = serde_json::from_slice(&body).unwrap();
            fake.next += 1;
            let id = format!("d{}", fake.next);
            fake.files.insert(
                id.clone(),
                File {
                    name: v["name"].as_str().unwrap().into(),
                    folder: true,
                    ..File::default()
                },
            );
            json(StatusCode::OK, serde_json::json!({ "id": id }))
        }
        (Method::POST, "/upload/files") => {
            assert_eq!(q.get("uploadType").map(String::as_str), Some("resumable"));
            let v: Value = serde_json::from_slice(&body).unwrap();
            fake.next += 1;
            let id = format!("s{}", fake.next);
            fake.sessions.insert(
                id.clone(),
                Session {
                    name: v["name"].as_str().unwrap().into(),
                    parent: v["parents"][0].as_str().map(String::from),
                    ..Session::default()
                },
            );
            let mut res = StatusCode::OK.into_response();
            let at = format!("http://127.0.0.1:{}/session/{id}", fake.port);
            res.headers_mut().insert("location", at.parse().unwrap());
            res
        }
        (method, p) if p.starts_with("/api/files/") => {
            let id = &p["/api/files/".len()..];
            if !fake.files.contains_key(id) {
                return api_error(StatusCode::NOT_FOUND, "notFound", "File not found.");
            }
            match method {
                Method::DELETE => {
                    fake.files.remove(id);
                    StatusCode::NO_CONTENT.into_response()
                }
                Method::PATCH => {
                    let v: Value = serde_json::from_slice(&body).unwrap();
                    fake.files.get_mut(id).unwrap().trashed = v["trashed"] == true;
                    json(StatusCode::OK, serde_json::json!({ "id": id }))
                }
                _ => {
                    let bytes = fake.files[id].bytes.clone();
                    match headers.get("range").and_then(|v| v.to_str().ok()) {
                        Some(r) => {
                            let end: usize = r.rsplit('-').next().unwrap().parse().unwrap();
                            let end = (end + 1).min(bytes.len());
                            (StatusCode::PARTIAL_CONTENT, bytes[..end].to_vec()).into_response()
                        }
                        None => (StatusCode::OK, bytes).into_response(),
                    }
                }
            }
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The fake Google on 127.0.0.1, for the life of `rt`.
fn fake_google(rt: &tokio::runtime::Runtime) -> (Shared, Google) {
    let fake: Shared = Arc::default();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    fake.lock().unwrap().port = port;
    let app = axum::Router::new()
        .fallback(google)
        .with_state(fake.clone());
    rt.spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let at = format!("http://127.0.0.1:{port}");
    (
        fake,
        Google {
            auth: format!("{at}/auth"),
            token: format!("{at}/token"),
            api: format!("{at}/api"),
            upload: format!("{at}/upload"),
        },
    )
}

fn target() -> DriveTarget {
    DriveTarget {
        folder: "Haruspex backups".into(),
        account: "me@example.com".into(),
        client_id: "client".into(),
        client_secret: "shh".into(),
        refresh_token: REFRESH.into(),
    }
}

/// Bytes that don't compress, so the archive takes several chunks.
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

#[test]
fn signs_in_with_the_browser() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_, google) = fake_google(&rt);
    let signed = rt
        .block_on(sign_in_at(
            "fake-test",
            "client",
            "shh",
            None,
            google,
            |consent| {
                let url = reqwest::Url::parse(consent).unwrap();
                let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
                assert_eq!(q["scope"], SCOPE);
                assert_eq!(q["code_challenge_method"], "S256");
                assert_eq!(q["prompt"], "consent");
                // The browser, coming back.
                let back = format!(
                    "{}?code=the-code&state={}",
                    q["redirect_uri"],
                    urlencoding::encode(&q["state"])
                );
                tokio::spawn(async move {
                    let _ = reqwest::get(back).await;
                });
                Ok(())
            },
        ))
        .unwrap();
    assert_eq!(signed.refresh_token, REFRESH);
    assert_eq!(signed.account, "me@example.com");
}

/// Test connection, backups in several chunks with one chunk resent, Keep
/// moving the older one to the trash, a stopped backup that leaves nothing,
/// refusals, listing, and fetching one to restore.
#[test]
fn backs_up_to_google_drive() {
    use haruspex_core::job_backup::{BackupRequest, BackupTarget};
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (fake, google) = fake_google(&rt);
    let drive = || Drive::at(&target(), None, google.clone()).unwrap();

    let found = rt.block_on(probe_with(&drive())).unwrap();
    assert_eq!(found.backups, 0);
    assert_eq!(found.account, "me@example.com");
    assert_eq!(
        found.place,
        "Haruspex backups in me@example.com's Google Drive"
    );
    {
        // The folder was made, and the test file removed.
        let f = fake.lock().unwrap();
        let names: Vec<_> = f.files.values().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Haruspex backups"]);
    }
    let folder = rt.block_on(drive().folder(false)).unwrap().unwrap();
    let old = "haruspex-backup-20200101-000000.tar.gz";
    for name in [old, "notes.txt"] {
        rt.block_on(drive().put(name, b"x")).unwrap();
    }

    let wrong = DriveTarget {
        refresh_token: "revoked".into(),
        ..target()
    };
    let e = rt
        .block_on(probe_with(
            &Drive::at(&wrong, None, google.clone()).unwrap(),
        ))
        .unwrap_err();
    assert!(e.contains("refused the saved sign-in"), "{e}");
    fake.lock().unwrap().off = true;
    let e = rt.block_on(probe_with(&drive())).unwrap_err();
    assert!(e.contains("Drive API is off"), "{e}");
    fake.lock().unwrap().off = false;
    let nowhere = Google {
        token: "http://127.0.0.1:1/token".into(),
        ..google.clone()
    };
    let e = rt
        .block_on(probe_with(&Drive::at(&target(), None, nowhere).unwrap()))
        .unwrap_err();
    assert!(e.starts_with("Can't reach Google:"), "{e}");
    assert!(!e.contains("127.0.0.1") && !e.contains(REFRESH), "{e}");

    let data = tempfile::tempdir().unwrap();
    let db = crate::db::InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
    db.user().create_conversation("c1", "Sent").unwrap();
    std::fs::create_dir(data.path().join("notebooks")).unwrap();
    std::fs::write(data.path().join("notebooks/noise.bin"), noise(CHUNK * 3)).unwrap();
    let host = Arc::new(super::super::job::OsBackupHost::new(data.path(), db));
    let back_up = |stop: bool| {
        let host = host.clone();
        let google = google.clone();
        rt.block_on(rt.spawn_blocking(move || {
            let request = BackupRequest {
                target: BackupTarget::Drive(target()),
                user_id: None,
                keep: 1,
                with_models: false,
                passphrase: None,
                encrypt: false,
                own_run: None,
            };
            let stop = Arc::new(std::sync::atomic::AtomicBool::new(stop));
            host.back_up_to_drive_at(&request, stop, google)
        }))
        .unwrap()
    };
    // The backup's second chunk keeps half of what it is sent and fails;
    // the job sends the rest.
    {
        let mut f = fake.lock().unwrap();
        f.break_at = Some((f.puts + 2, 256 * 1024));
    }
    let done = back_up(false).unwrap();
    assert_eq!(done.removed, [old]);
    assert_eq!(done.place, Some(target().place()));
    assert!(done.bytes > 2 * CHUNK as u64, "{} bytes", done.bytes);
    let name = done.file.to_string_lossy().into_owned();
    {
        let f = fake.lock().unwrap();
        assert_eq!(f.broken, 1);
        assert_eq!(f.session_auth, 0, "a token went to an upload session");
        assert!(f.sessions.is_empty());
        let file = f.files.values().find(|x| x.name == name).unwrap();
        assert_eq!(file.bytes.len() as u64, done.bytes);
        assert_eq!(file.parent.as_deref(), Some(folder.as_str()));
        // Keep sent the old one to the trash; notes.txt stays.
        assert!(f.files.values().any(|x| x.name == old && x.trashed));
        assert!(f
            .files
            .values()
            .any(|x| x.name == "notes.txt" && !x.trashed));
    }

    let e = back_up(true).unwrap_err();
    assert_eq!(e, super::super::STOPPED);
    {
        let f = fake.lock().unwrap();
        assert!(
            f.sessions.values().all(|s| s.cancelled),
            "an upload was left open"
        );
        assert_eq!(
            f.files.values().filter(|x| !x.trashed && !x.folder).count(),
            2
        );
    }

    let listed = rt.block_on(list_with(&drive())).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].file, name);
    assert_eq!(listed[0].bytes, done.bytes);
    assert!(rt
        .block_on(fetch_with(&drive(), "../notes.txt", Path::new("/nowhere")))
        .unwrap_err()
        .contains("isn't a backup"));
    let here = tempfile::tempdir().unwrap();
    let db = crate::db::InstanceDb::open(&here.path().join(super::super::DATABASE)).unwrap();
    db.user().create_conversation("c1", "Here now").unwrap();
    drop(db);
    let downloads = super::super::staged::downloads(here.path());
    let fetched = rt
        .block_on(fetch_with(&drive(), &name, &downloads))
        .unwrap();
    assert_eq!(std::fs::metadata(&fetched).unwrap().len(), done.bytes);
    super::super::staged::stage(here.path(), &fetched, None).unwrap();
    let outcome = super::super::staged::run_staged(here.path()).unwrap();
    assert_eq!(outcome.error, None);
    let db = crate::db::InstanceDb::open(&here.path().join(super::super::DATABASE)).unwrap();
    assert_eq!(db.user().list_conversations().unwrap()[0].title, "Sent");
    assert!(!downloads.exists());
}

/// The whole target against a real Google account: sign in in the browser
/// with the client file `HARUSPEX_DRIVE_CLIENT` names, then Test connection,
/// two backups with Keep at 1, a stopped one, the list, and a restore. It
/// uses the folder "Haruspex backups (live test)".
#[test]
#[ignore = "signs in to a real Google account"]
fn live_google_drive() {
    use haruspex_core::job_backup::{BackupRequest, BackupTarget};
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let file = std::env::var("HARUSPEX_DRIVE_CLIENT").expect("HARUSPEX_DRIVE_CLIENT");
    let json: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let id = json["installed"]["client_id"].as_str().unwrap().to_string();
    let secret = json["installed"]["client_secret"]
        .as_str()
        .unwrap()
        .to_string();
    let signed = rt
        .block_on(sign_in("live-test", &id, &secret, None))
        .unwrap();
    eprintln!("signed in as {}", signed.account);
    let target = DriveTarget {
        folder: "Haruspex backups (live test)".into(),
        account: signed.account.clone(),
        client_id: id,
        client_secret: secret,
        refresh_token: signed.refresh_token,
    };
    let found = rt.block_on(probe(&target, None)).unwrap();
    eprintln!("probe: {} with {} backups", found.place, found.backups);

    let data = tempfile::tempdir().unwrap();
    let db = crate::db::InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
    db.user().create_conversation("c1", "Sent").unwrap();
    std::fs::create_dir(data.path().join("notebooks")).unwrap();
    std::fs::write(data.path().join("notebooks/noise.bin"), noise(CHUNK * 3)).unwrap();
    let host = Arc::new(super::super::job::OsBackupHost::new(data.path(), db));
    let back_up = |stop: bool| {
        let host = host.clone();
        let target = target.clone();
        rt.block_on(rt.spawn_blocking(move || {
            use haruspex_core::job_backup::JobBackupHost;
            let request = BackupRequest {
                target: BackupTarget::Drive(target),
                user_id: None,
                keep: 1,
                with_models: false,
                passphrase: None,
                encrypt: false,
                own_run: None,
            };
            host.back_up(&request, Arc::new(std::sync::atomic::AtomicBool::new(stop)))
        }))
        .unwrap()
    };
    let first = back_up(false).unwrap();
    eprintln!("first: {} bytes, removed {:?}", first.bytes, first.removed);
    // Names have a one-second stamp.
    std::thread::sleep(Duration::from_millis(1100));
    let second = back_up(false).unwrap();
    eprintln!(
        "second: {} bytes, removed {:?}",
        second.bytes, second.removed
    );
    assert!(second
        .removed
        .contains(&first.file.to_string_lossy().into_owned()));
    assert_eq!(back_up(true).unwrap_err(), super::super::STOPPED);

    let listed = rt.block_on(list(&target, None)).unwrap();
    eprintln!(
        "listed: {:?}",
        listed.iter().map(|s| &s.file).collect::<Vec<_>>()
    );
    let name = second.file.to_string_lossy().into_owned();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].file, name);
    assert_eq!(listed[0].bytes, second.bytes);

    let here = tempfile::tempdir().unwrap();
    crate::db::InstanceDb::open(&here.path().join(super::super::DATABASE)).unwrap();
    let downloads = super::super::staged::downloads(here.path());
    let fetched = rt
        .block_on(fetch(&target, None, &name, &downloads))
        .unwrap();
    assert_eq!(std::fs::metadata(&fetched).unwrap().len(), second.bytes);
    super::super::staged::stage(here.path(), &fetched, None).unwrap();
    assert_eq!(
        super::super::staged::run_staged(here.path()).unwrap().error,
        None
    );
    let db = crate::db::InstanceDb::open(&here.path().join(super::super::DATABASE)).unwrap();
    assert_eq!(db.user().list_conversations().unwrap()[0].title, "Sent");
    eprintln!("restored");
}

/// A sign-in left waiting for the browser, opened with a page nothing visits.
fn waiting_sign_in(key: &'static str) -> tokio::task::JoinHandle<Result<SignedIn, String>> {
    let (opened, is_open) = std::sync::mpsc::channel();
    let task = tokio::spawn(async move {
        sign_in_at(key, "client", "", None, Google::default(), move |_| {
            let _ = opened.send(());
            Ok(())
        })
        .await
    });
    is_open
        .recv_timeout(Duration::from_secs(5))
        .expect("opened");
    task
}

fn error_of(result: Result<SignedIn, String>) -> String {
    match result {
        Ok(_) => panic!("signed in"),
        Err(e) => e,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_ends_a_sign_in_that_is_waiting() {
    let task = waiting_sign_in("cancel-test");
    cancel_sign_in("cancel-test");
    let ended = tokio::time::timeout(Duration::from_secs(5), task).await;
    assert_eq!(
        error_of(ended.expect("ended").unwrap()),
        "Sign-in was cancelled."
    );
    assert!(!pending().lock_or_recover().contains_key("cancel-test"));
    // Cancelling with nothing waiting does nothing.
    cancel_sign_in("cancel-test");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_sign_in_ends_the_first_and_stays_cancellable() {
    let first = waiting_sign_in("again-test");
    let second = waiting_sign_in("again-test");
    let ended = tokio::time::timeout(Duration::from_secs(5), first).await;
    assert_eq!(
        error_of(ended.expect("first ended").unwrap()),
        "Sign-in was cancelled."
    );
    assert!(pending().lock_or_recover().contains_key("again-test"));
    cancel_sign_in("again-test");
    let ended = tokio::time::timeout(Duration::from_secs(5), second).await;
    assert_eq!(
        error_of(ended.expect("second ended").unwrap()),
        "Sign-in was cancelled."
    );
}
