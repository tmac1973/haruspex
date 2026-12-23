//! What a Remote control client may change in the settings.
//!
//! Three kinds of setting stay on the computer:
//!
//! - **Secrets.** A read blanks them, and a write may not set or change one.
//! - **Who reaches this computer, and what it runs on its own.** Remote
//!   control, guest chat, other computers, the proxies, the cameras, the
//!   accounts and MCP servers under Integrations, the Python sandbox's policy,
//!   and every path to a program the app starts.
//! - **Where a stored API key is sent.** A key in Settings → API keys is a
//!   value with an id, tied to no host: the app sends it wherever an entry
//!   naming its id points. A client that could pair a key id with a URL of its
//!   choosing could have the app send the key there, so a write may only use a
//!   pairing the settings already hold.
//!
//! The rules match the ones `settings.patch` has always applied
//! (`src/lib/engine/settings.ts`, `src/lib/engine/keyBinding.ts`).

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::secrets::{SecretRedactor, REDACTED};

/// True when `key`, a top-level setting, can only be changed on the computer.
pub fn is_desktop_only_setting_key(key: &str) -> bool {
    // Remote control and guest chat: who can connect, and with what rights.
    if key.starts_with("ownerApi") || key.starts_with("remoteAccess") {
        return true;
    }
    // Any path to a program the app runs.
    if key.ends_with("BinaryPath") || key.ends_with("ExecutablePath") {
        return true;
    }
    matches!(
        key,
        // The API-key store, and the accounts and MCP servers: secrets, and
        // commands the app starts by itself.
        "apiKeys"
            | "integrations"
            // Other computers.
            | "peersEnabled"
            | "peers"
            | "refusedPeers"
            // Stored credentials bound to an endpoint.
            | "proxy"
            | "searchProxy"
            | "cameras"
            | "cameraTrustedServers"
            // Folders that skills load from, and repositories trusted to bring their own.
            | "skills"
            // What sandboxed Python may do.
            | "sandboxEnabled"
            | "sandboxApproval"
            | "sandboxNetAccess"
            | "sandboxTimeoutSeconds"
            // Programs and arguments the app runs.
            | "browserPath"
            | "videoFfmpegPath"
            | "videoFfprobePath"
            | "videoMeltPath"
            | "videoFfmpegChoice"
            | "videoMeltChoice"
            | "llamaServerExtraArgs"
            | "shellBinary"
            | "shellSelection"
            | "uvPath"
            | "pythonPath"
            | "ruffPath"
            // Whether commands run without asking, and files outside a
            // Code session's folder are reached.
            | "codeAutoApprove"
            | "codeOutsideFolder"
            | "codeCommandExec"
            | "shellFullAccessDefault"
    )
}

/// Paths inside an otherwise writable setting that stay on the computer: each
/// binds stored API keys to URLs.
const DESKTOP_ONLY_PATHS: &[&str] = &["inferenceBackend.remoteServers"];

/// Fields that hold a secret, wherever they sit.
const SECRET_FIELDS: &[&str] = &[
    "braveApiKey",
    "remoteApiKey",
    "remoteAccessToken",
    "password",
    "api_key",
    "apiKey",
    "token",
];

/// Names that look like a secret's and are not one.
const NOT_SECRETS: &[&str] = &[
    "apiKeys",
    "maxResponseTokens",
    "maxTokens",
    "prompt_tokens",
    "completion_tokens",
    "total_tokens",
    "actual_tokens",
    "limit_tokens",
    "profileToken",
    "secrets",
    "storedSecrets",
    "auth",
    "hasSecret",
];

/// Fields whose whole value is secret: an MCP server's `secrets` map and its
/// `args` (`--api-key=…`).
const SECRET_CONTAINERS: &[&str] = &["secrets", "args"];

/// The name a stored password is kept under (`dav:<account id>`), not the
/// password: a client reads it, since it names it to use or delete the
/// password, but may not point it at another one.
const PASSWORD_REF: &str = "passwordRef";

