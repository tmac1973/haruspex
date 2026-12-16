//! Checks that the downloads a catalogue declares still match what Hugging
//! Face serves, for the tests of each crate that declares some. The
//! `Model registry drift` workflow runs them nightly.

/// Fails unless `url` names a 40-hex commit after `resolve/`. A download on
/// `main` breaks a shipped release when upstream re-uploads a file under the
/// same name, because the hash built into the release goes stale (#1649).
pub fn assert_pins_a_revision(url: &str) {
    let rev = url
        .split("/resolve/")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default();
    assert!(
        rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()),
        "{url} must name a commit sha after resolve/, not {rev:?}"
    );
}

/// For each `(url, size, sha256)`, whether Hugging Face still serves that
/// file at that size and hash: one line per mismatch, empty when all match.
/// It stops at the redirect, whose `x-linked-size` and `x-linked-etag` (the
/// LFS oid, which is the file's sha256) describe the file without fetching
/// it. The same check as `haruspex-core`'s catalog test, for the downloads
/// this crate declares; the `Model registry drift` workflow runs both.
pub async fn hf_drift(targets: &[(&str, u64, &str)]) -> Vec<String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let mut checked = std::collections::HashSet::new();
    let mut failures = Vec::new();
    for &(url, expected_size, expected_sha) in targets {
        if !checked.insert(url) {
            continue;
        }
        let resp = match client.head(url).send().await {
            Ok(r) => r,
            Err(e) => {
                failures.push(format!("{url}: request failed: {e}"));
                continue;
            }
        };
        if !(resp.status().is_success() || resp.status().is_redirection()) {
            failures.push(format!("{url}: HTTP {}", resp.status()));
            continue;
        }
        if let Some(to) = renamed_to(&resp) {
            failures.push(format!("{url}: moved to {to}; re-point the entry"));
            continue;
        }
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.trim_matches('"').to_string())
        };
        let size = header("x-linked-size")
            .or_else(|| header("content-length"))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        if size != expected_size {
            failures.push(format!("{url}: declared {expected_size}, upstream {size}"));
        }
        let sha = header("x-linked-etag").unwrap_or_default();
        if sha != expected_sha {
            failures.push(format!(
                "{url}: declared sha256 {expected_sha}, upstream {sha}"
            ));
        }
    }
    failures
}

/// Where Hugging Face sends a download whose repo was renamed: a redirect to
/// a path on huggingface.co itself, not the CDN. Its headers describe the
/// redirect page, not the file, so reading a size from them reports a
/// 160-byte file (#1692).
fn renamed_to(resp: &reqwest::Response) -> Option<String> {
    if !resp.status().is_redirection() {
        return None;
    }
    let loc = resp.headers().get("location")?.to_str().ok()?;
    loc.strip_prefix('/')
        .map(|path| format!("https://huggingface.co/{path}"))
}
