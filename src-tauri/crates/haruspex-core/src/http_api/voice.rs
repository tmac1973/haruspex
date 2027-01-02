//! `GET /api/v1/voice`: a spoken conversation with a browser over a
//! WebSocket. The page sends what its microphone hears and plays what it is
//! sent; the host's [`VoiceHost`] listens and speaks. Core checks who asks and
//! keeps the limits, and knows no more of the audio than its length.
//!
//! A page can't read why an upgrade was refused, so
//! `GET /api/v1/voice/ready` says it beforehand. What goes wrong once the
//! socket is open comes as an `Error` message and a close code
//! ([`VoiceClose`]); a socket that closes with none was lost.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::net::IpAddr;
use std::pin::{pin, Pin};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::stream::SplitStream;
use futures_util::{Sink, SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{mpsc, oneshot, watch, Notify};
use tokio::time::{interval_at, timeout, Instant, MissedTickBehavior};
use ts_rs::TS;

use crate::access::AccessWatch;
use crate::http_api::auth::{session_cookie, Role};
use crate::http_api::routes::HttpApiState;
use crate::http_api::sse::{stopped, StreamAccess};
use crate::sync_util::LockExt;

/// How many conversations a host holds at once.
pub const MOST_CONVERSATIONS: usize = 4;
/// The largest message a page may send.
const MOST_BYTES: usize = 64 * 1024;
/// A page has this long to say `start`.
const START_WITHIN: Duration = Duration::from_secs(10);
/// How often the page is asked whether it is still there, and told that the
/// host is.
const PING_EVERY: Duration = Duration::from_secs(20);
/// A page that has said nothing since this many pings is gone.
const MISSES: u32 = 2;
/// A message that isn't gone after this long never will be.
const STUCK: Duration = Duration::from_secs(10);
/// How long the page may take to answer a close.
const CLOSES_WITHIN: Duration = Duration::from_secs(3);
/// How many of the page's messages may wait for the host.
const WAITING: usize = 64;
/// Speech goes down as 16-bit samples at 24 kHz.
const SPEECH_BYTES_PER_SECOND: usize = 24_000 * 2;
/// The most speech in one message (100 ms), so that a `pause` never waits for
/// more than that.
const PART: usize = SPEECH_BYTES_PER_SECOND / 10;
/// With this much speech unsent (5 s), [`ToPage::room`] waits.
const MOST_UNSENT: usize = SPEECH_BYTES_PER_SECOND * 5;

/// What a page says, apart from what its microphone hears.
#[derive(Clone, Debug, PartialEq, Deserialize, TS)]
#[ts(export)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum VoiceOrder {
    /// The first message. `takeTurns` when the page can't take out the echo.
    Start { take_turns: bool },
    /// Speak `text` after what came before it. Each needs an `id` of its own.
    Say { id: u32, text: String },
    /// Drop everything there is to say.
    Hush,
    /// Go on with the speech that an `Utterance` interrupted.
    Resume,
    /// The page plays sound of its own, or has stopped.
    Hold { on: bool },
    /// The sound of `id` begins, or goes on after it had stopped; `done` when
    /// its last sample was played, which needs its `end` first.
    Played { id: u32, done: bool },
    /// Speech went quiet, this long after the microphone audio sent so far.
    Silent { latency_ms: f64 },
}

/// What a page is told to do with the speech it was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub enum VoiceAction {
    Pause,
    Resume,
    /// Drop all speech that was sent before this.
    Clear,
    /// Nothing more comes of `id`.
    End,
}

/// The host's messages to a page, beside the conversation's own events.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[ts(export)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum VoiceMessage {
    Output {
        action: VoiceAction,
        /// Only with `end`.
        id: Option<u32>,
    },
    /// The host is still there. A page can't see pings.
    Alive,
}

/// Why the host closed a conversation: the close code that the page gets
/// after an `Error` message with the reason in words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum VoiceClose {
    /// The same sign-in started another conversation.
    Replaced = 4001,
    HostFull = 4002,
    /// This host can't hear or speak.
    NoSpeech = 4003,
    AccessEnded = 4004,
    ServerStopping = 4005,
    /// What hears, or every voice, couldn't be fetched or started.
    NotStarted = 4006,
}