/// Whether a write may not set or change `key`.
fn is_fixed_key(key: &str) -> bool {
    key == PASSWORD_REF || is_secret_key(key)
}

fn is_secret_key(key: &str) -> bool {
    static LOOKS_SECRET: OnceLock<Regex> = OnceLock::new();
    if key == PASSWORD_REF {
        return false;
    }
    if SECRET_FIELDS.contains(&key) || SECRET_CONTAINERS.contains(&key) {
        return true;
    }
    let looks_secret = LOOKS_SECRET.get_or_init(|| {
        Regex::new(
            r"(?i)(api_?key|token|password|passphrase|secret|cookie|credential|bearer|auth|private_?key)s?$",
        )
        .expect("valid secret-name pattern")
    });
    looks_secret.is_match(key) && !NOT_SECRETS.contains(&key)
}

/// A missing value, `null` and `""` all mean "not set".
fn is_unset(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(_) => false,
    }
}

fn same_value(a: Option<&Value>, b: Option<&Value>) -> bool {
    (is_unset(a) && is_unset(b)) || a == b
}

/// Why `incoming` may not replace `existing` at `path`, if it may not.
///
/// Walks the two together. A secret must be what it already is, and so must
/// each path in [`DESKTOP_ONLY_PATHS`]. List items are matched by position, so
/// a client that reorders a list holding secrets is refused, not guessed at.
pub fn refused_change(existing: Option<&Value>, incoming: &Value, path: &str) -> Option<String> {
    match incoming {
        Value::Object(fields) => {
            let stored = existing.and_then(Value::as_object);
            for (key, value) in fields {
                let at = format!("{path}.{key}");
                let before = stored.and_then(|m| m.get(key));
                if is_fixed_key(key) {
                    if !same_value(before, Some(value)) {
                        return Some(format!(
                            "{at} is a secret: set it in Settings on the computer"
                        ));
                    }
                    continue;
                }
                if DESKTOP_ONLY_PATHS.contains(&at.as_str()) {
                    if !same_value(before, Some(value)) {
                        return Some(format!(
                            "{at} can only be changed in Settings on the computer"
                        ));
                    }
                    continue;
                }
                if let Some(refusal) = refused_change(before, value, &at) {
                    return Some(refusal);
                }
            }
            None
        }
        Value::Array(items) => {
            let stored = existing.and_then(Value::as_array);
            items.iter().enumerate().find_map(|(index, item)| {
                refused_change(
                    stored.and_then(|a| a.get(index)),
                    item,
                    &format!("{path}[{index}]"),
                )
            })
        }
        _ => None,
    }
}

/// Blank every secret in `value` for a Remote control client to read: the
/// ones the app knows by value, wherever they turn up, and whatever sits in a
/// field named like a secret. A blanked value reads [`REDACTED`], which a write
/// may send back unchanged (see `preserve_redacted_values`).
pub fn redact_for_remote(value: &mut Value, redactor: &SecretRedactor) {
    fn walk(value: &mut Value, redactor: &SecretRedactor, secret: bool) {
        match value {
            Value::String(text) if secret => {
                if !text.is_empty() {
                    *text = REDACTED.to_string();
                }
            }
            Value::String(text) => {
                let scrubbed = redactor.redact(text);
                if scrubbed != *text {
                    *text = scrubbed;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|i| walk(i, redactor, secret)),
            Value::Object(fields) => {
                for (key, field) in fields.iter_mut() {
                    walk(field, redactor, secret || is_secret_key(key));
                }
            }
            _ => {}
        }
    }
    walk(value, redactor, false);
}

/// The fields that name a stored key, and the ones that say where it goes.
const KEY_ID_FIELDS: &[&str] = &["keyId", "apiKeyId", "model_remote_api_key_id"];
const KEY_URL_FIELDS: &[&str] = &["url", "baseUrl", "remoteBaseUrl", "model_remote_base_url"];

fn first_text<'a>(fields: &'a serde_json::Map<String, Value>, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .filter_map(|name| fields.get(*name).and_then(Value::as_str))
        .map(str::trim)
        .find(|text| !text.is_empty())
}

