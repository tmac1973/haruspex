//! Role-based Bearer/cookie auth distinguishing `Role::Owner` and `Role::Guest`.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::http::{header, HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};

use crate::net_auth::token_matches;

/// Custom header required on cookie- or trusted-peer-authenticated requests
/// (except `GET` of `/api/v1/media/*`, `/api/v1/events` and `/api/v1/voice`) to
/// prevent CSRF.
pub const CSRF_HEADER: &str = "x-haruspex";

const THROTTLE_WINDOW: Duration = Duration::from_secs(60);
const THROTTLE_MAX_FAILURES: usize = 10;

/// Returns true when the request carries a cross-site `Origin` whose authority
/// does not match the `Host` header.
pub fn cross_site(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let authority = origin.split_once("://").map(|(_, a)| a).unwrap_or(origin);
    !authority.eq_ignore_ascii_case(host)
}

/// Request extension populated by the server listener with the peer's IP address.
#[derive(Clone, Copy, Debug)]
pub struct PeerIp(pub IpAddr);

/// Granular capability scopes granted to an authenticated Owner session.
///
/// Paired devices carry explicit scopes (`Read`, `Drive`, `Settings`), and
/// trusted LAN peers receive `Read + Drive` plus `Settings` only when
/// `ownerApiTrustedSettings` is enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerScopes {
    pub read: bool,
    pub drive: bool,
    /// Answer "Run this command?" and the agent's questions.
    #[serde(default)]
    pub approve: bool,
    pub settings: bool,
    /// Administers this computer: every setting, the devices and Remote
    /// control itself. Only a server with no window gives it, to a device
    /// with Settings ([`AuthConfig::set_settings_administers`]); on the
    /// desktop the window is the administrator.
    #[serde(default)]
    pub admin: bool,
}

impl OwnerScopes {
    pub const ALL: Self = Self {
        read: true,
        drive: true,
        approve: true,
        settings: true,
        admin: false,
    };
    pub const READ_ONLY: Self = Self {
        read: true,
        drive: false,
        approve: false,
        settings: false,
        admin: false,
    };
    pub const READ_DRIVE: Self = Self {
        read: true,
        drive: true,
        approve: false,
        settings: false,
        admin: false,
    };
}

impl Default for OwnerScopes {
    fn default() -> Self {
        Self::ALL
    }
}

/// Pluggable peer-network trust policy ("My whole network" / "These computers").
/// Kept behind a trait so future headless multi-user deployments can swap in
/// custom auth / SSO / user-login providers cleanly.
pub trait PeerTrustChecker: Send + Sync {
    /// Return the scoped [`Role`] granted to a trusted peer, or `None` if not trusted.
    fn trusted_role(&self, peer_ip: IpAddr, headers: &HeaderMap) -> Option<Role>;
}

/// Pluggable live token validator (e.g. backed by `owner::clients::Clients` so
/// persisted device tokens work across restarts and revocations take effect immediately).
pub trait TokenValidator: Send + Sync {
    fn validate(&self, candidate: &str) -> Option<Role>;
    /// [`Self::validate`] for an open event stream's token: whether it still
    /// works, without counting as a use of it.
    fn still_valid(&self, candidate: &str) -> Option<Role> {
        self.validate(candidate)
    }
}

/// Pluggable one-time pairing-code redeemer (e.g. `#pair=<code>` links from
/// Settings → Remote control, or future user-login credential exchange).
/// Returns `Some((session_token, Role))` on success.
pub trait TokenRedeemer: Send + Sync {
    fn redeem(&self, candidate: &str) -> Option<(String, Role)>;
}

/// Signing in with a name and a password, on a server with users
/// (`haruspex-services`' `owner::users`). The token it gives goes in the
/// session cookie and is checked by the [`TokenValidator`] like a device's.
pub trait PasswordLogin: Send + Sync {
    /// Whether this server has users to sign in as.
    fn enabled(&self) -> bool;
    /// The cookie's token and the role, when the name and password match.
    fn sign_in(&self, name: &str, password: &str) -> Option<(String, Role)>;
    /// End the sign-in behind a cookie's token. Not one: nothing happens.
    fn sign_out(&self, token: &str);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "camelCase")]
