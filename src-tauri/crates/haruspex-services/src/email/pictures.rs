//! "Show pictures" in the email reader: the message's web pictures, fetched
//! here and handed back as `data:` addresses.
//!
//! The reader's frame loads nothing from the web, so a sender can't learn the
//! mail was opened. When the user asks for one message's pictures, Rust
//! fetches them: through Settings → Network's proxy, never from this computer
//! or the LAN, raster types only and each one decoded
//! (`image_cache::fetch::fetch_image`). A picture that fails is left out.

use std::collections::HashMap;

use base64::Engine as _;
use futures_util::{stream, StreamExt};

use crate::image_cache::fetch::fetch_image;
use crate::proxy::ProxyConfig;

/// The most pictures one message gets.
pub const MAX_PICTURES: usize = 60;
/// Their total size, before base64.
const MAX_TOTAL_BYTES: usize = 12 * 1024 * 1024;
/// Fetches at once.
const CONCURRENCY: usize = 6;

/// Each web picture that could be fetched, by its address, as a `data:` address.
pub async fn fetch_pictures(
    urls: Vec<String>,
    proxy: Option<ProxyConfig>,
) -> HashMap<String, String> {
    let urls = wanted(urls);
    let proxy = proxy.as_ref();
    let fetched: Vec<_> = stream::iter(urls)
        .map(|url| async move {
            let result = fetch_image(&url, proxy).await;
            (url, result)
        })
        .buffered(CONCURRENCY)
        .collect()
        .await;

    let b64 = base64::engine::general_purpose::STANDARD;
    let mut total = 0;
    let mut out = HashMap::new();
    for (url, result) in fetched {
        let Ok(picture) = result else { continue };
        total += picture.bytes.len();
        if total > MAX_TOTAL_BYTES {
            break;
        }
        let data = format!(
            "data:{};base64,{}",
            picture.mime,
            b64.encode(&picture.bytes)
        );
        out.insert(url, data);
    }
    out
}

/// The addresses worth fetching: http(s) only, each once, in the order given,
/// at most [`MAX_PICTURES`].
fn wanted(urls: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    urls.into_iter()
        .filter(|u| {
            let lower = u.to_ascii_lowercase();
            lower.starts_with("https://") || lower.starts_with("http://")
        })
        .filter(|u| seen.insert(u.clone()))
        .take(MAX_PICTURES)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_are_fetched_once_each() {
        let urls = vec![
            "https://a.example/1.png".to_string(),
            "data:image/png;base64,xx".to_string(),
            "file:///etc/passwd".to_string(),
            "https://a.example/1.png".to_string(),
            "HTTP://b.example/2.gif".to_string(),
        ];
        assert_eq!(
            wanted(urls),
            vec!["https://a.example/1.png", "HTTP://b.example/2.gif"]
        );
    }

    #[test]
    fn a_message_gets_at_most_the_cap() {
        let urls = (0..200)
            .map(|i| format!("https://a.example/{i}.png"))
            .collect();
        assert_eq!(wanted(urls).len(), MAX_PICTURES);
    }

    #[tokio::test]
    async fn a_picture_on_this_computer_is_not_fetched() {
        let out = fetch_pictures(vec!["http://127.0.0.1:1/x.png".to_string()], None).await;
        assert!(out.is_empty());
    }
}
