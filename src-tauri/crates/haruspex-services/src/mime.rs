//! The `Content-Type` the owner API's web client and Code's web preview
//! (`crate::preview`) serve a file with, and `data:` URLs.

use std::path::Path;

use base64::Engine as _;

/// `bytes` as a `data:` URL of type `mime`.
pub fn data_url(mime: &str, bytes: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{b64}")
}

/// A picture as a `data:` URL, its type read from its bytes: JPEG, WebP or
/// GIF, and PNG for anything else (`imageDataUrl`).
pub fn image_data_url(bytes: &[u8]) -> String {
    let mime = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Jpeg) => "image/jpeg",
        Ok(image::ImageFormat::WebP) => "image/webp",
        Ok(image::ImageFormat::Gif) => "image/gif",
        _ => "image/png",
    };
    data_url(mime, bytes)
}

/// A file's `Content-Type` by its extension.
pub fn content_type(file: &Path) -> &'static str {
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "webmanifest" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "txt" => "text/plain; charset=utf-8",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_url_names_the_type_its_bytes_are() {
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0];
        assert!(image_data_url(&jpeg).starts_with("data:image/jpeg;base64,"));
        assert!(image_data_url(b"GIF89a").starts_with("data:image/gif;base64,"));
        assert!(image_data_url(b"RIFF\0\0\0\0WEBPVP8 ").starts_with("data:image/webp;base64,"));
        // Anything it can't tell is sent as PNG.
        assert_eq!(image_data_url(b"hi"), "data:image/png;base64,aGk=");
        assert_eq!(data_url("image/jpeg", b"hi"), "data:image/jpeg;base64,aGk=");
    }
}