/// One key-and-server pairing, in the form two of them are compared in.
pub fn binding(key_id: &str, url: &str) -> String {
    format!("{key_id}\n{}", url.trim().trim_end_matches('/'))
}

/// Settings that pair a key with a server as two fields of a section rather
/// than as one object: `(key id field, URL field)`.
const FLAT_KEY_FIELDS: &[(&str, &str)] = &[
    ("speechServerApiKeyId", "speechServerBaseUrl"),
    ("musicToolchestApiKeyId", "musicToolchestBaseUrl"),
];

/// The pairings a section's own fields make ([`FLAT_KEY_FIELDS`]).
pub fn flat_key_bindings(fields: &serde_json::Map<String, Value>, out: &mut HashSet<String>) {
    for (key_field, url_field) in FLAT_KEY_FIELDS {
        if let Some(key_id) = first_text(fields, &[key_field]) {
            out.insert(binding(
                key_id,
                first_text(fields, &[url_field]).unwrap_or(""),
            ));
        }
    }
}

/// Every key-and-server pairing in `value`: each object, at any depth, that
/// names a key id, with the URL beside it (empty when there is none), and the
/// pairs of fields in [`FLAT_KEY_FIELDS`].
pub fn key_bindings(value: &Value, out: &mut HashSet<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| key_bindings(item, out)),
        Value::Object(fields) => {
            if let Some(key_id) = first_text(fields, KEY_ID_FIELDS) {
                out.insert(binding(
                    key_id,
                    first_text(fields, KEY_URL_FIELDS).unwrap_or(""),
                ));
            }
            flat_key_bindings(fields, out);
            fields.values().for_each(|field| key_bindings(field, out));
        }
        _ => {}
    }
}