pub enum Role {
    Owner {
        #[serde(default)]
        scopes: OwnerScopes,
        /// The paired device this is (`owner::clients`); none for a trusted
        /// computer or an in-process token.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_id: Option<String>,
        /// The server user this is (`db::users`): signed in with a
        /// password, or a device bound to them. None on the desktop and on a
        /// server with no users.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user_id: Option<String>,
    },
    Guest {
        conversation_id: String,
        #[serde(default)]
        allowed_tools: Vec<String>,
        /// The guest a guest-chat cookie names (`guests.rs`); none for a
        /// token made for one conversation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guest_id: Option<String>,
        /// The name the guest gave.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
}

impl Role {
    pub fn owner_all() -> Self {
        Self::owner_with_scopes(OwnerScopes::ALL)
    }

    pub fn owner_with_scopes(scopes: OwnerScopes) -> Self {
        Role::Owner {
            scopes,
            device_id: None,
            user_id: None,
        }
    }

    /// An owner's paired device, by its id.
    pub fn owner_device(scopes: OwnerScopes, device_id: impl Into<String>) -> Self {
        Role::Owner {
            scopes,
            device_id: Some(device_id.into()),
            user_id: None,
        }
    }

    /// This role, as the server user `user_id`.
    pub fn for_user(self, user_id: Option<String>) -> Self {
        match self {
            Role::Owner {
                scopes, device_id, ..
            } => Role::Owner {
                scopes,
                device_id,
                user_id,
            },
            guest => guest,
        }
    }

    /// The server user behind this role, if any.
    pub fn user_id(&self) -> Option<&str> {
        match self {
            Role::Owner { user_id, .. } => user_id.as_deref(),
            Role::Guest { .. } => None,
        }
    }

    /// The paired device behind this role, if any: for the log.
    pub fn device_id(&self) -> Option<&str> {
        match self {
            Role::Owner { device_id, .. } => device_id.as_deref(),
            Role::Guest { .. } => None,
        }
    }

    /// Whether this client may use the remote shell, which runs as the
    /// server's own account: anyone on a server without users, and only an
    /// admin on one with them (Settings → Remote control still has to allow
    /// it).
    pub fn may_use_shell(&self) -> bool {
        match self {
            Role::Owner { user_id: None, .. } => true,
            Role::Owner { scopes, .. } => scopes.admin,
            Role::Guest { .. } => false,
        }
    }

    /// Whether this client administers the computer (see [`OwnerScopes::admin`]).
    pub fn is_admin(&self) -> bool {
        matches!(self, Role::Owner { scopes, .. } if scopes.admin)
    }

    pub fn is_owner(&self) -> bool {
        matches!(self, Role::Owner { .. })
    }

    pub fn can_read(&self) -> bool {
        matches!(
            self,
            Role::Owner { scopes, .. } if scopes.read || scopes.drive || scopes.settings
        )
    }

    pub fn can_drive(&self) -> bool {
        matches!(self, Role::Owner { scopes, .. } if scopes.drive)
    }

    /// Whether this client may answer a prompt raised by `session_id`: an
    /// owner's device with Approve, or the guest whose conversation it is.
    pub fn can_answer_prompt(&self, session_id: &str) -> bool {
        match self {
            Role::Owner { scopes, .. } => scopes.approve,
            Role::Guest {
                conversation_id, ..
            } => conversation_id == session_id,
        }
    }

    pub fn can_write_settings(&self) -> bool {
        matches!(self, Role::Owner { scopes, .. } if scopes.settings)
    }

    pub fn can_access_conversation(&self, conv_id: &str) -> bool {
        match self {
            Role::Owner { scopes, .. } => scopes.read || scopes.drive || scopes.settings,
            Role::Guest {
                conversation_id, ..
            } => conversation_id == conv_id,
        }
    }

    pub fn can_drive_conversation(&self, conv_id: &str) -> bool {
        match self {
            Role::Owner { scopes, .. } => scopes.drive,
            Role::Guest {
                conversation_id, ..
            } => conversation_id == conv_id,
        }
    }

