//! `preview_screenshot`'s picture: the session's preview window as the user
//! sees it, cropped to the page.
//!
//! Each platform's webview takes the picture itself (WebKitGTK's
//! `get_snapshot`, WebView2's `CapturePreview`, WKWebView's
//! `takeSnapshot`), so it needs no screen-capture permission and works
//! behind other windows. The window can't tell Rust where its iframe is, so
//! it says so whenever that changes (`preview_frame`): the page's rectangle,
//! the viewport it is measured in, and whether the page has loaded. The crop
//! scales that rectangle by the picture's width over the viewport's, which
//! holds whatever the display's scale or the window's zoom.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Webview, WebviewWindow};

use crate::sync_util::LockExt;

/// How long a snapshot waits for the window to open and the page to load.
const LOAD_WAIT: Duration = Duration::from_secs(10);
/// How long after the page loads before the picture: web fonts, first frames.
const SETTLE: Duration = Duration::from_millis(500);
/// How long a snapshot waits before it trusts the window's "loaded": longer
/// than the reload watcher's debounce (`fs_tools::editor`'s 150 ms), so a
/// file the turn wrote a moment ago has started its reload by then.
const RELOAD_GRACE: Duration = Duration::from_millis(400);
/// How long the webview may take over the picture itself.
const CAPTURE_WAIT: Duration = Duration::from_secs(10);
/// The longest side the model is sent; bigger pictures are scaled down.
const MAX_SIDE: u32 = 1920;

/// Where a preview window's page is, in its viewport's CSS pixels.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFrame {
    /// The visible part of the page: the iframe, clipped to its stage.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// The window's viewport (`innerWidth` × `innerHeight`).
    pub viewport_width: f64,
    pub viewport_height: f64,
    /// The iframe has fired `load` since its address last changed.
    pub loaded: bool,
}

/// What `preview_snapshot` hands back.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct PreviewShot {
    /// A PNG, as `data:image/png;base64,…`.
    pub data_url: String,
    pub width: u32,
    pub height: u32,
}

struct Known {
    frame: PreviewFrame,
    /// When `loaded` last turned true.
    loaded_at: Option<Instant>,
}

/// Each preview window's last [`PreviewFrame`], by label.
#[derive(Default)]
pub struct PreviewFrames(Mutex<HashMap<String, Known>>);

impl PreviewFrames {
    fn set(&self, label: &str, frame: PreviewFrame) {
        let mut all = self.0.lock_or_recover();
        let was = all.get(label);
        let loaded_at = match (frame.loaded, was) {
            (false, _) => None,
            (true, Some(k)) if k.frame.loaded => k.loaded_at,
            (true, _) => Some(Instant::now()),
        };
        all.insert(label.to_string(), Known { frame, loaded_at });
    }

    /// The frame, once the page has loaded and settled.
    fn ready(&self, label: &str) -> Option<PreviewFrame> {
        let all = self.0.lock_or_recover();
        let k = all.get(label)?;
        let settled = k.loaded_at.is_some_and(|at| at.elapsed() >= SETTLE);
        settled.then_some(k.frame)
    }

    pub fn forget(&self, label: &str) {
        self.0.lock_or_recover().remove(label);
    }
}

/// A preview window's toolbar says where its page is now.
#[tauri::command]
pub fn preview_frame(
    webview: Webview,
    frames: tauri::State<'_, PreviewFrames>,
    frame: PreviewFrame,
) -> Result<(), String> {
    if super::session_for_label(webview.label()).is_none() {
        return Err("Only a preview window can say where its page is.".into());
    }
    frames.set(webview.label(), frame);
    Ok(())
}