/// What came from the page.
#[derive(Clone, Debug, PartialEq)]
pub enum FromPage {
    /// 16 kHz mono 16-bit little-endian samples.
    Audio(Bytes),
    Order(VoiceOrder),
}

/// Who talks.
#[derive(Clone, Debug)]
pub struct VoiceCaller {
    /// The server user, or none for the desktop's one user.
    pub user_id: Option<String>,
}

/// The host's ends of a conversation's socket.
pub struct VoiceChannels {
    /// What `start` asked for.
    pub take_turns: bool,
    pub from_page: mpsc::Receiver<FromPage>,
    pub to_page: ToPage,
}

pub type VoiceFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// The host's side of spoken conversations.
pub trait VoiceHost: Send + Sync {
    /// Why nobody can talk with this host, if so.
    fn unavailable(&self) -> Option<String>;

    /// Hold a conversation until it is over; an error is why it couldn't
    /// start. Dropping the future ends it, and has to let everything go.
    fn converse(&self, caller: VoiceCaller, page: VoiceChannels) -> VoiceFuture;
}

/// The default when the host can't talk.
pub struct NoVoice;

const NO_VOICE: &str = "Spoken conversation isn't available here.";

impl VoiceHost for NoVoice {
    fn unavailable(&self) -> Option<String> {
        Some(NO_VOICE.into())
    }

    fn converse(&self, _: VoiceCaller, _: VoiceChannels) -> VoiceFuture {
        Box::pin(async { Err(NO_VOICE.into()) })
    }
}

/// What goes to the page, from any thread and without waiting. `pause`,
/// `resume`, `clear` and events overtake speech that is still to be sent.
#[derive(Clone)]
pub struct ToPage(Arc<Outbox>);

struct Outbox {
    waiting: Mutex<Waiting>,
    more: Notify,
    /// Bytes of speech that wait.
    unsent: watch::Sender<usize>,
}

#[derive(Default)]
struct Waiting {
    first: VecDeque<Message>,
    speech: VecDeque<Message>,
    /// Nothing is taken any more.
    closed: bool,
}

impl Default for ToPage {
    fn default() -> Self {
        Self::new()
    }
}

impl ToPage {
    pub fn new() -> Self {
        Self(Arc::new(Outbox {
            waiting: Mutex::default(),
            more: Notify::new(),
            unsent: watch::Sender::new(0),
        }))
    }

    fn change<T>(&self, change: impl FnOnce(&mut Waiting) -> T) -> T {
        let mut waiting = self.0.waiting.lock_or_recover();
        let changed = change(&mut waiting);
        let unsent = waiting.speech.iter().map(speech_bytes).sum();
        self.0.unsent.send_replace(unsent);
        changed
    }

    fn put(&self, put: impl FnOnce(&mut Waiting)) {
        self.change(|waiting| {
            if !waiting.closed {
                put(waiting);
            }
        });
        self.0.more.notify_one();
    }

    /// An event of the conversation, or anything else that is JSON.
    pub fn tell(&self, message: &impl Serialize) {
        match serde_json::to_string(message) {
            Ok(text) => self.put(|w| w.first.push_back(Message::text(text))),
            Err(e) => log::warn!("[voice] a message couldn't be written: {e}"),
        }
    }

    fn act(&self, action: VoiceAction) {
        self.tell(&VoiceMessage::Output { action, id: None });
    }

    /// More speech of the sentence `id`: 24 kHz mono 16-bit little-endian
    /// samples.
    pub fn play(&self, id: u32, samples: &[u8]) {
        let part = |part: &[u8]| Message::binary([&id.to_le_bytes(), part].concat());
        self.put(|w| w.speech.extend(samples.chunks(PART).map(part)));
    }

    /// Nothing more comes of the sentence `id`.
    pub fn end(&self, id: u32) {
        let action = VoiceAction::End;
        let end = json!(VoiceMessage::Output {
            action,
            id: Some(id)
        })
        .to_string();
        self.put(|w| w.speech.push_back(Message::text(end)));
    }

    pub fn pause(&self) {
        self.act(VoiceAction::Pause);
    }

    pub fn resume(&self) {
        self.act(VoiceAction::Resume);
    }