    pub fn guest_allowed_tools(&self) -> Option<&[String]> {
        match self {
            Role::Owner { .. } => None,
            Role::Guest { allowed_tools, .. } => Some(allowed_tools.as_slice()),
        }
    }
}

/// When an attempt failed, and the fingerprint of its credential if it had one.
type Failure = (Instant, Option<u64>);

/// Per-IP sliding-window throttle for failed authentication attempts.
///
/// A failure may carry a fingerprint of the credential that failed, and one
/// already counted in the window isn't counted again: a page with a stale
/// cookie makes several calls at once, every load, and each brings the same
/// cookie. Someone guessing brings a new credential each time, so each still
/// counts.
#[derive(Clone, Default)]
struct AuthThrottle {
    failures: Arc<Mutex<HashMap<IpAddr, Vec<Failure>>>>,
    keys: std::collections::hash_map::RandomState,
}

impl AuthThrottle {
    fn is_blocked(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let Ok(mut map) = self.failures.lock() else {
            return false;
        };
        let Some(times) = map.get_mut(&ip) else {
            return false;
        };
        times.retain(|(t, _)| now.duration_since(*t) < THROTTLE_WINDOW);
        let blocked = times.len() >= THROTTLE_MAX_FAILURES;
        if times.is_empty() {
            map.remove(&ip);
        }
        blocked
    }

    /// Count a failure; true when this one locks the address out.
    fn record_failure(&self, ip: IpAddr, credential: Option<u64>) -> bool {
        let now = Instant::now();
        let Ok(mut map) = self.failures.lock() else {
            return false;
        };
        let times = map.entry(ip).or_default();
        times.retain(|(t, _)| now.duration_since(*t) < THROTTLE_WINDOW);
        if credential.is_some() && times.iter().any(|(_, c)| *c == credential) {
            return false;
        }
        times.push((now, credential));
        times.len() == THROTTLE_MAX_FAILURES
    }

    /// The credentials a request brought, as one fingerprint.
    fn fingerprint(&self, headers: &HeaderMap) -> u64 {
        use std::hash::{BuildHasher, Hash, Hasher};
        let mut h = self.keys.build_hasher();
        for v in headers.get_all(header::AUTHORIZATION) {
            v.as_bytes().hash(&mut h);
        }
        for v in headers.get_all(header::COOKIE) {
            for pair in v.to_str().unwrap_or("").split(';') {
                if let Some((k, val)) = pair.split_once('=') {
                    let k = k.trim();
                    if k == SESSION_COOKIE || k == crate::http_api::guests::GUEST_COOKIE {
                        (k, val.trim()).hash(&mut h);
                    }
                }
            }
        }
        h.finish()
    }
}

/// Token store for Owner sessions, peer-to-peer links, and Guest-scoped links.
#[derive(Clone, Default)]
pub struct AuthConfig {
    owner_tokens: Arc<RwLock<HashSet<String>>>,
    guest_tokens: Arc<RwLock<HashMap<String, Role>>>,
    peer_trust: Arc<RwLock<Option<Arc<dyn PeerTrustChecker>>>>,
    token_validator: Arc<RwLock<Option<Arc<dyn TokenValidator>>>>,
    token_redeemer: Arc<RwLock<Option<Arc<dyn TokenRedeemer>>>>,
    password_login: Arc<RwLock<Option<Arc<dyn PasswordLogin>>>>,
    /// Where the audit log goes (`audit.rs`); none, and nothing is written.
    audit: Arc<RwLock<Option<Arc<dyn crate::http_api::audit::AuditSink>>>>,
    throttle: AuthThrottle,
    guests: crate::http_api::guests::Guests,
    /// Owners only from this computer: Remote control listens on this
    /// computer only while guest chat opens the port to the network.
    owner_local_only: Arc<std::sync::atomic::AtomicBool>,
    /// A paired device with Settings administers this computer: true on a
    /// server with no window, never on the desktop.
    settings_administers: Arc<std::sync::atomic::AtomicBool>,
}

impl AuthConfig {
    pub fn new() -> Self {
        Self::default()
    }

    /// Guest chat's link, cookies and limits.
    pub fn guests(&self) -> &crate::http_api::guests::Guests {
        &self.guests
    }

    /// Let owners in from this computer only (or from anywhere, off).
    pub fn set_owner_local_only(&self, on: bool) {
        self.owner_local_only
            .store(on, std::sync::atomic::Ordering::Relaxed);
        crate::access::changed();
    }

