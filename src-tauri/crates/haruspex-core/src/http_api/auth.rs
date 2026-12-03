//! Role-based Bearer/cookie auth distinguishing `Role::Owner` and `Role::Guest`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};

use crate::net_auth::token_matches;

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
}

impl AuthConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_owner_token(&self, token: impl Into<String>) {
        if let Ok(mut g) = self.owner_tokens.write() {
            g.insert(token.into());
        }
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
        None
    }

    /// Extract Bearer token (or `haruspex_session=` cookie) from HTTP headers.
    pub fn authenticate_headers(&self, headers: &HeaderMap) -> Result<Role, StatusCode> {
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
