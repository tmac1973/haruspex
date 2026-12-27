//! `/api/v1/voice` over an in-memory connection and a clock that jumps, with a
//! host that only passes things on.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{HeaderName, HeaderValue};
use axum::serve::Listener;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{sleep, timeout, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::WebSocketStream;

use haruspex_core::chat::ChatTurnService;
use haruspex_core::db::InstanceDb;
use haruspex_core::http_api::{
    build_router, AuthConfig, FromPage, HttpApiState, OwnerScopes, Role, TokenValidator,
    VoiceCaller, VoiceChannels, VoiceFuture, VoiceHost, VoiceOrder,
};
use haruspex_core::jobs::JobRunner;
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

const VOICE: &str = "/api/v1/voice";
const OWNER: (&str, &str) = ("authorization", "Bearer owner");
const READER: (&str, &str) = ("authorization", "Bearer reader");
const GUEST: (&str, &str) = ("authorization", "Bearer guest");

/// One conversation, as the host sees it.
struct Talk {
    who: VoiceCaller,
    page: VoiceChannels,
    over: oneshot::Sender<Result<(), String>>,
    /// Turns true when it was dropped.
    dropped: watch::Receiver<bool>,
}

struct Dropped(watch::Sender<bool>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

struct Host {
    mute: Mutex<Option<String>>,
    talks: mpsc::UnboundedSender<Talk>,
}

impl VoiceHost for Host {
    fn unavailable(&self) -> Option<String> {
        self.mute.lock().unwrap().clone()
    }

    fn converse(&self, who: VoiceCaller, page: VoiceChannels) -> VoiceFuture {
        let (over, ended) = oneshot::channel();
        let (dropped, seen) = watch::channel(false);
        let to_page = page.to_page.clone();
        let dropped = Dropped(dropped);
        let _ = self.talks.send(Talk {
            who,
            page,
            over,
            dropped: seen,
        });
        Box::pin(async move {
            let _dropped = dropped;
            // As the engine does when its conversation is dropped.
            let engine = TellsOfItsEnd(to_page);
            let ended = ended.await.unwrap();
            if ended.is_err() {
                // It never ran.
                std::mem::forget(engine);
            }
            ended
        })
    }
}

struct TellsOfItsEnd(haruspex_core::http_api::ToPage);

impl Drop for TellsOfItsEnd {
    fn drop(&mut self) {
        self.0.tell(&json!({ "type": "Stopped" }));
    }
}

/// `reader` may only look, `owner`, `one`, `two` and so on may talk.
struct Devices(Arc<Mutex<Vec<&'static str>>>);

impl TokenValidator for Devices {
    fn validate(&self, token: &str) -> Option<Role> {
        if self.0.lock().unwrap().contains(&token) {
            return None;
        }
        let user = |id: &str| Role::owner_all().for_user(Some(id.to_string()));
        match token {
            "reader" => Some(Role::owner_with_scopes(OwnerScopes::READ_ONLY)),
            "guest" => None,
            _ => Some(user(token)),
        }
    }
}

/// Connections that come through a channel.
struct Door(mpsc::UnboundedReceiver<DuplexStream>);

impl Listener for Door {
    type Io = DuplexStream;
    type Addr = ();

    async fn accept(&mut self) -> (DuplexStream, ()) {
        match self.0.recv().await {
            Some(io) => (io, ()),
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Server {
    door: mpsc::UnboundedSender<DuplexStream>,
    host: Arc<Host>,
    talks: mpsc::UnboundedReceiver<Talk>,
    revoked: Arc<Mutex<Vec<&'static str>>>,
    stop: watch::Sender<bool>,
}

type Page = WebSocketStream<DuplexStream>;

impl Server {
    fn new() -> Self {
        Self::with(|state, host| state.with_voice(host))
    }

    fn with(voice: impl FnOnce(HttpApiState, Arc<Host>) -> HttpApiState) -> Self {
        let db = Arc::new(InstanceDb::open_in_memory());
        let config = HaruspexCoreConfig::headless(db, std::env::temp_dir());
        let core = Arc::new(HaruspexCore::new(config));
        core.redactor.register("hf_secret_token");
        let chat = Arc::new(ChatTurnService::new(core.clone()));
        let jobs = Arc::new(JobRunner::new(core.clone()));
        let auth = AuthConfig::new();
        let revoked = Arc::default();
        auth.set_token_validator(Some(Arc::new(Devices(Arc::clone(&revoked)))));
        auth.add_guest_token("guest", "a-chat", vec![]);
        let (given, talks) = mpsc::unbounded_channel();
        let host = Arc::new(Host {
            mute: Mutex::new(None),
            talks: given,
        });
        let (stop, stopping) = watch::channel(false);
        let state = HttpApiState::new(core, chat, jobs, auth).with_stopping(stopping);
        let app = build_router(voice(state, Arc::clone(&host)));
        let (door, come_in) = mpsc::unbounded_channel();
        tokio::spawn(async move { axum::serve(Door(come_in), app).await });
        Self {
            door,
            host,
            talks,
            revoked,
            stop,
        }
    }

    /// A connection that holds `room` bytes on their way.
    fn come(&self, room: usize) -> DuplexStream {
        let (mine, theirs) = tokio::io::duplex(room);
        self.door.send(theirs).unwrap();
        mine
    }

    async fn open(&self, room: usize, headers: &[(&'static str, &str)]) -> Result<Page, u16> {
        let mut request = format!("ws://haruspex{VOICE}")
            .into_client_request()
            .unwrap();
        for (name, value) in headers {
            let value = HeaderValue::from_str(value).unwrap();
            let name = HeaderName::from_static(name);
            request.headers_mut().insert(name, value);
        }
        match tokio_tungstenite::client_async(request, self.come(room)).await {
            Ok((page, _)) => Ok(page),
            Err(Error::Http(answer)) => Err(answer.status().as_u16()),
            Err(e) => panic!("{e}"),
        }
    }

    /// A page of the device `token`, which has said `start`.
    async fn start(&self, token: &str) -> Page {
        self.start_with_room(token, 1 << 20).await
    }

    async fn start_with_room(&self, token: &str, room: usize) -> Page {
        let bearer = format!("Bearer {token}");
        let headers = [("authorization", bearer.as_str())];
        let mut page = self.open(room, &headers).await.unwrap();
        order(&mut page, json!({ "type": "start", "takeTurns": false })).await;
        page
    }

    /// A page of `token` and its conversation.
    async fn talk(&mut self, token: &str) -> (Page, Talk) {
        let page = self.start(token).await;
        (page, self.talks.recv().await.unwrap())
    }

    /// An ordinary request.
    async fn get(&self, path: &str, headers: &[(&str, &str)]) -> (u16, Value) {
        let mut io = self.come(1 << 16);
        let headers: String = headers
            .iter()
            .map(|(n, v)| format!("{n}: {v}\r\n"))
            .collect();
        let head = format!("GET {path} HTTP/1.1\r\nhost: haruspex\r\nconnection: close\r\n");
        io.write_all(format!("{head}{headers}\r\n").as_bytes())
            .await
            .unwrap();
        let mut answer = String::new();
        io.read_to_string(&mut answer).await.unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    async fn ready(&self, headers: &[(&str, &str)]) -> (u16, bool, String) {
        let (status, body) = self.get("/api/v1/voice/ready", headers).await;
        let reason = body["reason"].as_str().unwrap_or_default().to_string();
        (status, body["ready"].as_bool().unwrap(), reason)
    }
}

async fn order(page: &mut Page, order: Value) {
    page.send(Message::text(order.to_string())).await.unwrap();
}

/// The next message that isn't a ping.
async fn next(page: &mut Page) -> Option<Message> {
    loop {
        match page.next().await? {
            Ok(Message::Ping(_)) => {}
            Ok(message) => return Some(message),
            Err(_) => return None,
        }
    }
}

async fn next_json(page: &mut Page) -> Value {
    match next(page).await {
        Some(Message::Text(text)) => serde_json::from_str(&text).unwrap(),
        other => panic!("{other:?}"),
    }
}

/// How the socket closes: the error it is told, and the code.
async fn end(page: &mut Page) -> (String, Option<u16>) {
    let mut error = String::new();
    loop {
        match next(page).await {
            Some(Message::Text(text)) => {
                let told: Value = serde_json::from_str(&text).unwrap();
                match told["type"].as_str().unwrap() {
                    "Error" => error = told["message"].as_str().unwrap().into(),
                    "alive" => {}
                    other => panic!("{other} came before the end"),
                }
            }
            Some(Message::Close(frame)) => return (error, frame.map(|f| f.code.into())),
            Some(_) => {}
            None => return (error, None),
        }
    }
}

async fn is_dropped(talk: &mut Talk) {
    let dropped = talk.dropped.wait_for(|dropped| *dropped);
    timeout(Duration::from_secs(1), dropped)
        .await
        .expect("the conversation goes on")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn only_a_device_that_may_drive_gets_in() {
    let server = Server::new();
    let refused =
        async |headers: &[(&'static str, &str)]| server.open(1 << 16, headers).await.err();
    assert_eq!(refused(&[]).await, Some(401));
    assert_eq!(refused(&[GUEST]).await, Some(403));
    assert_eq!(refused(&[READER]).await, Some(403));
    let elsewhere = ("origin", "https://evil.example");
    assert_eq!(refused(&[OWNER, elsewhere]).await, Some(403));
    assert_eq!(
        refused(&[OWNER, ("origin", "https://haruspex")]).await,
        None
    );
    let (status, _) = server.get(VOICE, &[OWNER]).await;
    assert_eq!(status, 400, "an ordinary request is no conversation");
}

#[tokio::test(start_paused = true)]
async fn ready_says_why_not() {
    let mut server = Server::new();
    let no = |status, reason: &str| (status, false, reason.to_string());
    assert_eq!(server.ready(&[OWNER]).await, (200, true, String::new()));
    let signed_out = no(401, "Sign in to talk with Haruspex.");
    assert_eq!(server.ready(&[]).await, signed_out);
    let guest = no(403, "Guests can't talk with Haruspex.");
    assert_eq!(server.ready(&[GUEST]).await, guest);
    let why = "This device needs the Drive permission to talk with Haruspex.";
    assert_eq!(server.ready(&[READER]).await, no(403, why));
    let elsewhere = ("origin", "https://evil.example");
    assert_eq!(server.ready(&[OWNER, elsewhere]).await.0, 403);

    let mut held = vec![];
    for token in ["one", "two", "three", "four"] {
        held.push(server.talk(token).await);
    }
    let full = "Haruspex already holds 4 conversations. Try again later.";
    assert_eq!(server.ready(&[OWNER]).await, no(200, full));
    // Its own would only be replaced.
    let one = ("authorization", "Bearer one");
    assert_eq!(server.ready(&[one]).await, (200, true, String::new()));

    *server.host.mute.lock().unwrap() = Some("No ears.".into());
    assert_eq!(server.ready(&[OWNER]).await, no(200, "No ears."));
    let silent = Server::with(|state, _| state);
    let why = "Spoken conversation isn't available here.";
    assert_eq!(silent.ready(&[OWNER]).await, no(200, why));
}

#[tokio::test(start_paused = true)]
async fn what_a_page_says_arrives_in_order() {
    let mut server = Server::new();
    let bearer = [("authorization", "Bearer ann")];
    let mut page = server.open(1 << 16, &bearer).await.unwrap();
    // Nothing counts before `start`.
    page.send(Message::binary(vec![9, 9])).await.unwrap();
    order(&mut page, json!({ "type": "start", "takeTurns": true })).await;
    let mut talk = server.talks.recv().await.unwrap();
    assert_eq!(talk.who.user_id.as_deref(), Some("ann"));
    assert!(talk.page.take_turns);

    page.send(Message::binary(vec![1, 2, 3, 4])).await.unwrap();
    for said in [
        json!({ "type": "say", "id": 7, "text": "Hello." }),
        json!({ "type": "nonsense" }),
        json!({ "type": "hush" }),
        json!({ "type": "resume" }),
        json!({ "type": "hold", "on": true }),
        json!({ "type": "played", "id": 7, "done": false }),
        json!({ "type": "silent", "latencyMs": 12.5 }),
    ] {
        order(&mut page, said).await;
    }
    let mut heard = async || talk.page.from_page.recv().await.unwrap();
    let text = "Hello.".to_string();
    assert_eq!(heard().await, FromPage::Audio(vec![1, 2, 3, 4].into()));
    for expected in [
        VoiceOrder::Say { id: 7, text },
        VoiceOrder::Hush,
        VoiceOrder::Resume,
        VoiceOrder::Hold { on: true },
        VoiceOrder::Played { id: 7, done: false },
        VoiceOrder::Silent { latency_ms: 12.5 },
    ] {
        assert_eq!(heard().await, FromPage::Order(expected));
    }
}

#[tokio::test(start_paused = true)]
async fn speech_goes_down_in_small_parts_with_its_id() {
    let mut server = Server::new();
    let (mut page, talk) = server.talk("owner").await;
    let to_page = &talk.page.to_page;
    to_page.play(0x0102, &[5; 6000]);
    to_page.end(0x0102);
    to_page.tell(&json!({ "type": "SpeechIdle" }));
    // An event overtakes speech.
    assert_eq!(next_json(&mut page).await["type"], "SpeechIdle");
    for bytes in [4800, 1200] {
        let part = next(&mut page).await.unwrap().into_data();
        assert_eq!(part[..4], [2, 1, 0, 0]);
        assert_eq!(part.len(), 4 + bytes);
        assert!(part[4..].iter().all(|b| *b == 5));
    }
    let end = json!({ "type": "output", "action": "end", "id": 0x0102 });
    assert_eq!(next_json(&mut page).await, end);
}

#[tokio::test(start_paused = true)]
async fn a_pause_overtakes_speech_and_a_clear_drops_it() {
    let mut server = Server::new();
    let mut page = server.start_with_room("owner", 8000).await;
    let talk = server.talks.recv().await.unwrap();
    let to_page = &talk.page.to_page;
    let second = [0; 48_000];
    to_page.play(1, &second);
    // Until the connection takes no more.
    sleep(Duration::from_secs(1)).await;
    to_page.pause();
    to_page.clear();
    to_page.play(2, &second[..4800]);
    to_page.resume();
    let mut before = 0;
    let mut told = vec![];
    while told.len() < 4 {
        match next(&mut page).await.unwrap() {
            Message::Binary(part) if part[0] == 1 => {
                assert_eq!(told, Vec::<String>::new(), "speech after its clear");
                before += 1;
            }
            Message::Binary(part) => told.push(format!("speech {}", part[0])),
            Message::Text(text) => {
                let output: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(output["id"], Value::Null);
                told.push(output["action"].as_str().unwrap().into());
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(told, ["pause", "clear", "resume", "speech 2"]);
    assert!(before < 4, "{before} parts of a second went first");
}

#[tokio::test(start_paused = true)]
async fn synthesis_waits_while_five_seconds_are_unsent() {
    let mut server = Server::new();
    let mut page = server.start_with_room("owner", 8000).await;
    let talk = server.talks.recv().await.unwrap();
    let to_page = &talk.page.to_page;
    let second = [0; 48_000];
    for id in 0..5 {
        timeout(Duration::from_millis(1), to_page.room())
            .await
            .unwrap();
        to_page.play(id, &second);
    }
    to_page.play(5, &second);
    let has_room = timeout(Duration::from_secs(1), to_page.room()).await;
    assert!(has_room.is_err());
    for _ in 0..12 {
        next(&mut page).await.unwrap();
    }
    timeout(Duration::from_secs(1), to_page.room())
        .await
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_fifth_conversation_is_told_that_the_host_is_full() {
    let mut server = Server::new();
    let mut held = vec![];
    for token in ["one", "two", "three", "four"] {
        held.push(server.talk(token).await);
    }
    let mut fifth = server.start("five").await;
    let full = "Haruspex already holds 4 conversations. Try again later.";
    assert_eq!(end(&mut fifth).await, (full.into(), Some(4002)));

    let (page, mut talk) = held.pop().unwrap();
    drop(page);
    is_dropped(&mut talk).await;
    server.talk("five").await;
}

#[tokio::test(start_paused = true)]
async fn a_second_page_of_a_sign_in_takes_over() {
    let mut server = Server::new();
    let (mut first, mut talk) = server.talk("owner").await;
    let (_other, other) = server.talk("two").await;
    let (_second, second) = server.talk("owner").await;
    let why = "You started a conversation on another page.";
    assert_eq!(end(&mut first).await, (why.into(), Some(4001)));
    is_dropped(&mut talk).await;
    // The first one's end leaves the second its place.
    drop(first);
    let (mut third, _talk) = server.talk("owner").await;
    is_dropped(&mut { second }).await;
    assert!(!*other.dropped.borrow());
    let quiet = timeout(Duration::from_secs(5), next(&mut third)).await;
    assert!(quiet.is_err(), "{quiet:?}");
}

#[tokio::test(start_paused = true)]
async fn what_cannot_start_says_why() {
    let mut server = Server::new();
    let (mut page, talk) = server.talk("owner").await;
    let why = "Not downloaded with hf_secret_token".to_string();
    talk.over.send(Err(why)).unwrap();
    let (error, code) = end(&mut page).await;
    assert_eq!(code, Some(4006));
    assert!(error.starts_with("Not downloaded with "), "{error}");
    assert!(!error.contains("hf_secret_token"), "{error}");

    *server.host.mute.lock().unwrap() = Some("No ears.".into());
    let mut page = server.start("owner").await;
    assert_eq!(end(&mut page).await, ("No ears.".into(), Some(4003)));
}

#[tokio::test(start_paused = true)]
async fn a_conversation_that_ends_of_itself_says_so_and_closes() {
    let mut server = Server::new();
    let (mut page, talk) = server.talk("owner").await;
    talk.page.to_page.play(1, &[0; 4800]);
    talk.over.send(Ok(())).unwrap();
    let mut told = vec![];
    let closed = loop {
        match next(&mut page).await.unwrap() {
            Message::Close(frame) => break frame,
            Message::Text(text) => told.push(text.to_string()),
            _ => {}
        }
    };
    assert_eq!(told, [json!({ "type": "Stopped" }).to_string()]);
    assert_eq!(closed.map(|f| f.code.into()), Some(1000u16));
}

#[tokio::test(start_paused = true)]
async fn ten_quiet_minutes_leave_it_open() {
    let mut server = Server::new();
    let (mut page, mut talk) = server.talk("owner").await;
    let mut alive = 0;
    let until = Instant::now() + Duration::from_secs(601);
    while let Ok(message) = tokio::time::timeout_at(until, next(&mut page)).await {
        let message = message.expect("the socket closed").into_text().unwrap();
        assert_eq!(message.as_str(), r#"{"type":"alive"}"#);
        alive += 1;
    }
    assert_eq!(alive, 30);
    order(&mut page, json!({ "type": "hush" })).await;
    let heard = talk.page.from_page.recv().await;
    assert_eq!(heard, Some(FromPage::Order(VoiceOrder::Hush)));
}

#[tokio::test(start_paused = true)]
async fn a_page_that_is_gone_without_a_word_is_let_go() {
    let mut server = Server::new();
    // It answers no ping, since nothing reads them.
    let (page, mut talk) = server.talk("owner").await;
    sleep(Duration::from_secs(59)).await;
    assert!(!*talk.dropped.borrow());
    sleep(Duration::from_secs(2)).await;
    is_dropped(&mut talk).await;
    drop(page);
}

#[tokio::test(start_paused = true)]
async fn speech_that_is_stuck_for_ten_seconds_closes_it_without_a_code() {
    let mut server = Server::new();
    let mut page = server.start_with_room("owner", 8000).await;
    let mut talk = server.talks.recv().await.unwrap();
    talk.page.to_page.play(1, &[0; 96_000]);
    // Slow is not stuck.
    for _ in 0..5 {
        sleep(Duration::from_secs(9)).await;
        // More than one is on its way at a time.
        next(&mut page).await.unwrap();
        next(&mut page).await.unwrap();
        // Which also answers the pings.
        order(&mut page, json!({ "type": "hush" })).await;
    }
    assert!(!*talk.dropped.borrow());
    sleep(Duration::from_secs(11)).await;
    is_dropped(&mut talk).await;
    assert_eq!(end(&mut page).await, (String::new(), None));
}

#[tokio::test(start_paused = true)]
async fn a_page_that_never_starts_is_let_go() {
    let server = Server::new();
    let mut page = server.open(1 << 16, &[OWNER]).await.unwrap();
    let asked = Instant::now();
    assert_eq!(end(&mut page).await, (String::new(), None));
    assert_eq!(asked.elapsed().as_secs(), 10);
}

#[tokio::test(start_paused = true)]
async fn a_message_that_is_too_long_ends_it() {
    let mut server = Server::new();
    let (mut page, mut talk) = server.talk("owner").await;
    page.send(Message::binary(vec![0; 64 * 1024]))
        .await
        .unwrap();
    let heard = talk.page.from_page.recv().await;
    assert_eq!(heard, Some(FromPage::Audio(vec![0; 64 * 1024].into())));
    let _ = page.send(Message::binary(vec![0; 64 * 1024 + 1])).await;
    is_dropped(&mut talk).await;
}

#[tokio::test(start_paused = true)]
async fn it_ends_with_its_access() {
    let mut server = Server::new();
    let (mut page, mut talk) = server.talk("one").await;
    let (_other, other) = server.talk("two").await;
    server.revoked.lock().unwrap().push("one");
    haruspex_core::access::changed();
    let why = "This browser may not talk with Haruspex any more.";
    assert_eq!(end(&mut page).await, (why.into(), Some(4004)));
    is_dropped(&mut talk).await;
    assert!(!*other.dropped.borrow());
}

#[tokio::test(start_paused = true)]
async fn it_ends_when_the_server_stops() {
    let mut server = Server::new();
    let (mut page, mut talk) = server.talk("owner").await;
    server.stop.send_replace(true);
    let why = "Haruspex stopped, or is starting again.";
    assert_eq!(end(&mut page).await, (why.into(), Some(4005)));
    is_dropped(&mut talk).await;
}