    /// Make a paired device with Settings this computer's administrator. A
    /// server with no window turns it on: nothing else could change who
    /// connects, the accounts or the devices.
    pub fn set_settings_administers(&self, on: bool) {
        self.settings_administers
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether a paired device with Settings administers this computer.
    pub fn settings_administers(&self) -> bool {
        self.settings_administers
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether `role` may come in from `peer_ip`: an owner from another
    /// computer is refused while [`Self::set_owner_local_only`] is on. A
    /// request with no known address (an in-process caller) is let in.
    fn owner_from_here(&self, role: &Role, peer_ip: Option<IpAddr>) -> bool {
        !role.is_owner() || peer_ip.is_none_or(|ip| self.owner_may_come_from(ip))
    }

    /// Whether owners get in from `ip` now: this computer always, others
    /// unless [`Self::set_owner_local_only`] is on.
    pub fn owner_may_come_from(&self, ip: IpAddr) -> bool {
        ip.to_canonical().is_loopback()
            || !self
                .owner_local_only
                .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_peer_trust(&self, checker: Option<Arc<dyn PeerTrustChecker>>) {
        if let Ok(mut g) = self.peer_trust.write() {
            *g = checker;
        }
    }

    pub fn set_token_validator(&self, validator: Option<Arc<dyn TokenValidator>>) {
        if let Ok(mut g) = self.token_validator.write() {
            *g = validator;
        }
    }

    pub fn set_token_redeemer(&self, redeemer: Option<Arc<dyn TokenRedeemer>>) {
        if let Ok(mut g) = self.token_redeemer.write() {
            *g = redeemer;
        }
    }

    pub fn set_password_login(&self, login: Option<Arc<dyn PasswordLogin>>) {
        if let Ok(mut g) = self.password_login.write() {
            *g = login;
        }
    }

    /// Signing in with a name and a password, while the server has users.
    pub fn password_login(&self) -> Option<Arc<dyn PasswordLogin>> {
        self.password_login
            .read()
            .ok()
            .and_then(|g| g.clone())
            .filter(|login| login.enabled())
    }

    pub fn add_owner_token(&self, token: impl Into<String>) {
        if let Ok(mut g) = self.owner_tokens.write() {
            g.insert(token.into());
        }
    }

    pub fn remove_owner_token(&self, token: &str) -> bool {
        let removed = self.owner_tokens.write().is_ok_and(|mut g| g.remove(token));
        crate::access::changed();
        removed
    }

    pub fn add_guest_token(
        &self,
        token: impl Into<String>,
        conversation_id: impl Into<String>,
        allowed_tools: Vec<String>,
    ) {
        if let Ok(mut g) = self.guest_tokens.write() {
            g.insert(
                token.into(),
                Role::Guest {
                    conversation_id: conversation_id.into(),
                    allowed_tools,
                    guest_id: None,
                    name: None,
                },
            );
        }
    }

    pub fn remove_guest_token(&self, token: &str) -> bool {
        let removed = self
            .guest_tokens
            .write()
            .is_ok_and(|mut g| g.remove(token).is_some());
        crate::access::changed();
        removed
    }

    /// Write the audit log through `sink` (`audit.rs`), or stop writing it.
    pub fn set_audit(&self, sink: Option<Arc<dyn crate::http_api::audit::AuditSink>>) {
        if let Ok(mut g) = self.audit.write() {
            *g = sink;
        }
    }

    /// Record `event` in the audit log, if there is one.
    pub fn audit(&self, event: crate::http_api::audit::AuditEvent) {
        let sink = self.audit.read().ok().and_then(|g| g.clone());
        if let Some(sink) = sink {
            sink.record(event);
        }
    }

    /// A failure that locked `ip` out, for the audit log.
    fn audit_throttled(&self, ip: IpAddr) {
        self.audit(crate::http_api::audit::AuditEvent::new(
            None,
            Some(ip),
            "throttled",
            crate::db::AuditOutcome::Refused,
        ));
    }

    pub fn is_throttled(&self, peer_ip: Option<IpAddr>) -> bool {
        peer_ip.is_some_and(|ip| self.throttle.is_blocked(ip))
    }

    /// Count a failed attempt: a wrong token handed in, or a wrong password.
    pub fn record_auth_failure(&self, peer_ip: Option<IpAddr>) {
        if let Some(ip) = peer_ip {
            if self.throttle.record_failure(ip, None) {
                self.audit_throttled(ip);
            }
        }
    }

    /// Count a request whose credentials (Bearer token, session or guest
    /// cookie) were wrong, once per credential in the window.
    pub fn record_credential_failure(&self, peer_ip: Option<IpAddr>, headers: &HeaderMap) {
        if let Some(ip) = peer_ip {
            let fingerprint = self.throttle.fingerprint(headers);
            if self.throttle.record_failure(ip, Some(fingerprint)) {
                self.audit_throttled(ip);
            }
        }
    }

    pub fn authenticate_token(&self, candidate: &str) -> Option<Role> {
        self.token_role(candidate, true)
    }

    /// The role `candidate` gives. Not `in_use`, it is only looked at: an
    /// open stream's, checked again.
    fn token_role(&self, candidate: &str, in_use: bool) -> Option<Role> {
        if candidate.is_empty() {
            return None;
        }
        if let Ok(owners) = self.owner_tokens.read() {
            if owners.iter().any(|tok| token_matches(tok, candidate)) {
                return Some(Role::owner_all());
            }
        }
        if let Ok(guests) = self.guest_tokens.read() {
            for (tok, role) in guests.iter() {
                if token_matches(tok, candidate) {
                    return Some(role.clone());
                }
            }
        }
        if let Ok(val) = self.token_validator.read() {
            if let Some(v) = val.as_ref() {
                let role = if in_use {
                    v.validate(candidate)
                } else {
                    v.still_valid(candidate)
                };
                if role.is_some() {
                    return role;
                }
            }
        }
        None
    }

    /// Authenticate an existing token OR redeem a one-time pairing code via `token_redeemer`.
    /// Returns `(session_token_for_cookie, Role)`.
    pub fn redeem_or_authenticate(&self, candidate: &str) -> Option<(String, Role)> {
        if let Some(role) = self.authenticate_token(candidate) {
            return Some((candidate.to_string(), role));
        }
        if let Ok(red) = self.token_redeemer.read() {
            if let Some(r) = red.as_ref() {
                return r.redeem(candidate);
            }
        }
        None
    }

    /// Extract Bearer token (or [`SESSION_COOKIE`]) from HTTP headers.
    pub fn authenticate_headers(&self, headers: &HeaderMap) -> Result<Role, StatusCode> {
        self.authenticate_request(headers, None)
    }

    /// Authenticate HTTP headers (Bearer token or session cookie), falling back
    /// to the pluggable `PeerTrustChecker` ("My whole network" / "These computers")
    /// when no explicit credential was supplied. Enforces cross-site `Origin` check,
    /// IP failure throttle, and `X-Haruspex: 1` CSRF header on cookie/trusted-peer calls.
    pub fn authenticate_request(
        &self,
        headers: &HeaderMap,
        peer_ip: Option<IpAddr>,
    ) -> Result<Role, StatusCode> {
        self.authenticate_request_opts(headers, peer_ip, true)
    }

    /// Authenticate with explicit control over whether `X-Haruspex: 1` is required
    /// on cookie/trusted-peer requests (`false` only for `GET /api/v1/media/*`,
    /// `GET /api/v1/events` and `GET /api/v1/voice`, where browsers cannot attach
    /// custom headers).
    pub fn authenticate_request_opts(
        &self,
        headers: &HeaderMap,
        peer_ip: Option<IpAddr>,
        require_csrf_header: bool,
    ) -> Result<Role, StatusCode> {
        let result = self.authenticate_request_quiet(headers, peer_ip, require_csrf_header);
        if result == Err(StatusCode::UNAUTHORIZED) && brings_credential(headers) {
            self.record_credential_failure(peer_ip, headers);
        }
        result
    }

    /// [`Self::authenticate_request_opts`] without counting a failure: for a
    /// caller with another way in to try first (guest chat's trusted
    /// addresses), which counts it if that fails too.
    pub fn authenticate_request_quiet(
        &self,
        headers: &HeaderMap,
        peer_ip: Option<IpAddr>,
        require_csrf_header: bool,
    ) -> Result<Role, StatusCode> {
        if cross_site(headers) {
            return Err(StatusCode::FORBIDDEN);
        }
        if self.is_throttled(peer_ip) {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        match self.authenticate_any(headers, peer_ip, require_csrf_header, true) {
            Ok(role) if !self.owner_from_here(&role, peer_ip) => Err(StatusCode::UNAUTHORIZED),
            other => other,
        }
    }

    /// What an open event stream's request would be let in as now, or `None`
    /// when it no longer would. Neither a use of its credentials nor an
    /// attempt: nothing is extended, noted or counted, and someone else's
    /// wrong guesses from the same address don't end it.
    pub fn still_allowed(&self, headers: &HeaderMap, peer_ip: Option<IpAddr>) -> Option<Role> {
        self.authenticate_any(headers, peer_ip, false, false)
            .ok()
            .filter(|role| self.owner_from_here(role, peer_ip))
    }

    fn authenticate_any(
        &self,
        headers: &HeaderMap,
        peer_ip: Option<IpAddr>,
        require_csrf_header: bool,
        in_use: bool,
    ) -> Result<Role, StatusCode> {
        let has_csrf_header =
            !require_csrf_header || headers.get(CSRF_HEADER).is_some_and(|v| v == "1");

        let mut saw_invalid_bearer = false;
        if let Some(auth) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        {
            if let Some(tok) = auth
                .strip_prefix("Bearer ")
                .or_else(|| auth.strip_prefix("bearer "))
            {
                if let Some(role) = self.token_role(tok.trim(), in_use) {
                    return Ok(role);
                }
                saw_invalid_bearer = true;
            }
        }
        if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
            for part in cookie_hdr.split(';') {
                if let Some(val) = part
                    .trim()
                    .strip_prefix(SESSION_COOKIE)
                    .and_then(|v| v.strip_prefix('='))
                {
                    if let Some(role) = self.token_role(val.trim(), in_use) {
                        if !has_csrf_header {
                            return Err(StatusCode::FORBIDDEN);
                        }
                        return Ok(role);
                    }
                }
            }
        }
        // A trusted address makes an owner before a guest's cookie does: an
        // owner who opened their own guest link stays the owner. Not where
        // owners must be local and this address isn't: there a guest's
        // cookie still counts.
        if !saw_invalid_bearer {
            if let Some(ip) = peer_ip {
                if let Ok(trust) = self.peer_trust.read() {
                    if let Some(checker) = trust.as_ref() {
                        if let Some(role) = checker
                            .trusted_role(ip, headers)
                            .filter(|role| self.owner_from_here(role, peer_ip))
                        {
                            if !has_csrf_header {
                                return Err(StatusCode::FORBIDDEN);
                            }
                            return Ok(role);
                        }
                    }
                }
            }
        }
        if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
            // A guest's cookie (`guests.rs`). An owner's credential or trusted
            // address, above, wins when a browser has both.
            for part in cookie_hdr.split(';') {
                if let Some(val) = part
                    .trim()
                    .strip_prefix(crate::http_api::guests::GUEST_COOKIE)
                    .and_then(|v| v.strip_prefix('='))
                {
                    let guest = if in_use {
                        self.guests.role_from_cookie(val, peer_ip, headers)
                    } else {
                        self.guests
                            .role_still_good(val, peer_ip, headers)
                            .ok_or(crate::http_api::guests::GuestRefusal::Off)
                    };
                    match guest {
                        Ok(role) => {
                            if !has_csrf_header {
                                return Err(StatusCode::FORBIDDEN);
                            }
                            return Ok(role);
                        }
                        Err(crate::http_api::guests::GuestRefusal::Full) => {
                            return Err(StatusCode::SERVICE_UNAVAILABLE);
                        }
                        // A cookie from an old link is no credential, nor is
                        // one a computer got that is no longer allowed.
                        Err(crate::http_api::guests::GuestRefusal::Off) => {}
                    }
                }
            }
        }
        Err(StatusCode::UNAUTHORIZED)
    }
}

/// Whether a request brought something to check: a Bearer token, or an
/// owner's or a guest's cookie. Only a wrong one counts toward the throttle,
/// which is there to stop token guessing. A page that isn't signed in yet
/// asks for several things at once with none, and those used to lock its
/// own sign-in out for a minute.
pub fn brings_credential(headers: &HeaderMap) -> bool {
    if headers.contains_key(header::AUTHORIZATION) {
        return true;
    }
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.split_once('='))
        .any(|(k, _)| {
            let k = k.trim();
            k == SESSION_COOKIE || k == crate::http_api::guests::GUEST_COOKIE
        })
}

/// The cookie a browser signed in through `/api/v1/auth/session` holds: a
/// device's token, so the owner API's own routes take it too.
///
/// The `__Host-` prefix: browsers take such a cookie only over HTTPS, for one
/// host and every path. Other programs on the same host name, on other ports,
/// share its cookies, and without the prefix one could put its own in the way
/// on a narrower path.
pub const SESSION_COOKIE: &str = "__Host-haruspex_session";

/// Format the `Set-Cookie` header value for an authenticated session.
pub fn build_session_cookie(token: &str) -> String {
    format!("{SESSION_COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Secure")
}

/// How long a password sign-in lasts after its last use: 30 days. The
/// browser's cookie is set again for as long whenever the page loads.
pub const LOGIN_LIFETIME_SECS: i64 = 30 * 86_400;

/// How long a paired browser keeps its device's token: a year, and again from
/// each page load. The token itself lasts until the device is revoked.
pub const DEVICE_COOKIE_SECS: i64 = 365 * 86_400;

/// A password sign-in's token starts with this; a device's with `hsx_`.
pub const LOGIN_TOKEN_PREFIX: &str = "hsu_";

/// The `Set-Cookie` value that keeps an owner's browser signed in after it
/// closes: as long as a password sign-in lasts on the server, or a device's
/// [`DEVICE_COOKIE_SECS`].
pub fn build_owner_cookie(token: &str) -> String {
    let max_age = if token.starts_with(LOGIN_TOKEN_PREFIX) {
        LOGIN_LIFETIME_SECS
    } else {
        DEVICE_COOKIE_SECS
    };
    build_login_cookie(token, max_age)
}

/// The `Set-Cookie` value for a session that lasts `max_age` seconds in the
/// browser.
pub fn build_login_cookie(token: &str, max_age: i64) -> String {
    format!("{}; Max-Age={max_age}", build_session_cookie(token))
}

/// A request's session cookie, if it has one.
pub fn session_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == SESSION_COOKIE)
        .map(|(_, v)| v.trim().to_string())
}

