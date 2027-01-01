//! Who is let in and for how long, over the real HTTPS server as
//! [`reconcile`](super::api::reconcile) starts it with core's HTTP API.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use haruspex_core::events::CoreEvent;
use haruspex_core::http_api::voice::{VoiceCaller, VoiceChannels, VoiceFuture, VoiceHost};
use haruspex_core::http_api::{AuthConfig, HttpApiState};
use haruspex_core::scope::UserFilesMode;
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::{protocol::Role, Message};
use tokio_tungstenite::WebSocketStream;

use super::api::{
    self, create_client, pair_client, revoke_client, GuestWanted, OwnerApi, OwnerApiConfig,
    OwnerHost,
};
use super::clients::Scope;
use super::forwarded::TrustedProxies;
use super::media::DataMedia;
use super::server::{BoxFuture, Dispatch};
use super::trust::{AccessMode, OwnerAccess};
use super::users::Users;
use crate::db::InstanceDb;
use crate::sync_util::LockExt;

const PASSWORD: &str = "long enough";
const LINK: &str = "the-guest-link";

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

/// Says whose conversation it is, then nothing more.
struct Listens;

impl VoiceHost for Listens {
    fn unavailable(&self) -> Option<String> {
        None
    }
    fn converse(&self, caller: VoiceCaller, page: VoiceChannels) -> VoiceFuture {
        Box::pin(async move {
            page.to_page.tell(&json!({ "user": caller.user_id }));
            std::future::pending().await
        })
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
            .with_voice(Arc::new(Listens))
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
    serve_with(access, users, UserFilesMode::Shared).await
}

async fn serve_with(access: OwnerAccess, users: &[&str], files: UserFilesMode) -> Server {
    let dir = crate::test_util::temp_dir("owner_access");
    let db = InstanceDb::open(&dir.join("haruspex.db")).unwrap();
    let all = Arc::new(Users::new(db.clone()));
    for name in users {
        all.add(name, PASSWORD, false).unwrap();
    }
    let owner = OwnerApi::from_db(db.clone());
    let mut config = HaruspexCoreConfig::headless(Arc::new(db), dir.join("models"));
    config.user_files = files;
    let core = Arc::new(HaruspexCore::new(config));
    let host = Host {
        core,
        auth: AuthConfig::new(),
        users: all,
        window: broadcast::channel(16).0,
        dir: dir.to_path_buf(),
    };
    owner.set_guest_opens_network(false);
    // For `come_from`.
    let mut proxies = TrustedProxies::default();
    proxies.add("127.0.0.1").unwrap();
    owner.set_trusted_proxies(proxies);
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
        http: client(None),
        _dir: dir,
    }
}

/// A browser on this computer, or at the address `from`.
fn client(from: Option<&str>) -> reqwest::Client {
    let from = from.map(|ip| ("x-forwarded-for".parse().unwrap(), ip.parse().unwrap()));
    reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .default_headers(from.into_iter().collect())
        .build()
        .unwrap()
}

impl Server {
    /// Send what follows from the computer at `ip`.
    fn come_from(&mut self, ip: &str) {
        self.http = client(Some(ip));
    }

    /// Turn guest chat on, or change who gets in without its link.
    async fn guests(&self, access: OwnerAccess) {
        *self.owner.wanted_guest.lock_or_recover() = Some(GuestWanted {
            token: LINK.into(),
            access,
        });
        api::reconcile(&self.owner, &self.host).await.unwrap();
    }

    /// A guest who opens the link, or comes without it: its cookie and chat.
    async fn guest(&self, link: bool) -> (String, String) {
        let r = if link {
            let join = json!({ "token": LINK });
            self.post("/api/v1/auth/session", "", join).await
        } else {
            self.session("").await
        };
        assert_eq!(r.status(), 200);
        let cookies = jar("", &r);
        let role: Value = r.json().await.unwrap();
        assert_eq!(role["role"], "guest");
        (cookies, role["conversation_id"].as_str().unwrap().into())
    }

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

