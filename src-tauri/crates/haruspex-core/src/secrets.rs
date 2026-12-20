//! Secret storage abstraction and log/error secret redaction for `haruspex-core`.
//!
//! Keeps `haruspex-core` free of OS keyring / Tauri dependencies while
//! preserving Haruspex's strict secret-redaction invariant across inference
//! HTTP logs, error messages, and URLs.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

/// Abstract secret storage implemented by `src-tauri/src/secrets.rs` in the
/// desktop app and by [`MemorySecretStore`] in tests.
pub trait SecretStore: Send + Sync {
    fn get_secret(&self, key: &str) -> Result<Option<String>, String>;
    fn set_secret(&self, key: &str, value: &str) -> Result<(), String>;
    fn delete_secret(&self, key: &str) -> Result<(), String>;

    /// Snapshot of currently known secret values for [`SecretRedactor`] scrubbing.
    fn known_secret_values(&self) -> Vec<String> {
        Vec::new()
    }
}

/// The kinds of secret each server user has their own of (#1782): their email
/// and calendar passwords, and their backup jobs' passphrases. On a server with users one is kept as
/// `u:<user id>:<key>` ([`owned_key`]), so two users' accounts with the same
/// key never share a password, and nobody reaches another's.
pub const PERSONAL_NAMESPACES: &[&str] = &["email:", "dav:", "backup:"];

/// Whether `key` is of a kind each user has their own of.
pub fn is_personal(key: &str) -> bool {
    PERSONAL_NAMESPACES.iter().any(|ns| key.starts_with(ns))
}

/// Where `key` is kept for `owner`, the server user it belongs to: under
/// their prefix when it is a [`PERSONAL_NAMESPACES`] key and there is an
/// owner; as it is otherwise (the desktop, a server with no users, and the
/// instance's own secrets).
pub fn owned_key(owner: Option<&str>, key: &str) -> Result<String, String> {
    match owner {
        Some(id) if is_personal(key) => user_key(id, key),
        _ => Ok(key.to_string()),
    }
}

/// `key` under server user `user`'s prefix, `u:<user id>:<key>`: one of
/// theirs alone, whatever its kind.
pub fn user_key(user: &str, key: &str) -> Result<String, String> {
    // `user_files::is_user_id`, which this module can't reach without a cycle.
    let is_user_id = uuid::Uuid::parse_str(user).is_ok_and(|u| u.hyphenated().to_string() == user);
    if !is_user_id {
        return Err(format!("{user:?} is not a user"));
    }
    Ok(format!("u:{user}:{key}"))
}

/// In-memory [`SecretStore`] for unit/integration tests and headless harnesses.
#[derive(Clone, Default, Debug)]
pub struct MemorySecretStore {
    values: Arc<RwLock<HashMap<String, String>>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_secret(self, key: impl Into<String>, value: impl Into<String>) -> Self {
        let _ = self.set_secret(&key.into(), &value.into());
        self
    }
}

impl SecretStore for MemorySecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>, String> {
        let guard = self
            .values
            .read()
            .map_err(|_| "secret store lock poisoned".to_string())?;
        Ok(guard.get(key).cloned())
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), String> {
        let mut guard = self
            .values
            .write()
            .map_err(|_| "secret store lock poisoned".to_string())?;
        guard.insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<(), String> {
        let mut guard = self
            .values
            .write()
            .map_err(|_| "secret store lock poisoned".to_string())?;
        guard.remove(key);
        Ok(())
    }

    fn known_secret_values(&self) -> Vec<String> {
        self.values
            .read()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default()
    }
}

/// Replacement marker inserted wherever a secret is scrubbed.
pub const REDACTED: &str = "[REDACTED]";

/// Minimum length, in characters, for a registered literal secret to be
/// scrubbed. A shorter one is too likely to be a word: a saved password of
/// `home` blanked every `/home/` path in every tool result and answer. Six is
/// what the host's scrubber has always used (`text_util::redact_secrets`).
const MIN_SECRET_LEN: usize = 6;

/// Scrubs registered secret values, `Bearer <token>` headers, and URL basic-auth
/// credentials from arbitrary error strings and debug logs.
#[derive(Clone, Default, Debug)]
pub struct SecretRedactor {
    literals: Arc<RwLock<HashSet<String>>>,
}

