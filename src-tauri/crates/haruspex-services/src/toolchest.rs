//! llama-toolchest as an image server (and, next, a music server).
//!
//! Toolchest runs stable-diffusion.cpp and ACE-Step instances behind its own
//! port and queue, and speaks OpenAI images (`/v1/images/generations`) plus
//! its own job API (`/v1/images/jobs`, `/v1/music/jobs`). Calls go through
//! `comfy.rs`'s client like ComfyUI's and Lemonade's: no `Origin`, no proxy
//! (a LAN server), one cancel table and one log.
//!
//! The key is not ours to keep. Toolchest's key is usually the one the user
//! already saved for it as an inference server, in the named-key store
//! (Settings → Inference → API Keys), so the webview resolves it and sends it
//! inline; `secret` is empty, and the store is never asked.

use crate::comfy::{ComfyCall, ComfyError, ImageServer};

pub const TOOLCHEST: ImageServer = ImageServer {
    secret: "",
    name: "llama-toolchest",
    one_at_a_time: None,
};

/// A call whose answer is JSON (or text, or nothing). Cancelled with
/// `comfy_cancel`, whose table these calls share.
pub async fn toolchest_json(call: ComfyCall) -> Result<serde_json::Value, ComfyError> {
    crate::comfy::json_from(call, TOOLCHEST).await
}

/// [`toolchest_bytes`] for a caller in Rust (`host_tools::media`).
pub async fn toolchest_raw(call: ComfyCall) -> Result<Vec<u8>, ComfyError> {
    crate::comfy::raw_from(call, TOOLCHEST).await
}

/// The parts of an upload to `path` as toolchest takes them: a music job's
/// songs go through ACE-Step's decoder, which reads only WAV and MP3, so a
/// FLAC or OGG one is made a WAV first ([`crate::ace::songs_readable`]). An
/// upload to any other route (pictures, a video's speech) goes as it is.
pub async fn toolchest_readable(
    path: &str,
    parts: Vec<crate::comfy::FilePart>,
    overrides: &crate::video::binaries::BinaryOverrides,
) -> Result<Vec<crate::comfy::FilePart>, ComfyError> {
    if is_music_route(path) {
        crate::ace::songs_readable(parts, overrides, TOOLCHEST.name).await
    } else {
        Ok(parts)
    }
}

