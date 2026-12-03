//! Role-based Bearer/cookie auth distinguishing `Role::Owner` and `Role::Guest`.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, RwLock};

use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};

use crate::net_auth::token_matches;

/// Request extension populated by the server listener with the peer's IP address.
#[derive(Clone, Copy, Debug)]
pub struct PeerIp(pub IpAddr);

/// Pluggable peer-network trust policy ("My whole network" / "These computers").
/// Kept behind a trait so future headless multi-user deployments can swap in
/// custom auth / SSO / user-login providers cleanly.
pub trait PeerTrustChecker: Send + Sync {
    fn is_trusted_peer(&self, peer_ip: IpAddr, headers: &HeaderMap) -> bool;
}

/// Pluggable live token validator (e.g. backed by `owner::clients::Clients` so
/// persisted device tokens work across restarts and revocations take effect immediately).
pub trait TokenValidator: Send + Sync {
    fn validate(&self, candidate: &str) -> Option<Role>;
}

/// Pluggable one-time pairing-code redeemer (e.g. `#pair=<code>` links from
/// Settings → Remote control, or future user-login credential exchange).
/// Returns `Some((session_token, Role))` on success.
pub trait TokenRedeemer: Send + Sync {
    fn redeem(&self, candidate: &str) -> Option<(String, Role)>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "camelCase")]
pub enum Role {
    Owner,
    Guest {
        conversation_id: String,
        #[serde(default)]
        allowed_tools: Vec<String>,
    },
}

impl Role {
    pub fn is_owner(&self) -> bool {
        matches!(self, Role::Owner)
    }

    pub fn can_access_conversation(&self, conv_id: &str) -> bool {
        match self {
            Role::Owner => true,
            Role::Guest {
                conversation_id, ..
            } => conversation_id == conv_id,
        }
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
}

impl AuthConfig {
    pub fn new() -> Self {
        Self::default()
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

    pub fn add_owner_token(&self, token: impl Into<String>) {
        if let Ok(mut g) = self.owner_tokens.write() {
            g.insert(token.into());
        }
    }

    pub fn remove_owner_token(&self, token: &str) -> bool {
        if let Ok(mut g) = self.owner_tokens.write() {
            return g.remove(token);
        }
        false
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
                },
            );
        }
    }

    pub fn remove_guest_token(&self, token: &str) -> bool {
        if let Ok(mut g) = self.guest_tokens.write() {
            return g.remove(token).is_some();
        }
        false
    }

    pub fn authenticate_token(&self, candidate: &str) -> Option<Role> {
        if candidate.is_empty() {
            return None;
        }
        if let Ok(owners) = self.owner_tokens.read() {
            if owners.iter().any(|tok| token_matches(tok, candidate)) {
                return Some(Role::Owner);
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
                if let Some(role) = v.validate(candidate) {
                    return Some(role);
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

    /// Extract Bearer token (or `haruspex_session=` cookie) from HTTP headers.
    pub fn authenticate_headers(&self, headers: &HeaderMap) -> Result<Role, StatusCode> {
        self.authenticate_request(headers, None)
    }

    /// Authenticate HTTP headers (Bearer token or session cookie), falling back
    /// to the pluggable `PeerTrustChecker` ("My whole network" / "These computers")
    /// when no explicit credential was supplied.
    pub fn authenticate_request(
        &self,
        headers: &HeaderMap,
        peer_ip: Option<IpAddr>,
    ) -> Result<Role, StatusCode> {
        if let Some(auth) = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        {
            if let Some(tok) = auth
                .strip_prefix("Bearer ")
                .or_else(|| auth.strip_prefix("bearer "))
            {
                if let Some(role) = self.authenticate_token(tok.trim()) {
                    return Ok(role);
                }
            }
        }
        if let Some(cookie_hdr) = headers
            .get(axum::http::header::COOKIE)
            .and_then(|v| v.to_str().ok())
        {
            for part in cookie_hdr.split(';') {
                if let Some(val) = part.trim().strip_prefix("haruspex_session=") {
                    if let Some(role) = self.authenticate_token(val.trim()) {
                        return Ok(role);
                    }
                }
            }
        }
        if let Some(ip) = peer_ip {
            if let Ok(trust) = self.peer_trust.read() {
                if let Some(checker) = trust.as_ref() {
                    if checker.is_trusted_peer(ip, headers) {
                        return Ok(Role::Owner);
                    }
                }
            }
        }
        Err(StatusCode::UNAUTHORIZED)
    }
}

/// Format the `Set-Cookie` header value for an authenticated session.
pub fn build_session_cookie(token: &str, secure: bool) -> String {
    if secure {
        format!("haruspex_session={token}; HttpOnly; SameSite=Strict; Path=/; Secure")
    } else {
        format!("haruspex_session={token}; HttpOnly; SameSite=Strict; Path=/")
    }
}

/// Format the `Set-Cookie` header value that clears `haruspex_session`.
pub fn build_clear_session_cookie(secure: bool) -> String {
    if secure {
        "haruspex_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0; Secure".to_string()
    } else {
        "haruspex_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0".to_string()
    }
}