    /// A conversation, and whose it is.
    async fn talk(&self, cookie: &str) -> (Talk, Value) {
        let asks = self.events("/api/v1/voice", cookie);
        let r = asks
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 101);
        let socket = r.upgrade().await.unwrap();
        let mut talk = WebSocketStream::from_raw_socket(socket, Role::Client, None).await;
        let start = json!({ "type": "start", "takeTurns": false });
        talk.send(Message::text(start.to_string())).await.unwrap();
        let told = talk.next().await.unwrap().unwrap().into_text().unwrap();
        let told: Value = serde_json::from_str(&told).unwrap();
        (talk, told["user"].clone())
    }

    /// Write `text` in one of `user`'s chats, and in the window.
    fn write(&self, user: Option<&str>, text: &str) {
        self.write_in("c1", user, text);
        let _ = self.host.window.send(json!({ "type": "x", "text": text }));
    }

    fn write_in(&self, chat: &str, user: Option<&str>, text: &str) {
        self.host
            .core
            .events
            .for_user(user)
            .publish(CoreEvent::TokenDelta {
                session_id: chat.into(),
                turn_id: "t1".into(),
                delta: text.into(),
                provisional: false,
            });
    }
}

type Talk = WebSocketStream<reqwest::Upgraded>;

/// The code that a conversation closes with, or none while it goes on.
async fn closes(talk: &mut Talk, within: Duration) -> Option<u16> {
    let read = async {
        while let Some(Ok(message)) = talk.next().await {
            if let Message::Close(frame) = message {
                return frame.map(|f| f.code.into());
            }
        }
        None
    };
    tokio::time::timeout(within, read).await.unwrap_or(None)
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
        by: None,
    });
    assert!(hears(&mut bobs, "still-here").await);
}

