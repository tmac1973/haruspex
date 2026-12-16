//! Small string helpers shared across modules.

/// Truncate `s` to at most `max_bytes` bytes without splitting a UTF-8
/// code point. Slicing `&s[..max_bytes]` directly panics when a
/// multi-byte character straddles the cut — and most truncation sites
/// here cut model- or document-derived text where emoji/CJK are routine.
pub fn truncate_at_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Cap on text extracted from a document (PDF / xlsx) before it's handed
/// to the model, so one huge extraction can't blow up the context window.
pub const MAX_EXTRACTED_TEXT_CHARS: usize = 500_000;

/// If `s` exceeds `max_bytes` bytes, return a truncated copy (cut on a
/// char boundary via [`truncate_at_char_boundary`]) with a trailing note
/// stating the original size; otherwise return `None` so the caller can
/// keep its existing allocation.
pub fn truncate_with_note(s: &str, max_bytes: usize) -> Option<String> {
    if s.len() <= max_bytes {
        return None;
    }
    Some(format!(
        "{}\n\n[... truncated: {} characters total, showing first {}]",
        truncate_at_char_boundary(s, max_bytes),
        s.len(),
        max_bytes
    ))
}

/// If `s` has more than `max_chars` characters, keep the first `max_chars` and
/// append `marker`; otherwise return `s` unchanged. Truncates in place (reusing
/// the allocation) and stops scanning once past the cut, so a huge string isn't
/// fully walked or re-collected to keep a small prefix. Cuts on a `char`
/// boundary so multibyte text is never split mid-codepoint.
pub fn truncate_chars(mut s: String, max_chars: usize, marker: &str) -> String {
    // `nth(max_chars)` is the byte offset of the first char beyond the cap, and
    // is `None` (no truncation) when `s` has `<= max_chars` chars.
    if let Some((idx, _)) = s.char_indices().nth(max_chars) {
        s.truncate(idx);
        s.push_str(marker);
    }
    s
}

/// What a hand-written `Debug` prints in place of a secret: whether one is
/// set, never what it is.
pub fn redacted(secret: &str) -> &'static str {
    if secret.is_empty() {
        "<empty>"
    } else {
        "<redacted>"
    }
}

/// The part of a URL that is safe to log: scheme and host, nothing else.
/// Paths and query strings carry search terms, signed tokens and personal
/// data, and the app log goes into the feedback bundle users attach to public
/// issues.
pub fn url_for_log(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(u) => match u.host_str() {
            Some(host) => format!("{}://{host}", u.scheme()),
            None => format!("{}:", u.scheme()),
        },
        Err(_) => "<unparsable url>".to_string(),
    }
}

/// What replaces a secret in text that leaves a process: an error shown in
/// Settings, a line in the app log (which goes into the diagnostics bundle).
pub const REDACTED: &str = "[redacted]";

/// Words that mark the value after them as a credential: `password=…`,
/// `"api_key": "…"`, `Authorization: …`.
const SECRET_KEY_WORDS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "apikey",
    "api_key",
    "api-key",
    "authorization",
    "auth",
    "credential",
    "cookie",
];

/// Prefixes of credentials that look like nothing else: GitHub, OpenAI and
/// Anthropic, Slack, GitLab, AWS, Hugging Face, Google.
const TOKEN_PREFIXES: &[&str] = &[
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "sk-",
    "sk_live_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxs-",
    "glpat-",
    "AKIA",
    "hf_",
    "ya29.",
    // Haruspex's own remote-control device tokens (`owner::clients`).
    "hsx_",
];

/// `text` with anything that looks like a credential replaced by [`REDACTED`]:
/// each of `known` (values we handed the program, at least 6 characters),
/// URL userinfo (`https://user:pass@host`), the value after `Bearer` or after
/// a key named like a secret (`token=…`, `"password": "…"`), and words with a
/// well-known token prefix. For third-party output — an MCP server's stderr —
/// that ends up in an error or the log. Best effort: it catches the shapes
/// credentials usually take, not every possible one.
pub fn redact_secrets(text: &str, known: &[String]) -> String {
    let mut out = text.to_string();
    for k in known.iter().filter(|k| k.chars().count() >= 6) {
        out = out.replace(k.as_str(), REDACTED);
    }
    out = redact_userinfo(&out);
    let mut result = String::with_capacity(out.len());
    let mut redact_next = false;
    for piece in out.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end_matches(char::is_whitespace);
        let space = &piece[word.len()..];
        if word.is_empty() {
            result.push_str(piece);
            continue;
        }
        let (redacted, then_next) = redact_word(word, redact_next);
        redact_next = then_next;
        result.push_str(&redacted);
        result.push_str(space);
    }
    result
}