impl SecretRedactor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a secret value to scrub from all future [`Self::redact`] calls.
    pub fn register(&self, value: &str) {
        let trimmed = value.trim();
        if trimmed.chars().count() < MIN_SECRET_LEN {
            return;
        }
        if let Ok(mut guard) = self.literals.write() {
            guard.insert(trimmed.to_string());
        }
    }

    /// Register multiple secret values at once (e.g. from [`SecretStore::known_secret_values`]).
    pub fn register_all<I, S>(&self, values: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        if let Ok(mut guard) = self.literals.write() {
            for v in values {
                let trimmed = v.as_ref().trim();
                if trimmed.chars().count() >= MIN_SECRET_LEN {
                    guard.insert(trimmed.to_string());
                }
            }
        }
    }

    /// Scrub registered literals, bearer tokens, and URL credentials from `input`.
    pub fn redact(&self, input: &str) -> String {
        let mut out = input.to_string();

        // 1. Registered secret values (longest first so prefix collisions don't leak suffixes).
        let mut known: Vec<String> = self
            .literals
            .read()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default();
        known.sort_by_key(|s| std::cmp::Reverse(s.len()));
        for secret in &known {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), REDACTED);
            }
        }

        // 2. Bearer tokens (case-insensitive "Bearer <non-whitespace>").
        out = redact_bearer_tokens(&out);

        // 3. Basic-auth credentials in URLs ("scheme://user:pass@host").
        out = redact_url_credentials(&out);

        out
    }
}

fn redact_bearer_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if i + 7 <= bytes.len() && bytes[i..i + 7].eq_ignore_ascii_case(b"bearer ") {
            out.push_str(&input[i..i + 7]);
            i += 7;
            let start = i;
            for ch in input[i..].chars() {
                if ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ')' | ']' | '}') {
                    break;
                }
                i += ch.len_utf8();
            }
            if i > start {
                out.push_str(REDACTED);
            }
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn redact_url_credentials(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(scheme_pos) = rest.find("://") {
        let after_scheme = scheme_pos + 3;
        out.push_str(&rest[..after_scheme]);
        rest = &rest[after_scheme..];
        let authority_end = rest
            .find(|c: char| {
                matches!(
                    c,
                    '/' | '?' | '#' | '"' | '\'' | ',' | '}' | ']' | ')' | '<' | '>'
                ) || c.is_ascii_whitespace()
            })
            .unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if let Some(at_pos) = authority.rfind('@') {
            out.push_str(REDACTED);
            out.push('@');
            out.push_str(&authority[at_pos + 1..]);
        } else {
            out.push_str(authority);
        }
        rest = &rest[authority_end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_shorter_than_a_word_is_not_blanked_from_text() {
        let redactor = SecretRedactor::new();
        // Saved passwords both: one a word, one long enough to be a secret.
        redactor.register("home");
        redactor.register_all(["mail", "hunter2x"]);
        assert_eq!(
            redactor.redact("/home/tim/mail has hunter2x"),
            "/home/tim/mail has [REDACTED]"
        );
    }

    #[test]
    fn redacts_registered_secrets_longest_first() {
        let redactor = SecretRedactor::new();
        redactor.register("sk-secret");
        redactor.register("sk-secret-longer-suffix");
        let cleaned = redactor.redact("failed with key sk-secret-longer-suffix and sk-secret");
        assert_eq!(cleaned, "failed with key [REDACTED] and [REDACTED]");
    }

    #[test]
    fn redacts_bearer_tokens_and_url_basic_auth() {
        let redactor = SecretRedactor::new();
        let raw = "Authorization: Bearer or-v1-abc123xyz failed on https://alice:s3cr3t@api.example.com/v1/chat";
        let cleaned = redactor.redact(raw);
        assert_eq!(
            cleaned,
            "Authorization: Bearer [REDACTED] failed on https://[REDACTED]@api.example.com/v1/chat"
        );
    }

    #[test]
    fn memory_secret_store_roundtrip() {
        let store = MemorySecretStore::new().with_secret("k1", "val12345");
        assert_eq!(store.get_secret("k1").unwrap().as_deref(), Some("val12345"));
        assert_eq!(store.known_secret_values(), vec!["val12345".to_string()]);
        store.delete_secret("k1").unwrap();
        assert_eq!(store.get_secret("k1").unwrap(), None);
    }

    #[test]
    fn url_credential_redaction_does_not_span_json_fields() {
        let r = SecretRedactor::new();
        let json = r#"{"remoteBaseUrl":"http://compute:3000","email":"tim@example.com"}"#;
        assert_eq!(r.redact(json), json);
        let with_creds = r#"{"url":"https://alice:pw@host:8080/v1","email":"tim@example.com"}"#;
        assert_eq!(
            r.redact(with_creds),
            r#"{"url":"https://[REDACTED]@host:8080/v1","email":"tim@example.com"}"#
        );
    }
}
