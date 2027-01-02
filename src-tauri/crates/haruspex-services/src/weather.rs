//! Home's Weather card: forecasts and places from Open-Meteo, and nothing
//! else. A browser sends the address, so it is held to Open-Meteo's two
//! hosts: a general fetch would let anyone signed in read through the server.

use crate::proxy::{build_fetch_client, with_cause, ProxyConfig};

const HOSTS: [&str; 2] = ["api.open-meteo.com", "geocoding-api.open-meteo.com"];
/// Far more than two days' forecast or five places.
const MAX_BYTES: usize = 256 * 1024;

/// `url` when it is one of Open-Meteo's.
fn checked(url: &str) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("Not an address: {e}"))?;
    let theirs = parsed.scheme() == "https"
        && parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.host_str().is_some_and(|h| HOSTS.contains(&h));
    match theirs {
        true => Ok(parsed),
        false => Err("Weather comes from Open-Meteo only.".into()),
    }
}

/// What Open-Meteo sends for `url`, asked through `proxy`.
pub async fn fetch(url: &str, proxy: Option<&ProxyConfig>) -> Result<String, String> {
    let url = checked(url)?;
    let failed = |e: reqwest::Error| format!("Open-Meteo didn't answer: {}", with_cause(&e));
    let mut reply = build_fetch_client(proxy)?
        .get(url)
        .send()
        .await
        .map_err(failed)?;
    if !reply.status().is_success() {
        return Err(format!("Open-Meteo answered {}.", reply.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(failed)? {
        if body.len() + chunk.len() > MAX_BYTES {
            return Err("Open-Meteo sent too much.".into());
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).map_err(|_| "Open-Meteo sent something that is not text.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_open_meteo_is_asked() {
        for url in [
            "https://api.open-meteo.com/v1/forecast?latitude=1&longitude=2",
            "https://geocoding-api.open-meteo.com/v1/search?name=Halifax",
        ] {
            assert!(checked(url).is_ok(), "{url}");
        }
        for url in [
            "http://api.open-meteo.com/v1/forecast",
            "https://api.open-meteo.com:8443/",
            "https://api.open-meteo.com.example.com/",
            "https://api.open-meteo.com@127.0.0.1/",
            "https://127.0.0.1/",
            "file:///etc/passwd",
            "weather",
        ] {
            assert!(checked(url).is_err(), "{url}");
        }
    }
}
