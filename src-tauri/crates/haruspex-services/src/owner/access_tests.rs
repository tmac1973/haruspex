//! Who is let in and for how long, over the real HTTPS server as
//! [`reconcile`](super::api::reconcile) starts it with core's HTTP API.

use std::sync::Arc;
use std::time::Duration;

use haruspex_core::events::CoreEvent;
use haruspex_core::http_api::{AuthConfig, HttpApiState};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};
use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::api::{
    self, create_client, pair_client, revoke_client, GuestWanted, OwnerApi, OwnerApiConfig,
    OwnerHost,
};
use super::clients::Scope;
use super::media::DataMedia;
use super::server::{BoxFuture, Dispatch};
use super::trust::{AccessMode, OwnerAccess};
use super::users::Users;
use crate::db::InstanceDb;
use crate::sync_util::LockExt;

const PASSWORD: &str = "long enough";

/// A window whose events the test sends.
struct Window(broadcast::Sender<Value>);

impl Dispatch for Window {
    fn op(&self, _: Value) -> BoxFuture<Result<Value, String>> {
        Box::pin(async { Ok(Value::Null) })
    }
    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.0.subscribe()
    }
}

struct Host {
    core: Arc<HaruspexCore>,
    auth: AuthConfig,
    users: Arc<Users>,
    window: broadcast::Sender<Value>,
    dir: std::path::PathBuf,
}

impl OwnerHost for Host {
    fn auth(&self) -> &AuthConfig {
        &self.auth
    }
    fn media(&self) -> Result<DataMedia, String> {
        let cache = self.dir.join("cache");
        Ok(DataMedia::new(self.core.scopes.clone(), cache))
    }
    fn core_api(&self, media: Arc<DataMedia>) -> HttpApiState {
        let chat = Arc::new(haruspex_core::chat::ChatTurnService::new(self.core.clone()));
        let jobs = Arc::new(haruspex_core::jobs::JobRunner::new(self.core.clone()));
        HttpApiState::new(self.core.clone(), chat, jobs, self.auth.clone())
            .with_media(media)
            .with_secure_cookies(true)
    }
    fn dispatch(&self) -> Arc<dyn Dispatch> {
        Arc::new(Window(self.window.clone()))
    }
    fn set_engine(&self, _: bool) {}
    fn users(&self) -> Option<Arc<Users>> {
        Some(self.users.clone())
    }
}

struct Server {
    host: Host,
    owner: OwnerApi,
    base: String,
    http: reqwest::Client,
    _dir: crate::test_util::TestDir,
}

async fn serve(access: OwnerAccess, users: &[&str]) -> Server {
    let dir = crate::test_util::temp_dir("owner_access");
    let db = InstanceDb::open(&dir.join("haruspex.db")).unwrap();
    let all = Arc::new(Users::new(db.clone()));
    for name in users {
        all.add(name, PASSWORD, false).unwrap();
    }
    let owner = OwnerApi::from_db(db.clone());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        Arc::new(db),
        dir.join("models"),
    )));
    let host = Host {
        core,
        auth: AuthConfig::new(),
        users: all,
        window: broadcast::channel(16).0,
        dir: dir.to_path_buf(),
    };
    owner.set_guest_opens_network(false);
    *owner.wanted_owner.lock_or_recover() = Some(OwnerApiConfig {
        enabled: true,
        port: 0,
        bind_all: false,
        access,
    });
    let port = api::reconcile(&owner, &host).await.unwrap().port.unwrap();
    // As asked for from here on, or the next reconcile would restart it.
    owner.wanted_owner.lock_or_recover().as_mut().unwrap().port = port;
    Server {
        host,
        owner,
        base: format!("https://127.0.0.1:{port}"),
        http: reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .build()
            .unwrap(),
        _dir: dir,
    }
}