/// A user's own settings reach their other pages, and nobody else's.
#[tokio::test]
async fn a_users_own_settings_change_is_told_to_their_pages_only() {
    let own_files = UserFilesMode::PerUser {
        prepare: None,
        workspaces: None,
    };
    // The first is an admin, whose changes are the server's.
    let names = ["root", "ann", "bob"];
    let s = serve_with(OwnerAccess::default(), &names, own_files).await;
    let ann = s.signed_in("ann").await;
    let bob = s.signed_in("bob").await;
    let (mut anns, mut bobs) = (s.open(CORE, &ann).await, s.open(CORE, &bob).await);
    let save = json!({ "section": "ui", "payload": { "theme": "dark" }, "by": "bobs-laptop" });
    for (cmd, args) in [
        ("settings_update_section", save),
        ("settings_reset_defaults", json!({})),
    ] {
        let r = s.post(&format!("/api/v1/rpc/{cmd}"), &bob, args).await;
        assert_eq!(r.status(), 200, "{cmd}");
        assert!(hears(&mut bobs, "settingsChanged").await, "{cmd}");
    }
    let bobs_id = s.host.users.by_name("bob").unwrap().id;
    s.write(Some(&bobs_id), "bob's");
    let anns_id = s.host.users.by_name("ann").unwrap().id;
    s.write(Some(&anns_id), "the next thing");
    let first = anns.chunk().await.unwrap().unwrap();
    let first = String::from_utf8_lossy(&first);
    assert!(first.contains("the next thing"), "{first}");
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
async fn a_conversation_is_its_users_and_ends_with_their_access() {
    let s = serve(OwnerAccess::default(), &["ann", "bob"]).await;
    let ann = s.host.users.by_name("ann").unwrap().id;
    let bob = s.host.users.by_name("bob").unwrap().id;
    let (phone, cookies) = s.paired(Some(&ann)).await;
    let (mut anns, whose) = s.talk(&cookies).await;
    assert_eq!(whose, ann);
    let (mut bobs, whose) = s.talk(&s.signed_in("bob").await).await;
    assert_eq!(whose, bob);
    let laptop = s.signed_in("ann").await;
    let (mut other, _) = s.talk(&laptop).await;

    assert_eq!(revoke_client(&s.owner, &phone), Ok(true));
    let soon = Duration::from_secs(3);
    assert_eq!(closes(&mut anns, soon).await, Some(4004));
    let r = s.post("/api/v1/auth/logout", &laptop, json!({})).await;
    assert_eq!(r.status(), 200);
    assert_eq!(closes(&mut other, soon).await, Some(4004));

    assert_eq!(closes(&mut bobs, Duration::from_millis(200)).await, None);
    s.owner
        .wanted_owner
        .lock_or_recover()
        .as_mut()
        .unwrap()
        .enabled = false;
    let stops = api::reconcile(&s.owner, &s.host);
    let (code, stopped) = tokio::join!(closes(&mut bobs, soon), stops);
    assert_eq!(code, Some(4005));
    assert!(!stopped.unwrap().running);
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

/// Guest chat's "These computers".
fn these(computers: &[&str]) -> OwnerAccess {
    OwnerAccess {
        mode: AccessMode::Trusted,
        trusted_hosts: computers.iter().map(|c| c.to_string()).collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn owners_from_this_computer_only_leaves_the_guests_connected() {
    let mut s = serve(OwnerAccess::default(), &[]).await;
    s.owner.set_guest_opens_network(true);
    let all_networks = |s: &Server, on: bool| {
        let mut owner = s.owner.wanted_owner.lock_or_recover();
        owner.as_mut().unwrap().bind_all = on;
    };
    all_networks(&s, true);
    s.guests(OwnerAccess::default()).await;

    let (_, here) = s.paired(None).await;
    let mut kept = [s.open(CORE, &here).await, s.open(WINDOW, &here).await];
    s.come_from("192.168.1.5");
    let (_, phone) = s.paired(None).await;
    let cut = [s.open(CORE, &phone).await, s.open(WINDOW, &phone).await];
    let op = json!({ "type": "session.list" });
    let answered = s.post("/api/v1/op", &phone, op.clone()).await.status();
    assert_ne!(answered, 401);
    let (guest, chat) = s.guest(true).await;
    let mut guests = s.open(CORE, &guest).await;

    all_networks(&s, false);
    api::reconcile(&s.owner, &s.host).await.unwrap();
    s.write(None, "after");
    s.write_in(&chat, None, "to the guest");
    for stream in cut {
        assert!(ends(stream).await);
    }
    for stream in &mut kept {
        assert!(hears(stream, "after").await);
    }
    // The same stream: the server didn't restart.
    assert!(hears(&mut guests, "to the guest").await);
    let refused = s.post("/api/v1/op", &phone, op.clone()).await;
    assert_eq!(refused.status(), 401);
    for path in [CORE, WINDOW, "/api/v1/health"] {
        let again = s.events(path, &phone).send().await.unwrap();
        assert_eq!(again.status(), 401, "{path}");
    }

    all_networks(&s, true);
    api::reconcile(&s.owner, &s.host).await.unwrap();
    let again = s.post("/api/v1/op", &phone, op).await;
    assert_eq!(again.status(), answered);
    s.write_in(&chat, None, "still there");
    assert!(hears(&mut guests, "still there").await);
}

#[tokio::test]
async fn a_guest_without_the_link_loses_access_with_its_computer() {
    let mut s = serve(OwnerAccess::default(), &[]).await;
    let (phone, tablet) = ("192.168.1.5", "192.168.1.6");
    s.guests(these(&[phone, tablet])).await;
    s.come_from(tablet);
    let (tablets, tablets_chat) = s.guest(false).await;
    let mut tablets_page = s.open(CORE, &tablets).await;
    s.come_from(phone);
    // On the same phone, one who has the link and one who hasn't.
    let (linked, linked_chat) = s.guest(true).await;
    let mut linked_page = s.open(CORE, &linked).await;
    let (phones, _) = s.guest(false).await;
    let new_chat = |cookies: String| {
        let s = &s;
        async move { s.post("/api/v1/guest/new-chat", &cookies, json!({})).await }
    };
    // Its next chat's cookie is no better than its first.
    let next = jar(&phones, &new_chat(phones.clone()).await);
    assert_ne!(next, phones);
    let phones_pages = [s.open(CORE, &phones).await, s.open(CORE, &next).await];

    s.guests(these(&[tablet])).await;
    for page in phones_pages {
        assert!(ends(page).await);
    }
    for cookies in [&phones, &next] {
        assert_eq!(s.session(cookies).await.status(), 401);
        assert_eq!(new_chat(cookies.clone()).await.status(), 401);
    }
    assert_eq!(s.session(&linked).await.status(), 200);
    s.write_in(&linked_chat, None, "by link");
    s.write_in(&tablets_chat, None, "still allowed");
    assert!(hears(&mut linked_page, "by link").await);
    assert!(hears(&mut tablets_page, "still allowed").await);

    // The link only: the last computer goes, and the link still works.
    s.guests(OwnerAccess::default()).await;
    assert!(ends(tablets_page).await);
    s.write_in(&linked_chat, None, "by link still");
    assert!(hears(&mut linked_page, "by link still").await);
    let (by_link_now, _) = s.guest(true).await;
    assert_eq!(s.session(&by_link_now).await.status(), 200);
}

#[tokio::test]
async fn a_guest_whose_computer_stays_allowed_keeps_its_page_open() {
    let s = serve(OwnerAccess::default(), &[]).await;
    s.guests(OwnerAccess {
        mode: AccessMode::Lan,
        ..Default::default()
    })
    .await;
    let (guest, chat) = s.guest(false).await;
    let mut page = s.open(CORE, &guest).await;
    // Allowed by another rule, then with another computer off the list.
    for access in [these(&["localhost", "192.168.1.5"]), these(&["localhost"])] {
        s.guests(access).await;
        s.write_in(&chat, None, "still here");
        assert!(hears(&mut page, "still here").await);
        assert_eq!(s.session(&guest).await.status(), 200);
    }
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
        assert!(set.starts_with("__Host-haruspex_session=hsx_"));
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

/// `path` from the session `id`, as the browser with `cookie` downloads it:
/// a link the browser fetches by itself, so no `X-Haruspex` header.
async fn downloads(s: &Server, cookie: &str, id: &str, path: &str) -> reqwest::Response {
    s.http
        .get(format!("{}/api/v1/code-session/{id}/download", s.base))
        .query(&[("path", path)])
        .header("Cookie", cookie)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_code_sessions_files_download_for_its_own_user_alone() {
    let outer = crate::test_util::temp_dir("owner_download");
    let project = outer.join("ann/my game");
    let own_files = UserFilesMode::PerUser {
        prepare: None,
        workspaces: Some(outer.to_path_buf()),
    };
    // The first is an admin, whom no folders hold.
    let names = ["root", "ann", "bob"];
    let s = serve_with(OwnerAccess::default(), &names, own_files).await;
    let (ann, bob) = (s.signed_in("ann").await, s.signed_in("bob").await);
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("index.html"), "<script>x()</script>").unwrap();
    // Bigger than one chunk, so the zip is sent in several.
    let noise: Vec<u8> = (0..700_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    std::fs::write(project.join("src/é.bin"), &noise).unwrap();
    std::fs::write(outer.join("ann/secret.txt"), "no").unwrap();
    std::fs::create_dir_all(outer.join("shared")).unwrap();
    std::fs::write(outer.join("shared/a.txt"), "no").unwrap();
    let ann_id = s.host.users.by_name("ann").unwrap().id;
    let db = s.host.core.scopes.get(Some(&ann_id)).unwrap().db;
    let id = db
        .create_code_session(&project.to_string_lossy(), None, None)
        .unwrap()
        .id;

    let r = downloads(&s, &ann, &id, "index.html").await;
    assert_eq!(r.status(), 200);
    // Never a page of this origin's.
    assert_eq!(r.headers()["content-type"], "application/octet-stream");
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    assert_eq!(
        r.headers()["content-disposition"],
        "attachment; filename*=UTF-8''index.html"
    );
    assert_eq!(r.text().await.unwrap(), "<script>x()</script>");

    let r = downloads(&s, &ann, &id, "").await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "application/zip");
    assert_eq!(
        r.headers()["content-disposition"],
        "attachment; filename*=UTF-8''my%20game.zip"
    );
    let bytes = std::io::Cursor::new(r.bytes().await.unwrap().to_vec());
    let mut zip = zip::ZipArchive::new(bytes).unwrap();
    let mut kept = Vec::new();
    let mut entry = zip.by_name("my game/src/é.bin").unwrap();
    std::io::Read::read_to_end(&mut entry, &mut kept).unwrap();
    assert!(kept == noise);

    for path in ["../secret.txt", "nope.txt"] {
        assert_eq!(downloads(&s, &ann, &id, path).await.status(), 404, "{path}");
    }
    assert_eq!(downloads(&s, &bob, &id, "index.html").await.status(), 404);
    assert_eq!(downloads(&s, "", &id, "index.html").await.status(), 401);

    // A session in a folder that is no longer hers.
    let lost = db
        .create_code_session(&outer.join("shared").to_string_lossy(), None, None)
        .unwrap()
        .id;
    assert_eq!(downloads(&s, &ann, &lost, "a.txt").await.status(), 404);
}