/// Where the page is in window `label`, once it has loaded: after
/// [`RELOAD_GRACE`], so a file written a moment ago has started its reload.
pub(super) async fn loaded(app: &AppHandle, label: &str) -> Result<PreviewFrame, String> {
    tokio::time::sleep(RELOAD_GRACE).await;
    let frames = app.state::<PreviewFrames>();
    let start = Instant::now();
    loop {
        if let Some(f) = frames.ready(label) {
            return Ok(f);
        }
        if app.get_webview_window(label).is_none() {
            return Err(no_window());
        }
        if start.elapsed() > LOAD_WAIT {
            return Err("The page in the preview window hasn't finished loading.".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A picture of `session_id`'s preview window, cropped to the page, once
/// the page has loaded.
#[tauri::command]
pub async fn preview_snapshot(app: AppHandle, session_id: String) -> Result<PreviewShot, String> {
    let label = super::label_for_session(&session_id);
    let window = app.get_webview_window(&label).ok_or_else(no_window)?;
    if window.is_minimized().unwrap_or(false) {
        let _ = window.unminimize();
    }
    let frame = loaded(&app, &label).await?;
    let whole = tokio::time::timeout(CAPTURE_WAIT, capture(&window))
        .await
        .map_err(|_| "The preview window didn't return a picture in time.".to_string())??;
    let page = crop(&whole, &frame).ok_or("The page isn't visible in the preview window.")?;
    let page = fit(page);
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(page.clone())
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("Couldn't encode the picture: {e}"))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    Ok(PreviewShot {
        data_url: format!("data:image/png;base64,{b64}"),
        width: page.width(),
        height: page.height(),
    })
}

pub(super) fn no_window() -> String {
    "No preview window is open for this session: call show_preview first.".into()
}

/// The page's part of `whole`, a picture whose top-left corner is the
/// viewport's that `frame` was measured in. One scale for both sides, from
/// the widths: WKWebView's picture can run taller than the viewport (on
/// macOS a strip below the page, 32 points of a 768-point viewport), and
/// scaling by the heights would stretch the crop onto it.
fn crop(whole: &RgbaImage, frame: &PreviewFrame) -> Option<RgbaImage> {
    if frame.viewport_width <= 0.0 {
        return None;
    }
    let s = f64::from(whole.width()) / frame.viewport_width;
    let clamp = |v: f64, max: u32| v.round().clamp(0.0, f64::from(max)) as u32;
    let x0 = clamp(frame.x * s, whole.width());
    let y0 = clamp(frame.y * s, whole.height());
    let x1 = clamp((frame.x + frame.width) * s, whole.width());
    let y1 = clamp((frame.y + frame.height) * s, whole.height());
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(image::imageops::crop_imm(whole, x0, y0, x1 - x0, y1 - y0).to_image())
}

/// `img`, scaled down so neither side passes [`MAX_SIDE`].
fn fit(img: RgbaImage) -> RgbaImage {
    let long = img.width().max(img.height());
    if long <= MAX_SIDE {
        return img;
    }
    let scale = f64::from(MAX_SIDE) / f64::from(long);
    let w = ((f64::from(img.width()) * scale).round() as u32).max(1);
    let h = ((f64::from(img.height()) * scale).round() as u32).max(1);
    image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle)
}

type Reply = tokio::sync::oneshot::Sender<Result<RgbaImage, String>>;

/// Run `start` on the webview's thread with a way to send the picture back,
/// and wait for it.
async fn on_webview(
    window: &WebviewWindow,
    start: impl FnOnce(tauri::webview::PlatformWebview, Reply) + Send + 'static,
) -> Result<RgbaImage, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .with_webview(move |pv| start(pv, tx))
        .map_err(|e| format!("Couldn't reach the preview window: {e}"))?;
    rx.await
        .map_err(|_| "The preview window closed before its picture was taken.".to_string())?
}

/// Decode a picture the webview returned as an image file.
#[cfg(any(windows, target_os = "macos"))]
fn decode(bytes: &[u8]) -> Result<RgbaImage, String> {
    image::load_from_memory(bytes)
        .map(|i| i.to_rgba8())
        .map_err(|e| format!("Couldn't read the preview window's picture: {e}"))
}

#[cfg(target_os = "linux")]
async fn capture(window: &WebviewWindow) -> Result<RgbaImage, String> {
    on_webview(window, |pv, tx| {
        use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
        pv.inner().snapshot(
            SnapshotRegion::Visible,
            SnapshotOptions::NONE,
            None::<&webkit2gtk::gio::Cancellable>,
            move |res| {
                let out = res
                    .map_err(|e| format!("The preview window couldn't take a picture: {e}"))
                    .and_then(surface_to_rgba);
                let _ = tx.send(out);
            },
        );
    })
    .await
}

/// A cairo surface's pixels, premultiplied native-endian ARGB, as RGBA.
#[cfg(target_os = "linux")]
fn surface_to_rgba(surface: cairo::Surface) -> Result<RgbaImage, String> {
    let bad = |e: cairo::Error| format!("Couldn't read the preview window's picture: {e}");
    let src = cairo::ImageSurface::try_from(surface)
        .map_err(|_| "The preview window's picture isn't an image.".to_string())?;
    let (w, h) = (src.width(), src.height());
    // A copy of our own, so its pixels aren't shared with WebKit's.
    let mut dst = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).map_err(bad)?;
    {
        let cr = cairo::Context::new(&dst).map_err(bad)?;
        cr.set_source_surface(&src, 0.0, 0.0).map_err(bad)?;
        cr.paint().map_err(bad)?;
    }
    dst.flush();
    let stride = dst.stride() as usize;
    let data = dst
        .data()
        .map_err(|e| format!("Couldn't read the preview window's picture: {e}"))?;
    let (w, h) = (w as u32, h as u32);
    let mut out = RgbaImage::new(w, h);
    for (x, y, px) in out.enumerate_pixels_mut() {
        let i = y as usize * stride + x as usize * 4;
        let argb = u32::from_ne_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        *px = unpremultiply(argb);
    }
    Ok(out)
}

