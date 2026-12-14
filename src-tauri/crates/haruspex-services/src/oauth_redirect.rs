//! OAuth sign-ins asked for by a browser on another device.
//!
//! The window signs in with a loopback redirect ([`crate::loopback`]): the
//! consent page opens in this computer's browser and comes back to a port
//! bound here. A browser elsewhere, on a phone or on a laptop using
//! haruspex-server, can reach neither. So for it the sign-in hands the
//! consent URL back to that browser, and the provider redirects to
//! [`CALLBACK_PATH`] on the address that browser already uses for Haruspex.
//! The owner API's route for it ([`callback`]) finds the waiting sign-in by
//! its OAuth `state` and hands it the answer.
//!
//! The route needs no session: a provider's redirect is a top-level
//! navigation from its own site. What protects it is the `state`, a random
//! value only this sign-in knows, and PKCE, which keeps a stolen code
//! useless to anyone but the server that holds the verifier.
//!
//! Some clients only accept `http://127.0.0.1` (a client ID metadata
//! document, an app registered with a fixed port). Their redirect lands on
//! a page the browser can't load; the user copies that address back into
//! Haruspex, and [`deliver_url`] takes it from there.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use crate::loopback::{self, Redirect};
use crate::sync_util::LockExt;

/// Where the provider sends the browser back to, on the owner API.
pub const CALLBACK_PATH: &str = "/oauth/callback";

/// How long a sign-in waits for its answer before it's forgotten.
const WAIT_LIMIT: Duration = Duration::from_secs(10 * 60);

struct Waiting {
    answer: oneshot::Sender<Redirect>,
    since: Instant,
}

fn waiting() -> &'static Mutex<HashMap<String, Waiting>> {
    static WAITING: OnceLock<Mutex<HashMap<String, Waiting>>> = OnceLock::new();
    WAITING.get_or_init(Default::default)
}

/// The redirect URI for a browser at `origin` (`https://host:port`, as the
/// page's `location.origin` gives it). Refused unless it is HTTPS, or plain
/// HTTP to this computer (a dev build).
pub fn redirect_uri(origin: &str) -> Result<String, String> {
    let url = url::Url::parse(origin).map_err(|_| format!("Not an address: {origin:?}"))?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    if url.scheme() != "https" && !(url.scheme() == "http" && local) {
        return Err("Sign-in from a browser needs Haruspex's HTTPS address.".into());
    }
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return Err(format!("Not an origin: {origin:?}"));
    }
    Ok(format!(
        "{}{CALLBACK_PATH}",
        url.origin().ascii_serialization()
    ))
}

/// The `state` in a consent URL, the key its answer is matched by.
pub fn state_of(authorization_url: &str) -> Result<String, String> {
    url::Url::parse(authorization_url)
        .ok()
        .and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "state")
                .map(|(_, v)| v.into_owned())
        })
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "The sign-in page's address has no state.".to_string())
}

/// Wait for the answer carrying `state`. Dropping the receiver forgets it.
pub fn expect(state: &str) -> oneshot::Receiver<Redirect> {
    let (tx, rx) = oneshot::channel();
    let mut map = waiting().lock_or_recover();
    map.retain(|_, w| w.since.elapsed() < WAIT_LIMIT && !w.answer.is_closed());
    map.insert(
        state.to_string(),
        Waiting {
            answer: tx,
            since: Instant::now(),
        },
    );
    rx
}

/// Hand a redirect's query parameters to the sign-in waiting on their
/// `state`. False when none is (expired, finished, or never ours).
pub fn deliver(params: HashMap<String, String>) -> bool {
    let Some(state) = params.get("state").cloned() else {
        return false;
    };
    let Some(waiting) = waiting().lock_or_recover().remove(&state) else {
        return false;
    };
    let outcome = classify(params);
    waiting.answer.send(outcome).is_ok()
}