    /// Have the page drop all speech, and drop what it hasn't been sent.
    pub fn clear(&self) {
        self.put(|w| w.speech.clear());
        self.act(VoiceAction::Clear);
    }

    /// Wait until less than 5 s of speech is unsent.
    pub async fn room(&self) {
        let mut unsent = self.0.unsent.subscribe();
        // It can't fail: `self` holds the sender.
        let _ = unsent.wait_for(|bytes| *bytes < MOST_UNSENT).await;
    }

    fn ping(&self) {
        self.put(|w| w.first.push_back(Message::Ping(Bytes::new())));
        self.tell(&VoiceMessage::Alive);
    }

    /// Send what was told so far, then why it ends unless it ended of itself,
    /// then close. Nothing told after this is sent.
    fn close(&self, why: Option<(VoiceClose, String)>) {
        let code = why.as_ref().map_or(1000, |(code, _)| *code as u16);
        if let Some((_, message)) = why {
            // As the conversation's own errors look (`ConversationEvent`).
            self.tell(&json!({ "type": "Error", "session": 0, "message": message, "id": null }));
        }
        self.put(|w| {
            w.speech.clear();
            w.first.push_back(Message::Close(Some(CloseFrame {
                code,
                reason: "".into(),
            })));
            w.closed = true;
        });
    }

    /// The next message to send, once there is one.
    pub async fn next(&self) -> Message {
        loop {
            let next = self.change(|w| w.first.pop_front().or_else(|| w.speech.pop_front()));
            match next {
                Some(message) => return message,
                None => self.0.more.notified().await,
            }
        }
    }
}

/// How much speech `message` holds, without its id.
fn speech_bytes(message: &Message) -> usize {
    match message {
        Message::Binary(bytes) => bytes.len().saturating_sub(size_of::<u32>()),
        _ => 0,
    }
}

/// The conversations that a host holds, one for each sign-in.
#[derive(Clone, Default)]
pub struct VoiceSeats(Arc<Mutex<Seats>>);

#[derive(Default)]
struct Seats {
    taken: HashMap<String, (u64, oneshot::Sender<()>)>,
    last: u64,
}

/// A place among a host's conversations, until it is dropped.
struct Seat {
    seats: VoiceSeats,
    sign_in: String,
    id: u64,
    /// The same sign-in took it over.
    replaced: oneshot::Receiver<()>,
}

impl VoiceSeats {
    fn full_for(&self, sign_in: &str) -> bool {
        self.0.lock_or_recover().full_for(sign_in)
    }

    fn take(&self, sign_in: &str) -> Option<Seat> {
        let mut seats = self.0.lock_or_recover();
        if seats.full_for(sign_in) {
            return None;
        }
        seats.last += 1;
        let id = seats.last;
        let (replace, replaced) = oneshot::channel();
        if let Some((_, before)) = seats.taken.insert(sign_in.to_string(), (id, replace)) {
            let _ = before.send(());
        }
        Some(Seat {
            seats: self.clone(),
            sign_in: sign_in.to_string(),
            id,
            replaced,
        })
    }
}

impl Seats {
    fn full_for(&self, sign_in: &str) -> bool {
        !self.taken.contains_key(sign_in) && self.taken.len() >= MOST_CONVERSATIONS
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut seats = self.seats.0.lock_or_recover();
        if seats
            .taken
            .get(&self.sign_in)
            .is_some_and(|s| s.0 == self.id)
        {
            seats.taken.remove(&self.sign_in);
        }
    }
}

/// What tells one sign-in from another: its token, or for a trusted computer
/// without one, its address.
fn sign_in(headers: &HeaderMap, ip: Option<IpAddr>) -> String {
    let bearer = headers.get(header::AUTHORIZATION);
    if let Some(bearer) = bearer.and_then(|v| v.to_str().ok()) {
        return bearer.to_string();
    }
    session_cookie(headers).unwrap_or_else(|| format!("{ip:?}"))
}

fn full() -> String {
    format!("Haruspex already holds {MOST_CONVERSATIONS} conversations. Try again later.")
}