/// Format the `Set-Cookie` header value that clears [`SESSION_COOKIE`].
pub fn build_clear_session_cookie() -> String {
    build_login_cookie("", 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_a_server_with_users_only_an_admin_gets_the_shell() {
        let mut admin = OwnerScopes::ALL;
        admin.admin = true;
        assert!(Role::owner_all().may_use_shell(), "no users: as before");
        assert!(Role::owner_with_scopes(admin)
            .for_user(Some("ann".into()))
            .may_use_shell());
        assert!(!Role::owner_all()
            .for_user(Some("bob".into()))
            .may_use_shell());
        let guest = Role::Guest {
            conversation_id: "c".into(),
            allowed_tools: Vec::new(),
            guest_id: None,
            name: None,
        };
        assert!(!guest.may_use_shell());
        assert_eq!(guest.clone().for_user(Some("x".into())), guest);
    }

    fn with(name: header::HeaderName, value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(name, value.parse().unwrap());
        h
    }

    #[test]
    fn only_a_wrong_credential_counts_toward_the_throttle() {
        let auth = AuthConfig::new();
        let ip = Some(IpAddr::from([192, 168, 1, 9]));
        // A page not signed in yet asks with nothing, many times over.
        for _ in 0..THROTTLE_MAX_FAILURES * 2 {
            let r = auth.authenticate_request(&HeaderMap::new(), ip);
            assert_eq!(r, Err(StatusCode::UNAUTHORIZED));
        }
        assert!(!auth.is_throttled(ip));
        // Guessing still locks it out, by token or by cookie.
        for i in 0..THROTTLE_MAX_FAILURES {
            let h = if i % 2 == 0 {
                with(header::AUTHORIZATION, &format!("Bearer hsx_guess{i}"))
            } else {
                with(
                    header::COOKIE,
                    &format!("__Host-haruspex_session=hsx_guess{i}"),
                )
            };
            let _ = auth.authenticate_request(&h, ip);
        }
        assert!(auth.is_throttled(ip));
    }

    #[test]
    fn a_stale_cookie_counts_once_however_often_the_page_brings_it() {
        let auth = AuthConfig::new();
        let ip = Some(IpAddr::from([192, 168, 1, 9]));
        // Another Haruspex on this host left its cookie: every call of every
        // page load brings it.
        let stale = with(
            header::COOKIE,
            "theme=dark; __Host-haruspex_session=hsx_from_elsewhere",
        );
        for _ in 0..THROTTLE_MAX_FAILURES * 3 {
            let _ = auth.authenticate_request(&stale, ip);
        }
        assert!(!auth.is_throttled(ip));
        // The person then has their tries at a password, less the one.
        for _ in 0..THROTTLE_MAX_FAILURES - 2 {
            auth.record_auth_failure(ip);
        }
        assert!(!auth.is_throttled(ip));
        auth.record_auth_failure(ip);
        assert!(auth.is_throttled(ip));
    }

    #[test]
    fn an_open_streams_access_is_looked_at_without_using_it() {
        #[derive(Default)]
        struct Uses(std::sync::atomic::AtomicUsize);
        impl TokenValidator for Uses {
            fn validate(&self, candidate: &str) -> Option<Role> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                self.still_valid(candidate)
            }
            fn still_valid(&self, candidate: &str) -> Option<Role> {
                (candidate == "good").then(Role::owner_all)
            }
        }
        let auth = AuthConfig::new();
        let uses = Arc::new(Uses::default());
        auth.set_token_validator(Some(uses.clone()));
        let ip = Some(IpAddr::from([192, 168, 1, 9]));
        let good = with(header::COOKIE, "__Host-haruspex_session=good");
        let bad = with(header::COOKIE, "__Host-haruspex_session=bad");
        // Another browser at the address guesses itself out.
        for _ in 0..THROTTLE_MAX_FAILURES {
            auth.record_auth_failure(ip);
        }
        assert!(auth.is_throttled(ip));
        assert_eq!(auth.still_allowed(&good, ip), Some(Role::owner_all()));
        assert_eq!(auth.still_allowed(&bad, ip), None);
        assert_eq!(auth.still_allowed(&HeaderMap::new(), ip), None);
        assert_eq!(uses.0.load(std::sync::atomic::Ordering::SeqCst), 0);
        // Owners from this computer only: the address counts here too.
        auth.set_owner_local_only(true);
        assert_eq!(auth.still_allowed(&good, ip), None);
        let here = Some(IpAddr::from([127, 0, 0, 1]));
        assert!(auth.still_allowed(&good, here).is_some());
    }

    /// Another program on this host name, on another port, shares its cookies.
    /// It can write one under our old name, or for a narrower path, but not one
    /// with the `__Host-` prefix.
    #[test]
    fn a_cookie_without_the_prefix_signs_nobody_in() {
        let auth = AuthConfig::new();
        auth.add_owner_token("good");
        let mut planted = with(header::COOKIE, "haruspex_session=good; haruspex_guest=x");
        planted.insert(CSRF_HEADER, "1".parse().unwrap());
        assert_eq!(
            auth.authenticate_headers(&planted),
            Err(StatusCode::UNAUTHORIZED)
        );
        assert!(!brings_credential(&planted));
        assert_eq!(session_cookie(&planted), None);
        for cookie in [build_session_cookie("t"), build_clear_session_cookie()] {
            assert!(cookie.starts_with("__Host-haruspex_session="), "{cookie}");
            assert!(cookie.contains("; Path=/") && cookie.contains("; Secure"));
            assert!(!cookie.contains("Domain"), "{cookie}");
        }
    }

    #[test]
    fn a_credential_is_a_bearer_or_an_owner_or_guest_cookie() {
        assert!(!brings_credential(&HeaderMap::new()));
        assert!(!brings_credential(&with(header::COOKIE, "theme=dark")));
        assert!(brings_credential(&with(header::AUTHORIZATION, "Bearer x")));
        assert!(brings_credential(&with(
            header::COOKIE,
            "a=1; __Host-haruspex_session=x"
        )));
        assert!(brings_credential(&with(
            header::COOKIE,
            "__Host-haruspex_guest=x"
        )));
    }
}
