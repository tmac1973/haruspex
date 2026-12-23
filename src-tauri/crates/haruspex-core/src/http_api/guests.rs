//! Guest chat on the unified server: people the owner shares one link with,
//! each in a chat of their own with a short list of tools.
//!
//! - **Admission.** The shared link token (`POST /api/v1/auth/session`), or a
//!   trusted address when the host says so ([`GuestTrust`], "These computers"
//!   / "My whole network"), gives the browser a guest cookie. Nothing else
//!   does: an owner's credential never becomes a guest's.
//! - **Identity.** The cookie is `<guest id>.<chat>.<mac>`, signed with the
//!   link token, so it survives a restart of the app and rotating the link
//!   ends every one. The id also says how the guest came in ([`CameBy`]): a
//!   cookie given to a trusted address works only while it is still trusted,
//!   one given for the link from anywhere. Each guest id and chat number is a
//!   conversation of its own (`guest-<id>-<chat>`); **New chat** moves the
//!   cookie on one.
//! - **Limits.** At most [`MAX_GUESTS`] at once, [`TURNS_PER_MINUTE`] turns a
//!   minute between them, one turn at a time each, and messages up to
//!   [`MAX_MESSAGE_BYTES`].
//! - **Questions and approvals.** A guest answers `ask_user_question` for its
//!   own chat, with [`QUESTION_TIMEOUT`] to do it; an approval is always
//!   refused ([`GuestInteraction`]).

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::http::HeaderMap;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::http_api::auth::Role;
use crate::sync_util::LockExt;
use crate::tools::{ApprovalDecision, ApprovalRequest, InteractionDelegate, UserQuestionRequest};

/// The tools a guest's turn may use.
pub const GUEST_TOOLS: &[&str] = &[
    "web_search",
    "fetch_url",
    "research_url",
    "ask_user_question",
    "haruspex_docs",
];

/// Guests at once.
pub const MAX_GUESTS: usize = 8;
/// Turns a minute, between all guests.
pub const TURNS_PER_MINUTE: usize = 20;
/// The longest message a guest may send.
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024;
/// How long a guest has to answer a question before the model goes on.
pub const QUESTION_TIMEOUT: Duration = Duration::from_secs(180);
/// A guest not seen for this long no longer counts toward [`MAX_GUESTS`].
pub const IDLE: Duration = Duration::from_secs(15 * 60);
/// The longest name a guest may give.
pub const MAX_NAME_CHARS: usize = 40;
/// What the model is told when a guest leaves a question unanswered.
pub const NO_ANSWER: &str = "No answer — please continue with your best judgement.";

/// The guest cookie's name.
pub const GUEST_COOKIE: &str = "haruspex_guest";
const COOKIE_MAX_AGE: u64 = 30 * 24 * 60 * 60;
const WINDOW: Duration = Duration::from_secs(60);

/// Whether a request with no link may come in as a guest: the host's
/// "These computers" or "My whole network", which also checks the request
/// names this computer.
pub trait GuestTrust: Send + Sync {
    fn trusted(&self, peer_ip: IpAddr, headers: &HeaderMap) -> bool;
}

/// How a guest came in, which decides how long its cookie works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameBy {
    /// With the link: until it is rotated.
    Link,
    /// Without it, from a computer [`GuestTrust`] allows: only while it does.
    Computer,
}

/// Starts the id of a guest let in by [`CameBy::Computer`]. In the id, it is
/// signed with it and goes along to each new chat. A cookie from before ids
/// said this has none and counts as the link's, which it may well be.
const COMPUTER_ID: char = 't';

/// Why a guest was turned away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestRefusal {
    /// Guest chat is off.
    Off,
    /// [`MAX_GUESTS`] are here already.
    Full,
}

/// One guest, for the owner's list.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GuestInfo {
    pub guest_id: String,
    pub name: Option<String>,
    pub conversation_id: String,
    /// Seconds since the guest was last seen.
    pub idle_secs: u64,
}

struct Session {
    name: Option<String>,
    chat: u32,
    last_seen: Instant,
}