/// One premultiplied ARGB pixel as straight RGBA.
#[cfg(any(target_os = "linux", test))]
fn unpremultiply(argb: u32) -> image::Rgba<u8> {
    let [a, r, g, b] = argb.to_be_bytes();
    let un = |c: u8| match a {
        0 => 0,
        255 => c,
        _ => ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8,
    };
    image::Rgba([un(r), un(g), un(b), a])
}

#[cfg(windows)]
async fn capture(window: &WebviewWindow) -> Result<RgbaImage, String> {
    use std::sync::{Arc, Mutex};
    use webview2_com::CapturePreviewCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
    use windows::Win32::UI::Shell::SHCreateMemStream;

    on_webview(window, |pv, tx| {
        let tx: Arc<Mutex<Option<Reply>>> = Arc::new(Mutex::new(Some(tx)));
        let send = move |tx: &Arc<Mutex<Option<Reply>>>, r: Result<RgbaImage, String>| {
            if let Some(t) = tx.lock_or_recover().take() {
                let _ = t.send(r);
            }
        };
        let started = (|| -> Result<(), String> {
            let bad = |e: windows::core::Error| {
                format!("The preview window couldn't take a picture: {e}")
            };
            // SAFETY: COM calls on the webview's own thread, with interfaces
            // wry keeps alive for the window's life.
            unsafe {
                let core = pv.controller().CoreWebView2().map_err(bad)?;
                let stream = SHCreateMemStream(None)
                    .ok_or("Couldn't make room for the preview window's picture.")?;
                let read = stream.clone();
                let done = tx.clone();
                let handler = CapturePreviewCompletedHandler::create(Box::new(move |hr| {
                    let out = hr
                        .map_err(bad)
                        .and_then(|()| read_stream(&read))
                        .and_then(|bytes| decode(&bytes));
                    send(&done, out);
                    Ok(())
                }));
                core.CapturePreview(
                    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                    &stream,
                    &handler,
                )
                .map_err(bad)
            }
        })();
        if let Err(e) = started {
            send(&tx, Err(e));
        }
    })
    .await
}

/// Everything written to `stream`, from its start.
#[cfg(windows)]
unsafe fn read_stream(stream: &windows::Win32::System::Com::IStream) -> Result<Vec<u8>, String> {
    use windows::Win32::System::Com::STREAM_SEEK_SET;
    let bad = |e: windows::core::Error| format!("Couldn't read the preview window's picture: {e}");
    stream.Seek(0, STREAM_SEEK_SET, None).map_err(bad)?;
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let mut n = 0u32;
        stream
            .Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n))
            .ok()
            .map_err(bad)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    Ok(out)
}