/// Who asks to talk, or why they may not.
fn let_in(
    state: &HttpApiState,
    headers: &HeaderMap,
    ip: Option<IpAddr>,
) -> Result<Role, (StatusCode, &'static str)> {
    // A browser can't add the CSRF header to a WebSocket. The check of
    // `Origin` in here keeps other sites' pages out.
    let role = state
        .auth
        .authenticate_request_opts(headers, ip, false)
        .map_err(|code| {
            let why = match code {
                StatusCode::TOO_MANY_REQUESTS => "Too many wrong sign-ins. Try again in a minute.",
                StatusCode::FORBIDDEN => "Another site's page can't talk with Haruspex.",
                _ => "Sign in to talk with Haruspex.",
            };
            (code, why)
        })?;
    match &role {
        Role::Guest { .. } => Err((StatusCode::FORBIDDEN, "Guests can't talk with Haruspex.")),
        role if !role.can_drive() => Err((
            StatusCode::FORBIDDEN,
            "This device needs the Drive permission to talk with Haruspex.",
        )),
        _ => Ok(role),
    }
}

type PeerIp = Option<axum::Extension<crate::http_api::PeerIp>>;

/// Whether a page can start a conversation, and why not.
#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct VoiceReady {
    ready: bool,
    reason: Option<String>,
}

pub(crate) async fn ready(
    State(state): State<HttpApiState>,
    peer_ip: PeerIp,
    headers: HeaderMap,
) -> Response {
    let ip = peer_ip.map(|e| e.0 .0);
    let (code, reason) = match let_in(&state, &headers, ip) {
        Err((code, why)) => (code, Some(why.to_string())),
        Ok(_) => {
            let is_full = state.voice_seats.full_for(&sign_in(&headers, ip));
            let reason = state.voice.unavailable();
            (StatusCode::OK, reason.or_else(|| is_full.then(full)))
        }
    };
    let ready = reason.is_none();
    (code, Json(VoiceReady { ready, reason })).into_response()
}

pub(crate) async fn voice(
    State(state): State<HttpApiState>,
    peer_ip: PeerIp,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    // Before the check, so no change after it is missed.
    let watch = AccessWatch::start();
    let ip = peer_ip.map(|e| e.0 .0);
    let role = match let_in(&state, &headers, ip) {
        Ok(role) => role,
        Err((code, why)) => return (code, Json(json!({ "error": why }))).into_response(),
    };
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(refused) => return refused.into_response(),
    };
    let auth = state.auth.clone();
    let page = Page {
        host: Arc::clone(&state.voice),
        seats: state.voice_seats.clone(),
        redactor: state.core.redactor.clone(),
        caller: VoiceCaller {
            user_id: role.user_id().map(str::to_string),
        },
        sign_in: sign_in(&headers, ip),
        access: StreamAccess {
            watch,
            token: session_cookie(&headers),
            role_now: Box::new(move || auth.still_allowed(&headers, ip)),
            stopping: state.stopping,
            page: None,
        },
    };
    upgrade
        .max_message_size(MOST_BYTES)
        .max_frame_size(MOST_BYTES)
        .on_upgrade(|socket| page.serve(socket))
}

/// How a conversation ended.
enum End {
    /// The page left, or can't be reached.
    Lost,
    /// The host has ended it, and said so.
    Over,
    Closed(VoiceClose, String),
}

/// A page that may talk.
struct Page {
    host: Arc<dyn VoiceHost>,
    seats: VoiceSeats,
    redactor: crate::secrets::SecretRedactor,
    caller: VoiceCaller,
    sign_in: String,
    access: StreamAccess,
}

impl Page {
    async fn serve(mut self, socket: WebSocket) {
        let (sink, mut stream) = socket.split();
        let Ok(Some(take_turns)) = timeout(START_WITHIN, start(&mut stream)).await else {
            return;
        };
        let to_page = ToPage::new();
        let mut write = pin!(write(sink, &to_page));
        let talk = self.converse(&mut stream, write.as_mut(), &to_page, take_turns);
        if let End::Lost = talk.await {
            return;
        }
        let closed = async {
            write.await;
            // To close while something is unread would take the code back.
            while let Some(Ok(_)) = stream.next().await {}
        };
        let _ = timeout(CLOSES_WITHIN, closed).await;
    }