#[derive(Default)]
struct Inner {
    /// The link token: the cookie's signing key. None while guest chat is off.
    link: RwLock<Option<String>>,
    trust: RwLock<Option<Arc<dyn GuestTrust>>>,
    sessions: Mutex<HashMap<String, Session>>,
    turns: Mutex<VecDeque<Instant>>,
}

/// The guests of the unified server. Cheap to clone; every clone is the same.
#[derive(Clone, Default)]
pub struct Guests {
    inner: Arc<Inner>,
}

/// The conversation a guest's chat `chat` is.
pub fn conversation_id(guest_id: &str, chat: u32) -> String {
    format!("guest-{guest_id}-{chat}")
}

fn valid_guest_id(id: &str) -> bool {
    let id = id.strip_prefix(COMPUTER_ID).unwrap_or(id);
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// HMAC-SHA256, hex.
fn hmac_hex(key: &[u8], message: &str) -> String {
    const BLOCK: usize = 64;
    let mut k = if key.len() > BLOCK {
        Sha256::digest(key).to_vec()
    } else {
        key.to_vec()
    };
    k.resize(BLOCK, 0);
    let ipad: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    let opad: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    let inner = Sha256::new()
        .chain_update(&ipad)
        .chain_update(message.as_bytes())
        .finalize();
    let outer = Sha256::new()
        .chain_update(&opad)
        .chain_update(inner)
        .finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
}

/// A name as a guest gave it: control characters out, trimmed, at most
/// [`MAX_NAME_CHARS`]. None for nothing left.
pub fn clean_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

impl Guests {
    pub fn new() -> Self {
        Self::default()
    }

    /// Turn guest chat on with `token` as its link, or off with None. A new
    /// token ends every guest's cookie, and forgets who was here.
    pub fn set_link(&self, token: Option<String>) {
        let token = token.filter(|t| !t.trim().is_empty());
        let mut link = self.inner.link.write().unwrap_or_else(|e| e.into_inner());
        let changed = *link != token;
        if changed {
            self.inner.sessions.lock_or_recover().clear();
        }
        *link = token;
        drop(link);
        if changed {
            crate::access::changed();
        }
    }

    /// Who may come in without the link, or nobody.
    pub fn set_trust(&self, trust: Option<Arc<dyn GuestTrust>>) {
        *self.inner.trust.write().unwrap_or_else(|e| e.into_inner()) = trust;
        crate::access::changed();
    }

    pub fn enabled(&self) -> bool {
        self.secret().is_some()
    }

    fn secret(&self) -> Option<String> {
        self.inner
            .link
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Whether `candidate` is the link's token.
    pub fn link_matches(&self, candidate: &str) -> bool {
        self.secret()
            .is_some_and(|t| crate::net_auth::token_matches(&t, candidate.trim()))
    }

    /// Whether a request from `peer_ip` may come in without the link.
    pub fn trusted(&self, peer_ip: IpAddr, headers: &HeaderMap) -> bool {
        if !self.enabled() {
            return false;
        }
        let trust = self.inner.trust.read().unwrap_or_else(|e| e.into_inner());
        trust.as_ref().is_some_and(|t| t.trusted(peer_ip, headers))
    }

    fn mac(&self, guest_id: &str, chat: u32) -> Option<String> {
        let secret = self.secret()?;
        Some(hmac_hex(
            format!("haruspex-guest:{secret}").as_bytes(),
            &format!("{guest_id}:{chat}"),
        ))
    }

    /// A new guest, if there is room: its id and first chat.
    pub fn admit(&self, by: CameBy) -> Result<(String, u32), GuestRefusal> {
        if !self.enabled() {
            return Err(GuestRefusal::Off);
        }
        let mut sessions = self.inner.sessions.lock_or_recover();
        let now = Instant::now();
        sessions.retain(|_, s| now.duration_since(s.last_seen) < IDLE);
        if sessions.len() >= MAX_GUESTS {
            return Err(GuestRefusal::Full);
        }
        let id = uuid::Uuid::new_v4().simple();
        let id = match by {
            CameBy::Link => id.to_string(),
            CameBy::Computer => format!("{COMPUTER_ID}{id}"),
        };
        sessions.insert(
            id.clone(),
            Session {
                name: None,
                chat: 0,
                last_seen: now,
            },
        );
        Ok((id, 0))
    }

    /// The cookie value for a guest's chat.
    pub fn cookie_value(&self, guest_id: &str, chat: u32) -> Option<String> {
        Some(format!("{guest_id}.{chat}.{}", self.mac(guest_id, chat)?))
    }

    /// `Set-Cookie` for a guest's chat: lax, so a phone opening the link from
    /// its camera keeps it, and kept 30 days.
    pub fn set_cookie(&self, guest_id: &str, chat: u32, secure: bool) -> Option<String> {
        let value = self.cookie_value(guest_id, chat)?;
        let secure = if secure { "; Secure" } else { "" };
        Some(format!(
            "{GUEST_COOKIE}={value}; HttpOnly; SameSite=Lax; Path=/; Max-Age={COOKIE_MAX_AGE}{secure}"
        ))
    }

    /// `Set-Cookie` that removes the guest cookie.
    pub fn clear_cookie(secure: bool) -> String {
        let secure = if secure { "; Secure" } else { "" };
        format!("{GUEST_COOKIE}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0{secure}")
    }

    /// The guest a cookie value names, when it still lets the request that
    /// brought it in ([`Self::good_cookie`]): its role, with the guest back in
    /// the list. A guest coming back after a restart needs room like a new one.
    pub fn role_from_cookie(
        &self,
        value: &str,
        peer_ip: Option<IpAddr>,
        headers: &HeaderMap,
    ) -> Result<Role, GuestRefusal> {
        let (id, chat) = self.good_cookie(value, peer_ip, headers)?;
        let now = Instant::now();
        let mut sessions = self.inner.sessions.lock_or_recover();
        if let Some(s) = sessions.get_mut(id) {
            s.last_seen = now;
            s.chat = s.chat.max(chat);
            return Ok(self.role(id, chat, s.name.clone()));
        }
        sessions.retain(|_, s| now.duration_since(s.last_seen) < IDLE);
        if sessions.len() >= MAX_GUESTS {
            return Err(GuestRefusal::Full);
        }
        sessions.insert(
            id.to_string(),
            Session {
                name: None,
                chat,
                last_seen: now,
            },
        );
        Ok(self.role(id, chat, None))
    }

    /// The guest an open page's cookie names, while it still lets the page's
    /// request in. Not a visit: the guest is neither seen nor put back in the
    /// list.
    pub fn role_still_good(
        &self,
        value: &str,
        peer_ip: Option<IpAddr>,
        headers: &HeaderMap,
    ) -> Option<Role> {
        let (id, chat) = self.good_cookie(value, peer_ip, headers).ok()?;
        Some(self.role_for(id, chat))
    }

    /// [`Self::signed_cookie`], from a computer that is still allowed if that
    /// is how the guest came in.
    fn good_cookie<'a>(
        &self,
        value: &'a str,
        peer_ip: Option<IpAddr>,
        headers: &HeaderMap,
    ) -> Result<(&'a str, u32), GuestRefusal> {
        let (id, chat) = self.signed_cookie(value)?;
        if id.starts_with(COMPUTER_ID) && !peer_ip.is_some_and(|ip| self.trusted(ip, headers)) {
            return Err(GuestRefusal::Off);
        }
        Ok((id, chat))
    }

    /// The guest id and chat in a cookie value, when its signature holds.
    fn signed_cookie<'a>(&self, value: &'a str) -> Result<(&'a str, u32), GuestRefusal> {
        let mut parts = value.trim().splitn(3, '.');
        let (Some(id), Some(chat), Some(mac)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(GuestRefusal::Off);
        };
        let chat: u32 = chat.parse().map_err(|_| GuestRefusal::Off)?;
        let expected = self.mac(id, chat).ok_or(GuestRefusal::Off)?;
        if !valid_guest_id(id) || !crate::net_auth::token_matches(&expected, mac) {
            return Err(GuestRefusal::Off);
        }
        Ok((id, chat))
    }

    fn role(&self, guest_id: &str, chat: u32, name: Option<String>) -> Role {
        Role::Guest {
            conversation_id: conversation_id(guest_id, chat),
            allowed_tools: GUEST_TOOLS.iter().map(|t| t.to_string()).collect(),
            guest_id: Some(guest_id.to_string()),
            name,
        }
    }

    /// The role of a guest just admitted.
    pub fn role_for(&self, guest_id: &str, chat: u32) -> Role {
        let name = self
            .inner
            .sessions
            .lock_or_recover()
            .get(guest_id)
            .and_then(|s| s.name.clone());
        self.role(guest_id, chat, name)
    }

    /// The guest's next chat: its number, after the highest it had.
    pub fn new_chat(&self, guest_id: &str, current: u32) -> u32 {
        let mut sessions = self.inner.sessions.lock_or_recover();
        let next = sessions
            .get(guest_id)
            .map_or(current, |s| s.chat.max(current))
            .saturating_add(1);
        if let Some(s) = sessions.get_mut(guest_id) {
            s.chat = next;
            s.last_seen = Instant::now();
        }
        next
    }

    /// Keep the name a guest gave (cleaned); returns it.
    pub fn set_name(&self, guest_id: &str, raw: &str) -> Option<String> {
        let name = clean_name(raw);
        if let Some(s) = self.inner.sessions.lock_or_recover().get_mut(guest_id) {
            s.name = name.clone();
        }
        name
    }

    /// The name a guest gave, if any.
    pub fn name(&self, guest_id: &str) -> Option<String> {
        self.inner
            .sessions
            .lock_or_recover()
            .get(guest_id)
            .and_then(|s| s.name.clone())
    }

    /// Count a turn against [`TURNS_PER_MINUTE`]; false when there is no room.
    pub fn take_turn(&self) -> bool {
        let now = Instant::now();
        let mut turns = self.inner.turns.lock_or_recover();
        while turns
            .front()
            .is_some_and(|t| now.duration_since(*t) >= WINDOW)
        {
            turns.pop_front();
        }
        if turns.len() >= TURNS_PER_MINUTE {
            return false;
        }
        turns.push_back(now);
        true
    }

    /// The guests here now, most recently seen first.
    pub fn list(&self) -> Vec<GuestInfo> {
        let now = Instant::now();
        let mut sessions = self.inner.sessions.lock_or_recover();
        sessions.retain(|_, s| now.duration_since(s.last_seen) < IDLE);
        let mut out: Vec<GuestInfo> = sessions
            .iter()
            .map(|(id, s)| GuestInfo {
                guest_id: id.clone(),
                name: s.name.clone(),
                conversation_id: conversation_id(id, s.chat),
                idle_secs: now.duration_since(s.last_seen).as_secs(),
            })
            .collect();
        out.sort_by_key(|g| g.idle_secs);
        out
    }

    /// Forget a guest: its chat's conversation, for the caller to stop its
    /// turn. The link still lets them back in; rotating it does not.
    pub fn disconnect(&self, guest_id: &str) -> Option<String> {
        self.inner
            .sessions
            .lock_or_recover()
            .remove(guest_id)
            .map(|s| conversation_id(guest_id, s.chat))
    }
}