/// [`deliver`] for an address the user copied out of their browser.
pub fn deliver_url(pasted: &str) -> Result<(), String> {
    let url = url::Url::parse(pasted.trim()).map_err(|_| {
        "That isn't the address your browser ended on. Copy the whole address from its address bar."
            .to_string()
    })?;
    let params: HashMap<String, String> = url.query_pairs().into_owned().collect();
    if !params.contains_key("state") {
        return Err(
            "That address has no sign-in answer in it. Copy the address the browser ended on \
             after you allowed access."
                .into(),
        );
    }
    if deliver(params) {
        Ok(())
    } else {
        Err("That sign-in has finished or expired. Start it again.".into())
    }
}

fn classify(params: HashMap<String, String>) -> Redirect {
    if let Some(error) = params.get("error") {
        if error == "access_denied" {
            Redirect::Denied
        } else {
            Redirect::Failed(error.clone())
        }
    } else if params.contains_key("code") {
        Redirect::Answer(params)
    } else {
        Redirect::Failed("no code in the answer".into())
    }
}

/// The page the provider redirects to: hand the answer over and say so.
pub async fn callback(
    axum::extract::Query(params): axum::extract::Query<HashMap<String, String>>,
) -> axum::response::Html<String> {
    let answered = params.contains_key("code") && !params.contains_key("error");
    let text = match (deliver(params), answered) {
        // Haruspex still trades the code; Settings says how that went.
        (true, true) => "Haruspex has the answer. You can close this tab and go back to Haruspex.",
        (true, false) => {
            "Sign-in did not finish. You can close this tab and try again in Haruspex."
        }
        (false, _) => "This sign-in has finished or expired. Start it again in Haruspex.",
    };
    axum::response::Html(loopback::page(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn the_redirect_is_the_browsers_own_https_address() {
        assert_eq!(
            redirect_uri("https://192.168.1.5:8788").unwrap(),
            "https://192.168.1.5:8788/oauth/callback"
        );
        assert_eq!(
            redirect_uri("https://haruspex.home.arpa").unwrap(),
            "https://haruspex.home.arpa/oauth/callback"
        );
        assert!(redirect_uri("http://127.0.0.1:1430").is_ok(), "a dev build");
        assert!(redirect_uri("http://192.168.1.5:8788").is_err());
        assert!(redirect_uri("https://h/x").is_err());
        assert!(redirect_uri("javascript:alert(1)").is_err());
    }

    #[tokio::test]
    async fn an_answer_reaches_the_sign_in_waiting_on_its_state_once() {
        let rx = expect("st-1");
        let other = expect("st-2");
        assert!(!deliver(params(&[("code", "c"), ("state", "nope")])));
        assert!(deliver(params(&[("code", "c"), ("state", "st-1")])));
        match rx.await.unwrap() {
            Redirect::Answer(p) => assert_eq!(p.get("code").unwrap(), "c"),
            other => panic!("{other:?}"),
        }
        assert!(
            !deliver(params(&[("code", "c"), ("state", "st-1")])),
            "only once"
        );
        drop(other);
    }

    #[tokio::test]
    async fn a_pasted_address_is_delivered_and_a_refusal_is_told_apart() {
        let rx = expect("st-paste");
        deliver_url("http://127.0.0.1/callback?code=abc&state=st-paste").unwrap();
        assert!(matches!(rx.await.unwrap(), Redirect::Answer(_)));
        let rx = expect("st-no");
        deliver_url("http://127.0.0.1/callback?error=access_denied&state=st-no").unwrap();
        assert_eq!(rx.await.unwrap(), Redirect::Denied);
        assert!(deliver_url("not a url").is_err());
        assert!(deliver_url("http://127.0.0.1/callback?code=x").is_err());
        assert!(deliver_url("http://127.0.0.1/callback?code=x&state=gone").is_err());
    }

    #[test]
    fn the_state_comes_from_the_consent_address() {
        assert_eq!(
            state_of("https://auth.example/authorize?client_id=a&state=xyz&code_challenge=c")
                .unwrap(),
            "xyz"
        );
        assert!(state_of("https://auth.example/authorize?client_id=a").is_err());
    }
}