/// One whitespace-separated word, and whether the word after it is a value
/// to redact (`Bearer`, `password:`, `"token":`).
fn redact_word(word: &str, is_value: bool) -> (String, bool) {
    let bare = word.trim_matches(|c: char| "\"'`,;()[]{}<>".contains(c));
    // The scheme word stays and hands the redaction on: `Authorization:
    // Bearer <token>` and plain `Bearer <token>` both end on the token.
    if bare.eq_ignore_ascii_case("bearer") || bare.eq_ignore_ascii_case("basic") {
        return (word.to_string(), true);
    }
    if is_value && !bare.is_empty() {
        return (word.replacen(bare, REDACTED, 1), false);
    }
    if TOKEN_PREFIXES.iter().any(|p| bare.starts_with(p)) && bare.len() >= 16 {
        return (word.replacen(bare, REDACTED, 1), false);
    }
    redact_pairs(word)
}

/// Characters that end one `key:value` pair in a word and start the next:
/// compact JSON (`{"a":1,"b":2}`) and query strings (`?a=1&b=2`).
const PAIR_DELIMS: &[char] = &[',', '{', '}', '[', ']', '?', '&', ';', '(', ')'];

/// `word` with the value of every `key=value` / `key:value` pair whose key
/// names a secret redacted, and whether the next word is a value to redact
/// (`key=` / `key:` at the end of the word). Every pair, not only the last:
/// a compact JSON line is one word, and a secret before its last field used
/// to go through.
fn redact_pairs(word: &str) -> (String, bool) {
    let mut out = String::with_capacity(word.len());
    let mut redact_next = false;
    let mut rest = word;
    while !rest.is_empty() {
        let end = rest.find(PAIR_DELIMS).unwrap_or(rest.len());
        let (segment, tail) = rest.split_at(end);
        let (redacted, then_next) = redact_pair(segment);
        out.push_str(&redacted);
        if then_next && tail.chars().all(|c| PAIR_DELIMS.contains(&c)) {
            redact_next = true;
        }
        let delims = tail.len() - tail.trim_start_matches(PAIR_DELIMS).len();
        out.push_str(&tail[..delims]);
        rest = &tail[delims..];
    }
    (out, redact_next)
}

/// One `key=value` / `key:value` pair, split at its first `=` or `:`.
fn redact_pair(segment: &str) -> (String, bool) {
    let Some(i) = segment.find(['=', ':']) else {
        return (segment.to_string(), false);
    };
    let (key, value) = (&segment[..i], &segment[i + 1..]);
    if !names_a_secret(key) {
        return (segment.to_string(), false);
    }
    let bare = value.trim_matches(|c: char| "\"'`<>".contains(c));
    if bare.is_empty() {
        return (segment.to_string(), true);
    }
    // A URL (`auth_url:https://…`; its userinfo is redacted separately) or a
    // count (`"max_tokens":4096`, `"cached_tokens":96768`) is not a secret.
    if bare.contains("//") || is_token_count(key, bare) {
        return (segment.to_string(), false);
    }
    let value = value.replacen(bare, REDACTED, 1);
    (format!("{}{value}", &segment[..=i]), false)
}

/// A number under a key that counts tokens (`prompt_tokens`, `max_tokens`).
fn is_token_count(key: &str, value: &str) -> bool {
    let key = key
        .trim_matches(|c: char| "\"'`".contains(c))
        .to_ascii_lowercase();
    key.ends_with("tokens") && value.chars().all(|c| c.is_ascii_digit())
}

fn names_a_secret(key: &str) -> bool {
    let key = key
        .trim_matches(|c: char| "\"'`".contains(c))
        .to_ascii_lowercase();
    // The last segment: `https://x/mcp?api_key`, `env.GITHUB_TOKEN`.
    let tail = key
        .rsplit(['?', '&', '.', '/', '"', '\''])
        .next()
        .unwrap_or(&key);
    SECRET_KEY_WORDS.iter().any(|w| tail.contains(w))
}

/// A message from someone else's server (Google's `error_description`, an
/// API's `error.message`) made fit to show in an error: control characters
/// and runs of whitespace become single spaces, anything that looks like a
/// credential is redacted, and it is cut to `max_chars`.
pub fn upstream_message(text: &str, max_chars: usize) -> String {
    let flat = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    truncate_chars(redact_secrets(&flat, &[]), max_chars, "…")
}