/// A guest turn's questions and approvals: questions go to the guest's page
/// and wait [`QUESTION_TIMEOUT`]; approvals are refused, since a guest may
/// not let the model do anything on this computer.
pub struct GuestInteraction<D> {
    inner: D,
}

impl<D> GuestInteraction<D> {
    pub fn new(inner: D) -> Self {
        Self { inner }
    }
}

#[async_trait]
impl<D: InteractionDelegate> InteractionDelegate for GuestInteraction<D> {
    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let asked = cancel.child_token();
        match tokio::time::timeout(QUESTION_TIMEOUT, self.inner.ask_user(req, asked.clone())).await
        {
            Ok(answer) => answer,
            Err(_) => {
                // Takes the question down from the guest's page.
                asked.cancel();
                Ok(NO_ANSWER.to_string())
            }
        }
    }

    async fn request_approval(
        &self,
        _req: ApprovalRequest,
        _cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Denied {
            reason: Some("Guests can't approve actions on this computer.".to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> Guests {
        let g = Guests::new();
        g.set_link(Some("link-token-123".into()));
        g
    }

    #[test]
    fn a_cookie_names_its_guest_and_survives_a_restart() {
        let g = on();
        let (id, chat) = g.admit(CameBy::Link).unwrap();
        let cookie = g.cookie_value(&id, chat).unwrap();
        // A new registry with the same link: the app restarted.
        let after = on();
        match after
            .role_from_cookie(&cookie, None, &HeaderMap::new())
            .unwrap()
        {
            Role::Guest {
                conversation_id: conv,
                allowed_tools,
                guest_id,
                ..
            } => {
                assert_eq!(conv, conversation_id(&id, 0));
                assert_eq!(guest_id.as_deref(), Some(id.as_str()));
                assert!(allowed_tools.iter().any(|t| t == "web_search"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_forged_or_old_cookie_is_refused() {
        let g = on();
        let (id, _) = g.admit(CameBy::Link).unwrap();
        let good = g.cookie_value(&id, 0).unwrap();
        // Another chat number with the first one's signature.
        let (_, mac) = good.rsplit_once('.').unwrap();
        assert!(g
            .role_from_cookie(&format!("{id}.5.{mac}"), None, &HeaderMap::new())
            .is_err());
        assert!(g
            .role_from_cookie("not-a-cookie", None, &HeaderMap::new())
            .is_err());
        // A rotated link ends it.
        g.set_link(Some("another-token".into()));
        assert!(g.role_from_cookie(&good, None, &HeaderMap::new()).is_err());
        // Off ends it too.
        g.set_link(None);
        assert!(g.role_from_cookie(&good, None, &HeaderMap::new()).is_err());
        assert_eq!(g.admit(CameBy::Link), Err(GuestRefusal::Off));
    }

    /// Trusts one address, as "These computers" does.
    struct Only(IpAddr);

    impl GuestTrust for Only {
        fn trusted(&self, peer_ip: IpAddr, _: &HeaderMap) -> bool {
            peer_ip == self.0
        }
    }

    #[test]
    fn a_computers_cookie_works_only_while_it_is_allowed() {
        let g = on();
        let (phone, other) = (
            IpAddr::from([192, 168, 1, 5]),
            IpAddr::from([192, 168, 1, 6]),
        );
        let none = HeaderMap::new();
        g.set_trust(Some(Arc::new(Only(phone))));
        let (id, chat) = g.admit(CameBy::Computer).unwrap();
        let next = g.new_chat(&id, chat);
        let (link_id, _) = g.admit(CameBy::Link).unwrap();
        let linked = g.cookie_value(&link_id, 0).unwrap();
        let cookies = [chat, next].map(|c| g.cookie_value(&id, c).unwrap());
        for cookie in &cookies {
            assert!(g.role_from_cookie(cookie, Some(phone), &none).is_ok());
            assert!(g.role_still_good(cookie, Some(phone), &none).is_some());
            // Not from another computer, nor from who knows where.
            for from in [Some(other), None] {
                assert!(g.role_from_cookie(cookie, from, &none).is_err());
                assert!(g.role_still_good(cookie, from, &none).is_none());
            }
            // Its signature is for how it came in, too.
            let passed_off = cookie.strip_prefix(COMPUTER_ID).unwrap();
            assert!(g.role_from_cookie(passed_off, Some(phone), &none).is_err());
        }
        assert!(g.role_from_cookie(&linked, Some(other), &none).is_ok());
        for trust in [Some(Arc::new(Only(other)) as Arc<dyn GuestTrust>), None] {
            g.set_trust(trust);
            for cookie in &cookies {
                assert!(g.role_from_cookie(cookie, Some(phone), &none).is_err());
                assert!(g.role_still_good(cookie, Some(phone), &none).is_none());
            }
            assert!(g.role_from_cookie(&linked, Some(phone), &none).is_ok());
        }
        // Allowed again: the same guest, in the same chat.
        g.set_trust(Some(Arc::new(Only(phone))));
        assert!(g.role_from_cookie(&cookies[1], Some(phone), &none).is_ok());
    }

    #[test]
    fn a_cookie_from_before_ids_said_how_a_guest_came_in_counts_as_the_links() {
        let g = Guests::new();
        g.set_link(Some("link-token-123".into()));
        // As an earlier version signed it, for the link or a computer alike.
        let id = "0123456789abcdef0123456789abcdef";
        let mac = hmac_hex(b"haruspex-guest:link-token-123", &format!("{id}:3"));
        let cookie = format!("{id}.3.{mac}");
        let from = Some(IpAddr::from([192, 168, 1, 5]));
        let role = g.role_from_cookie(&cookie, from, &HeaderMap::new());
        assert!(role
            .unwrap()
            .can_drive_conversation(&conversation_id(id, 3)));
    }

    #[test]
    fn eight_guests_at_once() {
        let g = on();
        for _ in 0..MAX_GUESTS {
            g.admit(CameBy::Link).unwrap();
        }
        assert_eq!(g.admit(CameBy::Link), Err(GuestRefusal::Full));
        let first = g.list()[0].guest_id.clone();
        // An open page doesn't put a disconnected guest back in the list.
        let page = g.cookie_value(&first, 0).unwrap();
        assert!(g.disconnect(&first).is_some());
        assert!(g.role_still_good(&page, None, &HeaderMap::new()).is_some());
        assert_eq!(g.list().len(), MAX_GUESTS - 1);
        assert!(g.admit(CameBy::Link).is_ok());
        g.set_link(Some("another-token".into()));
        assert!(g.role_still_good(&page, None, &HeaderMap::new()).is_none());
    }

    #[test]
    fn twenty_turns_a_minute_between_them() {
        let g = on();
        for _ in 0..TURNS_PER_MINUTE {
            assert!(g.take_turn());
        }
        assert!(!g.take_turn());
    }

    #[test]
    fn new_chat_moves_on_and_names_are_cleaned() {
        let g = on();
        let (id, chat) = g.admit(CameBy::Link).unwrap();
        assert_eq!(g.new_chat(&id, chat), 1);
        assert_eq!(g.new_chat(&id, 0), 2);
        assert_eq!(g.set_name(&id, "  Ana\u{7}\n  "), Some("Ana".to_string()));
        assert_eq!(g.name(&id).as_deref(), Some("Ana"));
        assert_eq!(
            clean_name(&"x".repeat(60)).unwrap().chars().count(),
            MAX_NAME_CHARS
        );
        assert_eq!(clean_name("\n\t "), None);
        assert_eq!(g.list()[0].conversation_id, conversation_id(&id, 2));
    }

    /// Asks never get an answer; approvals would be granted.
    struct Silent;

    #[async_trait]
    impl InteractionDelegate for Silent {
        async fn ask_user(
            &self,
            _req: UserQuestionRequest,
            cancel: CancellationToken,
        ) -> Result<String, String> {
            cancel.cancelled().await;
            Err("Cancelled".into())
        }

        async fn request_approval(
            &self,
            _req: ApprovalRequest,
            _cancel: CancellationToken,
        ) -> Result<ApprovalDecision, String> {
            Ok(ApprovalDecision::Approved)
        }
    }

    fn question() -> UserQuestionRequest {
        serde_json::from_value(serde_json::json!({
            "session_id": "guest-x-0",
            "question": "Which one?",
            "options": []
        }))
        .unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_question_lets_the_model_go_on() {
        let guest = GuestInteraction::new(Silent);
        let cancel = CancellationToken::new();
        let answer = guest.ask_user(question(), cancel.clone()).await.unwrap();
        assert_eq!(answer, NO_ANSWER);
        // The turn itself goes on.
        assert!(!cancel.is_cancelled());
    }

    #[tokio::test]
    async fn a_guest_never_approves_anything() {
        let guest = GuestInteraction::new(Silent);
        let req = ApprovalRequest {
            session_id: "guest-x-0".into(),
            kind: "fs_write".into(),
            title: "Write a file".into(),
            detail: String::new(),
            payload: serde_json::Value::Null,
        };
        let decision = guest
            .request_approval(req, CancellationToken::new())
            .await
            .unwrap();
        assert!(matches!(decision, ApprovalDecision::Denied { .. }));
    }

    #[test]
    fn hmac_matches_rfc_4231() {
        // RFC 4231 test case 2.
        assert_eq!(
            hmac_hex(b"Jefe", "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