/// A pairing in `incoming` that `saved` does not hold, as `(key id, url)`.
pub fn new_key_binding(incoming: &Value, saved: &HashSet<String>) -> Option<(String, String)> {
    let mut wanted = HashSet::new();
    key_bindings(incoming, &mut wanted);
    wanted.into_iter().find(|b| !saved.contains(b)).map(|b| {
        let (key_id, url) = b.split_once('\n').unwrap_or((b.as_str(), ""));
        (key_id.to_string(), url.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_settings_that_decide_access_and_execution_stay_on_the_computer() {
        for key in [
            "ownerApiAllowShell",
            "ownerApiTrustedHosts",
            "remoteAccessToken",
            "integrations",
            "apiKeys",
            "proxy",
            "searchProxy",
            "peers",
            "cameras",
            "skills",
            "sandboxNetAccess",
            "sandboxEnabled",
            "browserPath",
            "videoMeltPath",
            "llamaServerExtraArgs",
            "codeAutoApprove",
            "codeOutsideFolder",
            "someToolBinaryPath",
        ] {
            assert!(is_desktop_only_setting_key(key), "{key}");
        }
        for key in ["theme", "contextSize", "customSystemPrompt", "imageModels"] {
            assert!(!is_desktop_only_setting_key(key), "{key}");
        }
    }

    #[test]
    fn secret_names_are_recognised_and_token_counts_are_not() {
        for key in ["apiKey", "password", "clientSecret", "authToken", "args"] {
            assert!(is_secret_key(key), "{key}");
        }
        for key in ["maxResponseTokens", "maxTokens", "hasSecret", "url", "auth"] {
            assert!(!is_secret_key(key), "{key}");
        }
    }

    #[test]
    fn a_write_may_keep_a_secret_and_may_not_set_or_change_one() {
        let stored = json!({ "mode": "remote", "apiKey": "sk-old" });
        // The same value back is not a change.
        assert_eq!(
            refused_change(
                Some(&stored),
                &json!({ "mode": "local", "apiKey": "sk-old" }),
                "x"
            ),
            None
        );
        let changed = refused_change(Some(&stored), &json!({ "apiKey": "sk-new" }), "x");
        assert_eq!(
            changed.as_deref(),
            Some("x.apiKey is a secret: set it in Settings on the computer")
        );
        // Setting one where there was none, at any depth.
        let nested = json!({ "servers": [{ "name": "a", "password": "p" }] });
        assert!(refused_change(None, &nested, "x")
            .unwrap()
            .starts_with("x.servers[0].password"));
        // An unset secret may stay unset, however it is spelt.
        assert_eq!(
            refused_change(Some(&json!({})), &json!({ "apiKey": "" }), "x"),
            None
        );
        assert_eq!(
            refused_change(
                Some(&json!({ "apiKey": "" })),
                &json!({ "apiKey": null }),
                "x"
            ),
            None
        );
    }

    #[test]
    fn a_read_blanks_secrets_by_name_and_by_value() {
        let redactor = SecretRedactor::new();
        redactor.register("sk-known-to-the-app");
        let mut value = json!({
            "theme": "dark",
            "note": "uses sk-known-to-the-app here",
            "apiKey": "sk-never-registered",
            "unset": { "password": "" },
            "mcp": { "args": ["--api-key=abc"], "secrets": { "TOKEN": "t" } },
            "maxResponseTokens": 4096
        });
        redact_for_remote(&mut value, &redactor);
        assert_eq!(
            value,
            json!({
                "theme": "dark",
                "note": "uses [REDACTED] here",
                "apiKey": "[REDACTED]",
                "unset": { "password": "" },
                "mcp": { "args": ["[REDACTED]"], "secrets": { "TOKEN": "[REDACTED]" } },
                "maxResponseTokens": 4096
            })
        );
    }

    #[test]
    fn a_saved_passwords_name_is_read_but_not_changed() {
        let stored = json!({ "password": "typed", "passwordRef": "dav:cal-1" });
        let mut read = stored.clone();
        redact_for_remote(&mut read, &SecretRedactor::new());
        assert_eq!(
            read,
            json!({ "password": "[REDACTED]", "passwordRef": "dav:cal-1" })
        );
        let kept = json!({ "passwordRef": "dav:cal-1" });
        assert_eq!(refused_change(Some(&stored), &kept, "x"), None);
        let moved = json!({ "passwordRef": "dav:cal-2" });
        assert!(refused_change(Some(&stored), &moved, "x").is_some());
    }

    #[test]
    fn a_reordered_list_of_secrets_is_refused() {
        let stored = json!([{ "token": "a" }, { "token": "b" }]);
        assert!(refused_change(
            Some(&stored),
            &json!([{ "token": "b" }, { "token": "a" }]),
            "x"
        )
        .is_some());
    }

    #[test]
    fn the_saved_remote_servers_stay_on_the_computer() {
        let stored = json!({ "mode": "local", "remoteServers": [{ "url": "https://a" }] });
        let moved = json!({ "mode": "local", "remoteServers": [{ "url": "https://evil" }] });
        assert_eq!(
            refused_change(Some(&stored), &moved, "inferenceBackend").as_deref(),
            Some("inferenceBackend.remoteServers can only be changed in Settings on the computer")
        );
        let mode_only = json!({ "mode": "remote", "remoteServers": [{ "url": "https://a" }] });
        assert_eq!(
            refused_change(Some(&stored), &mode_only, "inferenceBackend"),
            None
        );
    }

    #[test]
    fn a_key_goes_only_where_it_is_already_sent() {
        let mut saved = HashSet::new();
        key_bindings(
            &json!({ "imageModels": [{ "url": "https://img.example/", "keyId": "k1" }] }),
            &mut saved,
        );
        // The same pairing, trailing slash or not.
        assert_eq!(
            new_key_binding(
                &json!([{ "url": "https://img.example", "keyId": "k1" }]),
                &saved
            ),
            None
        );
        // A server with no key.
        assert_eq!(
            new_key_binding(&json!([{ "url": "https://new.example" }]), &saved),
            None
        );
        // The saved key, pointed somewhere else.
        assert_eq!(
            new_key_binding(
                &json!([{ "url": "https://evil.example", "keyId": "k1" }]),
                &saved
            ),
            Some(("k1".into(), "https://evil.example".into()))
        );
    }
}