/// `text` with each URL's query and fragment dropped: they carry signed
/// links and tokens under any name, which no list of shapes can know.
pub fn strip_url_queries(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end_matches(char::is_whitespace);
        out.push_str(&url_without_query(word));
        out.push_str(&piece[word.len()..]);
    }
    out
}

/// One word, its URL's `?…` or `#…` dropped up to where the URL ends (a
/// closing quote, backtick, bracket or comma, or the backslash of an escaped
/// quote in a JSON string). Anything that isn't a URL comes back as it was.
pub fn url_without_query(word: &str) -> String {
    let Some(start) = word.find("://") else {
        return word.to_string();
    };
    let end = word[start..]
        .find(['"', '\'', '`', '\\', ')', ']', '>', ','])
        .map_or(word.len(), |i| start + i);
    match word[start..end].find(['?', '#']) {
        Some(q) => format!("{}{}", &word[..start + q], &word[end..]),
        None => word.to_string(),
    }
}

/// `scheme://user:pass@host` → `scheme://[redacted]@host`.
fn redact_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        out.push_str(&rest[..i + 3]);
        rest = &rest[i + 3..];
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '/' || c == '"' || c == '\'')
            .unwrap_or(rest.len());
        if let Some(at) = rest[..end].rfind('@') {
            if rest[..at].contains(':') {
                out.push_str(REDACTED);
                rest = &rest[at..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Escape `&`, `<`, `>`, `"` and `'` for XML or HTML, in element text or a
/// quoted attribute. Every writer of XML and HTML here goes through this.
pub fn escape_xml(s: &str) -> String {
    quick_xml::escape::escape(s).into_owned()
}

/// `text` single-quoted for a POSIX shell: safe to splice into a command
/// line or a sourced script, whatever it holds.
pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `s` lowercased, with each run of anything but `a-z` and `0-9` made one
/// `sep`, and none at either end. The result is ASCII.
pub fn slug(s: &str, sep: char) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push(sep);
            in_run = true;
        }
    }
    out.trim_matches(sep).to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn shell_quote_survives_quotes_and_empty_strings() {
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("plain"), "'plain'");
        assert_eq!(shell_quote("echo 'hi'"), r"'echo '\''hi'\'''");
        assert_eq!(shell_quote("'"), r"''\'''");
        assert_eq!(shell_quote(r#"$HOME `x` "\ ;|&"#), r#"'$HOME `x` "\ ;|&'"#);
        assert_eq!(shell_quote("a\nb"), "'a\nb'");
    }

    #[test]
    fn slug_joins_runs_with_the_separator() {
        assert_eq!(slug("Iron Sword (rusty)", '_'), "iron_sword_rusty");
        assert_eq!(slug("  Phase 2: Set up -- CI!  ", '-'), "phase-2-set-up-ci");
        assert_eq!(slug("Café au lait", '-'), "caf-au-lait");
        assert_eq!(slug("!!!", '_'), "");
        assert_eq!(slug("", '-'), "");
        assert_eq!(slug("a_b-c", '_'), "a_b_c");
    }

    #[test]
    fn url_for_log_keeps_only_scheme_and_host() {
        assert_eq!(
            url_for_log("https://user:pw@example.com:8443/a/b?token=x#frag"),
            "https://example.com"
        );
        assert_eq!(url_for_log("javascript:alert(1)"), "javascript:");
        assert_eq!(url_for_log("not a url"), "<unparsable url>");
    }

    use super::*;

    #[test]
    fn strip_url_queries_keeps_the_url_and_what_follows_it() {
        assert_eq!(
            strip_url_queries("see https://a.io/x?token=1#frag, then"),
            "see https://a.io/x, then"
        );
        assert_eq!(strip_url_queries("no url ?here"), "no url ?here");
        assert_eq!(strip_url_queries("[https://a.io/y]"), "[https://a.io/y]");
        // A URL inside escaped JSON or Markdown code keeps what closes it.
        assert_eq!(
            strip_url_queries(r#"{\"url\":\"http://h:3000/v1?k=1\"}"#),
            r#"{\"url\":\"http://h:3000/v1\"}"#
        );
        assert_eq!(strip_url_queries("`http://h/x?k=1`."), "`http://h/x`.");
    }

    #[test]
    fn shorter_input_is_untouched() {
        assert_eq!(truncate_at_char_boundary("abc", 10), "abc");
        assert_eq!(truncate_at_char_boundary("abc", 3), "abc");
    }

    #[test]
    fn ascii_cuts_exactly() {
        assert_eq!(truncate_at_char_boundary("abcdef", 4), "abcd");
    }

    #[test]
    fn backs_off_mid_codepoint() {
        // 'é' is 2 bytes; cutting at byte 1 must back off to 0
        assert_eq!(truncate_at_char_boundary("é", 1), "");
        // "aé" = 3 bytes; cutting at 2 lands mid-'é' → back off to "a"
        assert_eq!(truncate_at_char_boundary("aé", 2), "a");
    }

    #[test]
    fn emoji_boundary_regression() {
        // 4-byte emoji at every offset of the cut
        let s = "ab😀cd";
        for max in 0..=s.len() {
            let out = truncate_at_char_boundary(s, max);
            assert!(out.len() <= max);
            assert!(s.starts_with(out));
        }
    }

    #[test]
    fn empty_input() {
        assert_eq!(truncate_at_char_boundary("", 5), "");
    }

    #[test]
    fn truncate_with_note_passes_short_input_through() {
        assert_eq!(truncate_with_note("abc", 10), None);
        assert_eq!(truncate_with_note("abc", 3), None);
    }

    #[test]
    fn truncate_with_note_appends_size_note() {
        let out = truncate_with_note("abcdef", 4).unwrap();
        assert_eq!(
            out,
            "abcd\n\n[... truncated: 6 characters total, showing first 4]"
        );
    }

    #[test]
    fn truncate_with_note_respects_char_boundaries() {
        // "aé" = 3 bytes; cutting at 2 lands mid-'é' → back off to "a".
        let out = truncate_with_note("aéxx", 2).unwrap();
        assert!(out.starts_with("a\n\n[... truncated:"));
    }

    #[test]
    fn known_values_and_token_shapes_are_redacted() {
        use super::{redact_secrets, REDACTED};
        let known = vec!["s3cr3t-value".to_string(), "abc".to_string()];
        let cases = [
            (
                "auth failed for s3cr3t-value",
                format!("auth failed for {REDACTED}"),
            ),
            // Too short to be worth matching on its own.
            ("abc ok", "abc ok".to_string()),
            (
                "GET https://bob:hunter2@proxy:3128/x",
                format!("GET https://{REDACTED}@proxy:3128/x"),
            ),
            (
                "Authorization: Bearer eyJhbGciOi.x.y",
                format!("Authorization: Bearer {REDACTED}"),
            ),
            ("password=hunter2 next", format!("password={REDACTED} next")),
            (
                r#"{"api_key": "k-123456", "n": 1}"#,
                format!(r#"{{"api_key": "{REDACTED}", "n": 1}}"#),
            ),
            ("token: abcdef", format!("token: {REDACTED}")),
            (
                "GITHUB_TOKEN=ghp_aaaaaaaaaaaaaaaaaaaa",
                format!("GITHUB_TOKEN={REDACTED}"),
            ),
            (
                "bad key ghp_aaaaaaaaaaaaaaaaaaaa here",
                format!("bad key {REDACTED} here"),
            ),
            (
                "https://x/mcp?api_key=zzz9",
                format!("https://x/mcp?api_key={REDACTED}"),
            ),
            // Compact JSON is one word: a secret before its last field.
            (
                r#"{"api_key":"k-123456","n":1}"#,
                format!(r#"{{"api_key":"{REDACTED}","n":1}}"#),
            ),
            (
                r#"{"a":1,"auth":{"password":"hunter2"},"b":2}"#,
                format!(r#"{{"a":1,"auth":{{"password":"{REDACTED}"}},"b":2}}"#),
            ),
            (
                "x?a=1&token=t0k3n&b=2",
                format!("x?a=1&token={REDACTED}&b=2"),
            ),
            // A numeric value under a key that is not a count is still a secret.
            (
                r#"{"token":"12345678"}"#,
                format!(r#"{{"token":"{REDACTED}"}}"#),
            ),
        ];
        for (input, want) in cases {
            assert_eq!(redact_secrets(input, &known), want, "{input}");
        }
    }

    #[test]
    fn ordinary_output_is_left_alone() {
        use super::redact_secrets;
        for line in [
            "Error: ENOENT: no such file or directory, open '/tmp/x.json'",
            "listening on http://127.0.0.1:3000/mcp",
            "  at Object.<anonymous> (/srv/index.js:12:5)",
            "skipping sk-short",
            // Token counts in a usage object are numbers, not credentials.
            r#"{"usage":{"prompt_tokens":10125,"prompt_tokens_details":{"cached_tokens":96768}}}"#,
            r#"{"max_tokens":4096,"stream":true}"#,
            r#"{"auth_url":"https://accounts.example.com/o/oauth2"}"#,
        ] {
            assert_eq!(redact_secrets(line, &[]), line);
        }
    }
}