impl Server {
    async fn post(&self, path: &str, cookie: &str, body: Value) -> reqwest::Response {
        self.http
            .post(format!("{}{path}", self.base))
            .header("X-Haruspex", "1")
            .header("Cookie", cookie)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn session(&self, cookie: &str) -> reqwest::Response {
        self.http
            .get(format!("{}/api/v1/session", self.base))
            .header("X-Haruspex", "1")
            .header("Cookie", cookie)
            .send()
            .await
            .unwrap()
    }

    /// A browser paired by a new device's link: the device and its cookie.
    async fn paired(&self, user: Option<&str>) -> (String, String) {
        let made = create_client(&self.owner, "Phone", &Scope::ALL, user).unwrap();
        let r = self
            .post(
                "/api/v1/auth/session",
                "",
                json!({ "token": made.pair_code }),
            )
            .await;
        assert_eq!(r.status(), 200);
        (made.client.id, jar("", &r))
    }

    async fn signed_in(&self, name: &str) -> String {
        let body = json!({ "name": name, "password": PASSWORD });
        let r = self.post("/api/v1/auth/login", "", body).await;
        assert_eq!(r.status(), 200);
        jar("", &r)
    }

    fn events(&self, path: &str, cookie: &str) -> reqwest::RequestBuilder {
        self.http
            .get(format!("{}{path}", self.base))
            .header("X-Haruspex", "1")
            .header("Cookie", cookie)
    }

    /// An open event stream, past its first frame.
    async fn open(&self, path: &str, cookie: &str) -> reqwest::Response {
        let mut r = self.events(path, cookie).send().await.unwrap();
        assert_eq!(r.status(), 200);
        let first = String::from_utf8(r.chunk().await.unwrap().unwrap().to_vec()).unwrap();
        assert!(first.contains("ready"), "{first}");
        r
    }

    /// Write `text` in one of `user`'s chats, and in the window.
    fn write(&self, user: Option<&str>, text: &str) {
        self.host
            .core
            .events
            .for_user(user)
            .publish(CoreEvent::TokenDelta {
                session_id: "c1".into(),
                turn_id: "t1".into(),
                delta: text.into(),
                provisional: false,
            });
        let _ = self.host.window.send(json!({ "type": "x", "text": text }));
    }
}

/// `cookies` after a browser took what `r` sets, or removes.
fn jar(cookies: &str, r: &reqwest::Response) -> String {
    let mut pairs: Vec<String> = cookies
        .split("; ")
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    for set in r.headers().get_all("set-cookie") {
        let set = set.to_str().unwrap();
        let pair = set.split(';').next().unwrap();
        let name = pair.split_once('=').unwrap().0;
        pairs.retain(|p| p.split_once('=').unwrap().0 != name);
        if !set.contains("Max-Age=0") {
            pairs.push(pair.into());
        }
    }
    pairs.join("; ")
}

/// The stream ends without a word more.
async fn ends(mut stream: reqwest::Response) -> bool {
    let next = tokio::time::timeout(Duration::from_secs(3), stream.chunk()).await;
    matches!(next, Ok(Ok(None)))
}

async fn hears(stream: &mut reqwest::Response, text: &str) -> bool {
    let read = async {
        while let Ok(Some(chunk)) = stream.chunk().await {
            if String::from_utf8_lossy(&chunk).contains(text) {
                return true;
            }
        }
        false
    };
    tokio::time::timeout(Duration::from_secs(3), read)
        .await
        .unwrap_or(false)
}

const CORE: &str = "/api/v1/events";
const WINDOW: &str = "/api/v1/op/events";

#[tokio::test]
async fn revoking_a_device_ends_its_open_streams_and_no_one_elses() {
    let s = serve(OwnerAccess::default(), &[]).await;
    let (phone, phone_jar) = s.paired(None).await;
    let (_, laptop_jar) = s.paired(None).await;
    for path in [CORE, WINDOW] {
        let mut stream = s.open(path, &phone_jar).await;
        s.write(None, "before");
        assert!(hears(&mut stream, "before").await, "{path}");
    }
    let (core, window) = (
        s.open(CORE, &phone_jar).await,
        s.open(WINDOW, &phone_jar).await,
    );
    let mut others = [
        s.open(CORE, &laptop_jar).await,
        s.open(WINDOW, &laptop_jar).await,
    ];
    assert_eq!(revoke_client(&s.owner, &phone), Ok(true));
    s.write(None, "after");
    assert!(ends(core).await);
    assert!(ends(window).await);
    for stream in &mut others {
        assert!(hears(stream, "after").await);
    }
    // And the page isn't let back in.
    for path in [CORE, WINDOW] {
        let again = s.events(path, &phone_jar).send().await.unwrap();
        assert_eq!(again.status(), 401, "{path}");
    }
}

#[tokio::test]
async fn a_new_link_for_a_device_ends_what_the_old_one_opened() {
    let s = serve(OwnerAccess::default(), &[]).await;
    let (phone, old) = s.paired(None).await;
    let stream = s.open(CORE, &old).await;
    pair_client(&s.owner, &phone).unwrap();
    s.write(None, "after");
    assert!(ends(stream).await);
}

#[tokio::test]
async fn a_new_password_or_removal_ends_that_users_streams_only() {
    let s = serve(OwnerAccess::default(), &["ann", "bob"]).await;
    let ann = s.host.users.by_name("ann").unwrap().id;
    let bob = s.host.users.by_name("bob").unwrap().id;
    // The administrator's routes make their own `Users` over the database.
    let users = Users::new(s.host.core.db.as_ref().clone());

    let mut anns = s.open(CORE, &s.signed_in("ann").await).await;
    let bobs = s.open(CORE, &s.signed_in("bob").await).await;
    users.set_password(&bob, "another one").unwrap();
    s.write(Some(&bob), "bob's");
    s.write(Some(&ann), "ann's");
    assert!(ends(bobs).await);
    assert!(hears(&mut anns, "ann's").await);

    users.set_password(&bob, PASSWORD).unwrap();
    let bobs = s.open(CORE, &s.signed_in("bob").await).await;
    let (_, device) = s.paired(Some(&bob)).await;
    let device = s.open(CORE, &device).await;
    users.remove(&bob).unwrap();
    s.write(Some(&bob), "bob's");
    s.write(Some(&ann), "ann's again");
    assert!(ends(bobs).await);
    assert!(ends(device).await);
    assert!(hears(&mut anns, "ann's again").await);
}

#[tokio::test]
async fn signing_out_ends_the_browsers_other_pages() {
    let s = serve(OwnerAccess::default(), &["ann", "bob"]).await;
    let ann = s.host.users.by_name("ann").unwrap().id;
    let mut bobs = s.open(CORE, &s.signed_in("bob").await).await;
    let password = s.signed_in("ann").await;
    let (_, device) = s.paired(Some(&ann)).await;
    for cookies in [password, device] {
        let (core, window) = (s.open(CORE, &cookies).await, s.open(WINDOW, &cookies).await);
        let r = s.post("/api/v1/auth/logout", &cookies, json!({})).await;
        assert_eq!(r.status(), 200);
        s.write(Some(&ann), "after");
        assert!(ends(core).await);
        assert!(ends(window).await);
        // The browser holds nothing that signs it in.
        assert_eq!(s.session(&jar(&cookies, &r)).await.status(), 401);
    }
    s.host.core.events.publish(CoreEvent::SettingsChanged {
        section: "still-here".into(),
    });
    assert!(hears(&mut bobs, "still-here").await);
}

#[tokio::test]
async fn turning_remote_control_off_ends_every_stream() {
    let s = serve(OwnerAccess::default(), &[]).await;
    let (_, cookies) = s.paired(None).await;
    let streams = [s.open(CORE, &cookies).await, s.open(WINDOW, &cookies).await];
    (s.owner.wanted_owner.lock_or_recover())
        .as_mut()
        .unwrap()
        .enabled = false;
    let started = std::time::Instant::now();
    assert!(!api::reconcile(&s.owner, &s.host).await.unwrap().running);
    // The streams don't hold the stopping server up for its whole grace.
    assert!(started.elapsed() < crate::server_util::SHUTDOWN_GRACE);
    s.write(None, "after");
    for stream in streams {
        assert!(ends(stream).await);
    }
}

#[tokio::test]
async fn a_page_connects_again_after_the_server_restarts() {
    let s = serve(OwnerAccess::default(), &[]).await;
    let (_, cookies) = s.paired(None).await;
    let stream = s.open(CORE, &cookies).await;
    s.owner.shutdown().await;
    assert!(ends(stream).await);
    api::reconcile(&s.owner, &s.host).await.unwrap();
    let mut again = s.open(CORE, &cookies).await;
    s.write(None, "back");
    assert!(hears(&mut again, "back").await);
}

#[tokio::test]
async fn a_computer_no_longer_trusted_hears_nothing_more() {
    let lan = OwnerAccess {
        mode: AccessMode::Lan,
        ..Default::default()
    };
    let s = serve(lan.clone(), &[]).await;
    let (_, device) = s.paired(None).await;
    let mut kept = s.open(CORE, &device).await;
    let trusted = [s.open(CORE, "").await, s.open(WINDOW, "").await];
    s.owner.trust().set(OwnerAccess::default());
    s.write(None, "after");
    for stream in trusted {
        assert!(ends(stream).await);
    }
    assert!(hears(&mut kept, "after").await);

    // Nor once the server has users: a trusted computer is none of them.
    s.owner.trust().set(lan);
    let trusted = s.open(CORE, "").await;
    s.host.users.add("ann", PASSWORD, true).unwrap();
    s.write(None, "after users");
    assert!(ends(trusted).await);
}

#[tokio::test]
async fn a_new_guest_link_ends_the_old_links_guests_streams() {
    let s = serve(OwnerAccess::default(), &[]).await;
    let guests = |token: &str| {
        *s.owner.wanted_guest.lock_or_recover() = Some(GuestWanted {
            token: token.into(),
            access: OwnerAccess::default(),
        });
    };
    guests("first-link");
    api::reconcile(&s.owner, &s.host).await.unwrap();
    let join = json!({ "token": "first-link" });
    let r = s.post("/api/v1/auth/session", "", join).await;
    let stream = s.open(CORE, &jar("", &r)).await;
    let (_, device) = s.paired(None).await;
    let mut owners = s.open(CORE, &device).await;
    guests("second-link");
    api::reconcile(&s.owner, &s.host).await.unwrap();
    s.write(None, "after");
    assert!(ends(stream).await);
    assert!(hears(&mut owners, "after").await);
}

#[tokio::test]
async fn a_paired_browser_stays_signed_in_when_it_closes() {
    let s = serve(OwnerAccess::default(), &[]).await;
    let made = create_client(&s.owner, "Phone", &Scope::ALL, None).unwrap();
    let body = json!({ "token": made.pair_code });
    let paired = s.post("/api/v1/auth/session", "", body).await;
    let loaded = s.session(&jar("", &paired)).await;
    // From pairing, and again from each page load.
    for r in [&paired, &loaded] {
        assert_eq!(r.status(), 200);
        let set = r.headers()["set-cookie"].to_str().unwrap();
        assert!(set.starts_with("haruspex_session=hsx_"));
        assert!(set.contains("; Max-Age=31536000"), "{set}");
        assert!(set.contains("; Secure") && set.contains("; HttpOnly"));
    }
    // A longer-lived cookie is still no good once revoked, and goes.
    revoke_client(&s.owner, &made.client.id).unwrap();
    let refused = s.session(&jar("", &paired)).await;
    assert_eq!(refused.status(), 401);
    assert_eq!(jar(&jar("", &paired), &refused), "");
}

#[tokio::test]
async fn a_computer_listed_by_name_gets_in_from_the_start() {
    let listed = |name: &str| OwnerAccess {
        mode: AccessMode::Trusted,
        trusted_hosts: vec![name.into()],
        ..Default::default()
    };
    let s = serve(listed("localhost"), &[]).await;
    assert_eq!(s.session("").await.status(), 200);
    let other = serve(listed("no-such-host.invalid"), &[]).await;
    assert_eq!(other.session("").await.status(), 401);
}