/// True for a route under toolchest's music jobs.
fn is_music_route(path: &str) -> bool {
    path.starts_with("/v1/music/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_music_uploads_have_their_songs_converted() {
        assert!(is_music_route("/v1/music/jobs"));
        assert!(!is_music_route("/v1/video/jobs"));
        assert!(!is_music_route("/v1/images/edits"));
    }

    #[tokio::test]
    async fn a_video_jobs_speech_goes_as_it_is() {
        let flac = crate::comfy::FilePart {
            field: "audio".into(),
            filename: "speech.flac".into(),
            bytes: b"fLaC\0\0\0\x22".to_vec(),
        };
        // An ffmpeg that isn't there: it must not be looked for.
        let none = crate::video::binaries::BinaryOverrides {
            ffmpeg: "/nonexistent/ffmpeg".into(),
            ..Default::default()
        };
        let out = toolchest_readable("/v1/video/jobs", vec![flac], &none)
            .await
            .unwrap();
        assert_eq!(out[0].filename, "speech.flac");
        // On a music job the same song must be converted, and with no
        // ffmpeg it is refused before anything is sent.
        let flac = crate::comfy::FilePart {
            field: "audio".into(),
            filename: "song.flac".into(),
            bytes: b"fLaC\0\0\0\x22".to_vec(),
        };
        let err = toolchest_readable("/v1/music/jobs", vec![flac], &none)
            .await
            .err()
            .expect("refused");
        assert!(err.to_string().contains("llama-toolchest"), "{err}");
    }
    use axum::http::HeaderMap;
    use axum::routing::{delete, get};

    /// `/v1/models` answers only with `Bearer k`; `DELETE /v1/images/jobs/x`
    /// answers 204.
    async fn serve() -> String {
        let app = axum::Router::new()
            .route(
                "/v1/models",
                get(|headers: HeaderMap| async move {
                    match headers.get("authorization").and_then(|v| v.to_str().ok()) {
                        Some("Bearer k") => Ok(axum::Json(serde_json::json!({ "data": [] }))),
                        _ => Err(axum::http::StatusCode::UNAUTHORIZED),
                    }
                }),
            )
            .route(
                "/v1/images/jobs/x",
                delete(|| async { axum::http::StatusCode::NO_CONTENT }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn call(base: &str, method: &str, path: &str, key: &str) -> ComfyCall {
        ComfyCall {
            base_url: base.into(),
            api_key: key.into(),
            method: method.into(),
            path: path.into(),
            body: None,
            timeout_ms: 5000,
            id: None,
        }
    }

    #[tokio::test]
    async fn the_inline_key_is_sent_and_no_store_is_asked() {
        let base = serve().await;
        let ok = toolchest_json(call(&base, "GET", "/v1/models", "k")).await;
        assert_eq!(ok.unwrap()["data"], serde_json::json!([]));
        // With no key there is nothing to fall back to: the server refuses.
        let refused = toolchest_json(call(&base, "GET", "/v1/models", "")).await;
        assert!(matches!(
            refused,
            Err(ComfyError::Rejected { status: 401, .. })
        ));
    }

    /// The body goes in a `request` part and each file in a part of its own.
    #[tokio::test]
    async fn an_upload_is_multipart_with_the_request_and_its_files() {
        let app = axum::Router::new().route(
            "/v1/music/jobs",
            axum::routing::post(|headers: HeaderMap, body: String| async move {
                let ctype = headers["content-type"].to_str().unwrap().to_string();
                axum::Json(serde_json::json!({ "type": ctype, "body": body }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let mut c = call(&format!("http://{addr}"), "POST", "/v1/music/jobs", "");
        c.body = Some(serde_json::json!({ "task_type": "cover" }));
        let files = vec![crate::comfy::FilePart {
            field: "audio".into(),
            filename: "song.mp3".into(),
            bytes: b"MP3".to_vec(),
        }];
        let out =
            crate::comfy::upload_json(c, TOOLCHEST, files, crate::comfy::FormShape::RequestPart)
                .await
                .unwrap();
        assert!(out["type"]
            .as_str()
            .unwrap()
            .starts_with("multipart/form-data"));
        let body = out["body"].as_str().unwrap();
        for want in [
            "name=\"request\"\r\n\r\n{\"task_type\":\"cover\"}",
            "name=\"audio\"; filename=\"song.mp3\"",
            "\r\n\r\nMP3\r\n",
        ] {
            assert!(body.contains(want), "{want:?} missing from {body:?}");
        }
    }

    /// With `Fields`, each body field is a text part of its own, as the
    /// OpenAI edits form wants, and no `request` part is sent.
    #[tokio::test]
    async fn an_edit_upload_sends_each_field_as_its_own_part() {
        let app = axum::Router::new().route(
            "/v1/images/edits",
            axum::routing::post(|body: String| async move { axum::Json(serde_json::json!(body)) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let mut c = call(&format!("http://{addr}"), "POST", "/v1/images/edits", "");
        c.body = Some(serde_json::json!({ "prompt": "make it night", "n": 1 }));
        let files = vec![crate::comfy::FilePart {
            field: "image[]".into(),
            filename: "a.png".into(),
            bytes: b"PNG".to_vec(),
        }];
        let out = crate::comfy::upload_json(c, TOOLCHEST, files, crate::comfy::FormShape::Fields)
            .await
            .unwrap();
        let body = out.as_str().unwrap();
        for want in [
            "name=\"prompt\"\r\n\r\nmake it night\r\n",
            "name=\"n\"\r\n\r\n1\r\n",
            "name=\"image[]\"; filename=\"a.png\"",
        ] {
            assert!(body.contains(want), "{want:?} missing from {body:?}");
        }
        assert!(!body.contains("name=\"request\""));
    }

    #[tokio::test]
    async fn a_job_can_be_cancelled_with_delete() {
        let base = serve().await;
        let out = toolchest_json(call(&base, "DELETE", "/v1/images/jobs/x", "")).await;
        assert_eq!(out.unwrap(), serde_json::Value::Null);
    }
}