#[cfg(target_os = "macos")]
async fn capture(window: &WebviewWindow) -> Result<RgbaImage, String> {
    use objc2_app_kit::NSImage;
    use objc2_foundation::NSError;
    use objc2_web_kit::WKWebView;
    use std::sync::{Arc, Mutex};

    on_webview(window, |pv, tx| {
        let tx = Arc::new(Mutex::new(Some(tx)));
        let block = block2::RcBlock::new(move |img: *mut NSImage, err: *mut NSError| {
            // SAFETY: WebKit hands either a live image or a live error to
            // this block, for its duration.
            let out = unsafe {
                match img.as_ref() {
                    Some(img) => img
                        .TIFFRepresentation()
                        .ok_or_else(|| "The preview window's picture was empty.".to_string())
                        .and_then(|data| decode(&data.to_vec())),
                    None => Err(match err.as_ref() {
                        Some(e) => format!(
                            "The preview window couldn't take a picture: {}",
                            e.localizedDescription()
                        ),
                        None => "The preview window couldn't take a picture.".to_string(),
                    }),
                }
            };
            if let Some(t) = tx.lock_or_recover().take() {
                let _ = t.send(out);
            }
        });
        // SAFETY: wry's WKWebView, live for the closure, which runs on the
        // main thread.
        unsafe {
            let wk = &*(pv.inner() as *const WKWebView);
            wk.takeSnapshotWithConfiguration_completionHandler(None, &block);
        }
    })
    .await
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
async fn capture(_window: &WebviewWindow) -> Result<RgbaImage, String> {
    Err("Preview pictures aren't supported on this platform.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: f64, y: f64, w: f64, h: f64, vw: f64, vh: f64) -> PreviewFrame {
        PreviewFrame {
            x,
            y,
            width: w,
            height: h,
            viewport_width: vw,
            viewport_height: vh,
            loaded: true,
        }
    }

    #[test]
    fn the_crop_scales_css_pixels_to_the_pictures() {
        let mut whole = RgbaImage::new(200, 100);
        whole.put_pixel(20, 40, image::Rgba([1, 2, 3, 255]));
        // A 2× display: CSS 100×50 viewport, toolbar 20 high.
        let page = crop(&whole, &frame(10.0, 20.0, 80.0, 30.0, 100.0, 50.0)).unwrap();
        assert_eq!((page.width(), page.height()), (160, 60));
        assert_eq!(page.get_pixel(0, 0), &image::Rgba([1, 2, 3, 255]));
    }

    #[test]
    fn a_picture_taller_than_the_viewport_keeps_square_pixels() {
        // macOS: an 800-point picture of a 768-point viewport, at 2×.
        let whole = RgbaImage::new(2200, 1600);
        let page = crop(&whole, &frame(0.0, 36.0, 1100.0, 732.0, 1100.0, 768.0)).unwrap();
        assert_eq!((page.width(), page.height()), (2200, 1464));
    }

    #[test]
    fn a_crop_off_the_picture_is_clamped_or_refused() {
        let whole = RgbaImage::new(100, 100);
        let page = crop(&whole, &frame(50.0, 50.0, 500.0, 500.0, 100.0, 100.0)).unwrap();
        assert_eq!((page.width(), page.height()), (50, 50));
        assert!(crop(&whole, &frame(0.0, 0.0, 0.0, 10.0, 100.0, 100.0)).is_none());
        assert!(crop(&whole, &frame(200.0, 0.0, 10.0, 10.0, 100.0, 100.0)).is_none());
        assert!(crop(&whole, &frame(0.0, 0.0, 10.0, 10.0, 0.0, 100.0)).is_none());
    }

    #[test]
    fn big_pictures_are_scaled_to_fit() {
        let img = fit(RgbaImage::new(3840, 1000));
        assert_eq!((img.width(), img.height()), (1920, 500));
        let img = fit(RgbaImage::new(800, 600));
        assert_eq!((img.width(), img.height()), (800, 600));
    }

    #[test]
    fn premultiplied_pixels_come_out_straight() {
        assert_eq!(
            unpremultiply(0xff_10_20_30),
            image::Rgba([0x10, 0x20, 0x30, 0xff])
        );
        assert_eq!(
            unpremultiply(0x80_40_00_80),
            image::Rgba([0x80, 0, 0xff, 0x80])
        );
        assert_eq!(unpremultiply(0x00_00_00_00), image::Rgba([0, 0, 0, 0]));
    }

    #[test]
    fn a_frame_is_ready_only_once_its_page_has_settled() {
        let frames = PreviewFrames::default();
        let mut f = frame(0.0, 0.0, 10.0, 10.0, 10.0, 10.0);
        f.loaded = false;
        frames.set("preview-a", f);
        assert!(frames.ready("preview-a").is_none());
        f.loaded = true;
        frames.set("preview-a", f);
        assert!(frames.ready("preview-a").is_none(), "not settled yet");
        frames
            .0
            .lock_or_recover()
            .get_mut("preview-a")
            .unwrap()
            .loaded_at = Some(Instant::now() - SETTLE);
        // A resize while loaded keeps the time it loaded.
        f.width = 20.0;
        frames.set("preview-a", f);
        assert_eq!(frames.ready("preview-a").unwrap().width, 20.0);
        frames.forget("preview-a");
        assert!(frames.ready("preview-a").is_none());
    }
}
