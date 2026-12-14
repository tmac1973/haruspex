//! The loopback half of a desktop OAuth sign-in.
//!
//! The browser is sent to a provider's consent page with a redirect to
//! `http://127.0.0.1:<port>`, a port bound here first, and comes back to it
//! with `?code=…&state=…`. RFC 8252 describes the pattern. Google calendars
//! (`dav/google.rs`) and remote MCP servers (`mcp/oauth.rs`) both use it.
//!
//! Always `127.0.0.1`, never `localhost`: of the MCP servers tested for #1452,
//! four in five refused a `localhost` redirect when the registration named
//! `127.0.0.1`, and a name can resolve to `::1` where nothing listens.

use std::collections::HashMap;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A listener on a free loopback port, and that port. `what` names the
/// provider in the error.
pub async fn bind(what: &str) -> Result<(TcpListener, u16), String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Could not listen for {what}'s answer: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Could not listen for {what}'s answer: {e}"))?
        .port();
    Ok((listener, port))
}

/// What the browser brought back.
#[derive(Debug, PartialEq, Eq)]
pub enum Redirect {
    /// The provider's answer, every query parameter in it.
    Answer(HashMap<String, String>),
    /// The user said no at the consent page.
    Denied,
    /// The provider sent an error code instead of an answer.
    Failed(String),
}

/// Wait for the browser to come back to `path` (`/` or `/callback`).
///
/// With `state`, only a redirect carrying it ends the wait. Without it, as
/// for an MCP sign-in where rmcp checks the state itself, any redirect to
/// `path` with a `code` or an `error` does. Anything else that reaches the
/// port, a favicon request or a stray probe, is answered and ignored, so it
/// cannot end the sign-in.
pub async fn receive(
    listener: &TcpListener,
    path: &str,
    state: Option<&str>,
    what: &str,
) -> Result<Redirect, String> {
    loop {
        let (mut socket, _) = listener
            .accept()
            .await
            .map_err(|e| format!("Lost {what}'s answer: {e}"))?;
        let mut buf = vec![0u8; 8192];
        let n = socket.read(&mut buf).await.unwrap_or(0);
        let request = String::from_utf8_lossy(&buf[..n]);
        let target = request
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("/");
        let outcome = parse(target, path, state);
        let page = match &outcome {
            Some(Redirect::Answer(_)) => {
                "Signed in. You can close this tab and go back to Haruspex."
            }
            Some(_) => "Sign-in did not finish. You can close this tab and try again in Haruspex.",
            None => "",
        };
        let body = self::page(page);
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(reply.as_bytes()).await;
        if let Some(outcome) = outcome {
            return Ok(outcome);
        }
    }
}

/// The small page a redirect lands on, saying how the sign-in went.
pub fn page(text: &str) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><title>Haruspex</title>\
         <p style=\"font:16px system-ui;margin:3em\">{text}</p>"
    )
}

/// The redirect in a request target, `None` when it is not the redirect.
pub fn parse(target: &str, path: &str, state: Option<&str>) -> Option<Redirect> {
    let url = url::Url::parse(&format!("http://127.0.0.1{target}")).ok()?;
    if url.path() != path {
        return None;
    }
    let params: HashMap<String, String> = url.query_pairs().into_owned().collect();
    if let Some(state) = state {
        if params.get("state").map(String::as_str) != Some(state) {
            return None;
        }
    }
    if let Some(error) = params.get("error") {
        return Some(if error == "access_denied" {
            Redirect::Denied
        } else {
            Redirect::Failed(error.clone())
        });
    }
    params
        .contains_key("code")
        .then_some(Redirect::Answer(params))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(redirect: Option<Redirect>) -> Option<String> {
        match redirect {
            Some(Redirect::Answer(params)) => params.get("code").cloned(),
            _ => None,
        }
    }

    #[test]
    fn only_the_redirect_with_our_state_ends_the_wait() {
        assert_eq!(parse("/favicon.ico", "/", Some("st")), None);
        assert_eq!(parse("/?code=abc&state=other", "/", Some("st")), None);
        assert_eq!(
            code(parse("/?code=abc&state=st&scope=x", "/", Some("st"))),
            Some("abc".into())
        );
        assert_eq!(
            parse("/?error=access_denied&state=st", "/", Some("st")),
            Some(Redirect::Denied)
        );
        assert_eq!(
            parse("/?error=server_error&state=st", "/", Some("st")),
            Some(Redirect::Failed("server_error".into()))
        );
    }

    #[test]
    fn without_a_state_any_answer_on_the_path_ends_the_wait() {
        assert_eq!(parse("/favicon.ico", "/callback", None), None);
        assert_eq!(parse("/callback", "/callback", None), None);
        assert_eq!(parse("/?code=abc", "/callback", None), None);
        let Some(Redirect::Answer(params)) = parse("/callback?code=abc&state=x", "/callback", None)
        else {
            panic!("expected an answer");
        };
        assert_eq!(params["code"], "abc");
        assert_eq!(params["state"], "x");
    }

    #[tokio::test]
    async fn a_stray_request_is_answered_and_the_real_one_returned() {
        let (listener, port) = bind("Test").await.unwrap();
        let wait = tokio::spawn(async move { receive(&listener, "/callback", None, "Test").await });
        let client = reqwest::Client::new();
        let stray = client
            .get(format!("http://127.0.0.1:{port}/favicon.ico"))
            .send()
            .await
            .unwrap();
        assert!(stray.status().is_success());
        let page = client
            .get(format!("http://127.0.0.1:{port}/callback?code=c1&state=s1"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(page.contains("Signed in"), "{page}");
        let Redirect::Answer(params) = wait.await.unwrap().unwrap() else {
            panic!("expected an answer");
        };
        assert_eq!(params["code"], "c1");
    }
}