    /// Hold the conversation, and have the page closed when it is over.
    async fn converse(
        &mut self,
        stream: &mut SplitStream<WebSocket>,
        write: Pin<&mut impl Future<Output = ()>>,
        to_page: &ToPage,
        take_turns: bool,
    ) -> End {
        let (mut talk, mut seat);
        let end = if let Some(why) = self.host.unavailable() {
            End::Closed(VoiceClose::NoSpeech, why)
        } else if let Some(taken) = self.seats.take(&self.sign_in) {
            log::info!("[voice] a browser's conversation starts");
            seat = taken;
            let (heard, from_page) = mpsc::channel(WAITING);
            let channels = VoiceChannels {
                take_turns,
                from_page,
                to_page: to_page.clone(),
            };
            talk = self.host.converse(self.caller.clone(), channels);
            let missed = AtomicU32::new(0);
            let read = pin!(read(stream, heard, &missed));
            let ping = ping(to_page, &missed);
            let access = &mut self.access;
            // In this order: what ends it comes before what it says.
            tokio::select! {
                biased;
                () = stopped(&mut access.stopping) => {
                    let why = "Haruspex stopped, or is starting again.";
                    End::Closed(VoiceClose::ServerStopping, why.into())
                }
                () = access.watch.ended(access.token.as_deref(), || {
                    (access.role_now)().is_some_and(|role| role.can_drive())
                }) => {
                    let why = "This browser may not talk with Haruspex any more.";
                    End::Closed(VoiceClose::AccessEnded, why.into())
                }
                _ = &mut seat.replaced => {
                    let why = "You started a conversation on another page.";
                    End::Closed(VoiceClose::Replaced, why.into())
                }
                over = &mut talk => match over {
                    Ok(()) => End::Over,
                    Err(why) => End::Closed(VoiceClose::NotStarted, self.redactor.redact(&why)),
                },
                () = read => End::Lost,
                () = write => End::Lost,
                () = ping => End::Lost,
            }
        } else {
            End::Closed(VoiceClose::HostFull, full())
        };
        // Before the host's side is dropped: what that says of its end must
        // not come first.
        match &end {
            End::Lost => log::info!("[voice] a browser's conversation ended: the page is gone"),
            End::Over => {
                log::info!("[voice] a browser's conversation ended");
                to_page.close(None);
            }
            End::Closed(code, why) => {
                log::info!("[voice] a browser's conversation was closed: {code:?}");
                to_page.close(Some((*code, why.clone())));
            }
        }
        end
    }
}

/// The page's `start`: whether it takes turns. None when it leaves instead.
async fn start(stream: &mut SplitStream<WebSocket>) -> Option<bool> {
    while let Some(Ok(message)) = stream.next().await {
        if let Some(FromPage::Order(VoiceOrder::Start { take_turns })) = said(message) {
            return Some(take_turns);
        }
    }
    None
}

fn said(message: Message) -> Option<FromPage> {
    match message {
        Message::Binary(audio) => Some(FromPage::Audio(audio)),
        Message::Text(text) => match serde_json::from_str(&text) {
            Ok(order) => Some(FromPage::Order(order)),
            Err(e) => {
                // Without its text, which may be what somebody said.
                log::debug!("[voice] a page sent no order: {:?}", e.classify());
                None
            }
        },
        _ => None,
    }
}

/// Hand on what the page says until it leaves.
async fn read(
    stream: &mut SplitStream<WebSocket>,
    heard: mpsc::Sender<FromPage>,
    missed: &AtomicU32,
) {
    while let Some(Ok(message)) = stream.next().await {
        missed.store(0, Ordering::Relaxed);
        if let Some(said) = said(message) {
            let _ = heard.send(said).await;
        }
    }
}

/// Send what there is to send until the page is closed or can't be reached.
async fn write(mut sink: impl Sink<Message> + Unpin, to_page: &ToPage) {
    loop {
        let message = to_page.next().await;
        let closes = matches!(message, Message::Close(_));
        let sent = timeout(STUCK, sink.send(message)).await;
        if closes || !matches!(sent, Ok(Ok(()))) {
            return;
        }
    }
}

/// Ask the page whether it is there, until it has missed too many.
async fn ping(to_page: &ToPage, missed: &AtomicU32) {
    let mut tick = interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if missed.fetch_add(1, Ordering::Relaxed) >= MISSES {
            return;
        }
        to_page.ping();
    }
}
