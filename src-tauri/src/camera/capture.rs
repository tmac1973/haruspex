//! A frame, a clip of sound, or a probe from a camera, through ffmpeg and
//! ffprobe. Every child is readied with `video::prepare_child` and killed if
//! it runs past its time.

use super::usb::SnapshotMode;
use super::{CameraCaps, CameraConfig, CameraSource, Credentials};
use std::time::Duration;

/// The widest a snapshot is: a small vision model gains nothing from more.
pub const SNAPSHOT_MAX_WIDTH: u32 = 1280;
/// The longest clip `record_audio` takes.
pub const MAX_LISTEN_SECS: u32 = 30;
/// How long a snapshot or probe may take, connecting included.
const GRAB_TIMEOUT: Duration = Duration::from_secs(15);
/// ffmpeg's RTSP socket timeout, in microseconds.
const RTSP_TIMEOUT_US: &str = "10000000";
pub(crate) const NO_MICROPHONE: &str = "This camera has no microphone.";

/// The OS a USB device is read on; it decides ffmpeg's input device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    Linux,
    Mac,
    Windows,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::Mac
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// A private (`0o600` on Unix) temporary `ffconcat` file holding an RTSP URL
/// with credentials so the password never appears in `/proc/<pid>/cmdline`.
/// Removed automatically when dropped.
pub(crate) struct PrivateInputFile(std::path::PathBuf);

impl Drop for PrivateInputFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn has_url_credentials(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| !u.username().is_empty() || u.password().is_some())
}

fn ffconcat_escape(url: &str) -> String {
    url.replace('\'', "'\\''")
}

/// ffmpeg's input options for an RTSP stream without credentials.
pub(crate) fn rtsp_input(url: &str) -> Vec<String> {
    strings(&[
        "-rtsp_transport",
        "tcp",
        "-timeout",
        RTSP_TIMEOUT_US,
        "-i",
        url,
    ])
}

/// ffmpeg's input options for an RTSP stream. When `url` carries credentials,
/// writes an owner-only (`0o600`) temporary `ffconcat` file instead of passing
/// the URL in `argv`, so local users cannot read camera passwords from
/// `/proc/<pid>/cmdline`. Keep the returned guard alive until the child exits.
pub(crate) fn rtsp_input_private(
    url: &str,
) -> Result<(Vec<String>, Option<PrivateInputFile>), String> {
    if !has_url_credentials(url) {
        return Ok((rtsp_input(url), None));
    }
    if url.contains(['\r', '\n']) {
        return Err("Invalid RTSP URL.".into());
    }
    let path =
        std::env::temp_dir().join(format!("haruspex-rtsp-{}.ffconcat", uuid::Uuid::new_v4()));
    let content = format!(
        "ffconcat version 1.0\nfile '{}'\noption rtsp_transport tcp\noption timeout {RTSP_TIMEOUT_US}\n",
        ffconcat_escape(url)
    );
    crate::file_util::write_private_atomic(&path, content.as_bytes())?;
    let args = strings(&[
        "-f",
        "concat",
        "-safe",
        "0",
        "-protocol_whitelist",
        "file,rtsp,tcp,tls,rtp,udp",
        "-i",
        &path.to_string_lossy(),
    ]);
    Ok((args, Some(PrivateInputFile(path))))
}

/// ffmpeg's input options for a webcam's picture, in `mode` when given
/// (Linux and Windows; see `usb::snapshot_mode`).
pub(crate) fn usb_video_input(
    platform: Platform,
    device: &str,
    mode: Option<SnapshotMode>,
) -> Vec<String> {
    let (format, input) = match platform {
        Platform::Linux => ("v4l2", device.to_string()),
        Platform::Mac => {
            return strings(&["-f", "avfoundation", "-i", &format!("{device}:none")]);
        }
        Platform::Windows => ("dshow", format!("video={device}")),
    };
    let mut args = strings(&["-f", format]);
    if let Some(m) = mode {
        if m.mjpeg {
            // v4l2 and dshow name the option differently.
            let codec = if platform == Platform::Linux {
                "-input_format"
            } else {
                "-vcodec"
            };
            args.extend(strings(&[codec, "mjpeg"]));
        }
        args.extend(strings(&[
            "-video_size",
            &format!("{}x{}", m.width, m.height),
        ]));
    }
    args.extend(strings(&["-i", &input]));
    args
}

/// ffmpeg's input options for a webcam's microphone. On Linux an ALSA device
/// (`hw:1,0`, `plughw:…`) goes through ALSA, anything else through PulseAudio
/// (PipeWire answers for it).
pub(crate) fn usb_audio_input(platform: Platform, device: &str) -> Vec<String> {
    match platform {
        Platform::Linux => {
            let alsa = ["hw:", "plughw:", "default:", "sysdefault:"]
                .iter()
                .any(|p| device.starts_with(p));
            let format = if alsa { "alsa" } else { "pulse" };
            strings(&["-f", format, "-i", device])
        }
        Platform::Mac => strings(&["-f", "avfoundation", "-i", &format!(":{device}")]),
        Platform::Windows => strings(&["-f", "dshow", "-i", &format!("audio={device}")]),
    }
}

/// The options that turn the first input's picture into one JPEG on stdout,
/// after skipping `skip` frames.
pub(crate) fn snapshot_output(max_width: u32, skip: u32) -> Vec<String> {
    strings(&[
        "-frames:v",
        "1",
        "-vf",
        &format!("{}scale='min({max_width},iw)':-2", skip_frames(skip)),
        "-f",
        "image2pipe",
        "-c:v",
        "mjpeg",
        "-q:v",
        "3",
        "-",
    ])
}

/// The options that turn the first input's sound into `seconds` of 16 kHz
/// mono WAV on stdout, as `video::transcribe::audio_wav` makes it.
pub(crate) fn audio_output(seconds: u32) -> Vec<String> {
    strings(&[
        "-t",
        &seconds.to_string(),
        "-map",
        "0:a:0",
        "-vn",
        "-ac",
        "1",
        "-ar",
        "16000",
        "-c:a",
        "pcm_s16le",
        "-map_metadata",
        "-1",
        "-f",
        "wav",
        "-",
    ])
}

/// A camera's input to ffmpeg, and the credentials to blank out of errors.
pub(crate) struct Input {
    pub args: Vec<String>,
    pub creds: Credentials,
    _input_file: Option<PrivateInputFile>,
}

/// The picture's input for `cfg`. `tool` is the ffmpeg or ffprobe that will
/// read it, which lists a Windows webcam's sizes.
pub(crate) async fn video_input(tool: &str, cfg: &CameraConfig) -> Result<Input, String> {
    let creds = Credentials::for_source(&cfg.source).await?;
    let (args, input_file) = match &cfg.source {
        CameraSource::Rtsp { url, .. } => rtsp_input_private(&creds.inject(url))?,
        CameraSource::Usb { video_device, .. } => {
            let mode = super::usb::snapshot_mode(tool, video_device).await;
            (
                usb_video_input(Platform::current(), video_device, mode),
                None,
            )
        }
    };
    Ok(Input {
        args,
        creds,
        _input_file: input_file,
    })
}

/// The sound's input for `cfg`, or the no-microphone error.
pub(crate) async fn audio_input(tool: &str, cfg: &CameraConfig) -> Result<Input, String> {
    match &cfg.source {
        CameraSource::Rtsp { .. } => video_input(tool, cfg).await,
        CameraSource::Usb { audio_device, .. } => {
            let device = audio_device
                .as_deref()
                .filter(|d| !d.trim().is_empty())
                .ok_or(NO_MICROPHONE)?;
            Ok(Input {
                args: usb_audio_input(Platform::current(), device),
                creds: Credentials::default(),
                _input_file: None,
            })
        }
    }
}

/// A short reason from ffmpeg's errors, in words the user can act on, with
/// the password blanked out.
pub(crate) fn explain(stderr: &str, creds: &Credentials) -> String {
    let lower = stderr.to_lowercase();
    let known = [
        // Whole phrases: ffmpeg's `[rtsp @ 0x5640401…]` tags hold digits too.
        (
            "unauthorized",
            "The camera turned down the user name or password.",
        ),
        ("matches no streams", NO_MICROPHONE),
        ("does not contain any stream", NO_MICROPHONE),
        (
            "connection refused",
            "The camera refused the connection; check the address and port.",
        ),
        (
            "no route to host",
            "The camera can't be reached; check that it is on and the address is right.",
        ),
        (
            "timed out",
            "The camera did not answer; check that it is on and the address is right.",
        ),
        (
            "no such file or directory",
            "The webcam was not found; check that it is plugged in.",
        ),
        (
            "404 not found",
            "The camera has no stream at that address; check the path.",
        ),
        (
            "device or resource busy",
            "Another app is using the webcam.",
        ),
    ];
    if let Some((_, msg)) = known.iter().find(|(needle, _)| lower.contains(needle)) {
        return msg.to_string();
    }
    let line = stderr
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("ffmpeg failed");
    creds.redact(line)
}

/// Run `program` (ffmpeg or ffprobe) with `args`, killed after `timeout`;
/// stdout on success. ffmpeg's `args` start with `-nostdin`, which ffprobe
/// doesn't take.
async fn run(
    program: &str,
    args: &[String],
    timeout: Duration,
    creds: &Credentials,
    what: &str,
) -> Result<Vec<u8>, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(["-hide_banner", "-v", "error"])
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    crate::video::prepare_child(&mut cmd);
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| format!("{what} took too long; the camera did not answer."))?
        .map_err(|e| format!("could not run {program}: {e}"))?;
    if !out.status.success() || out.stdout.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{what} failed: {}", explain(&err, creds)));
    }
    Ok(out.stdout)
}

/// The shared-files folder of a USB camera whose watcher is running.
fn watched_usb(cfg: &CameraConfig) -> Option<std::path::PathBuf> {
    match cfg.source {
        CameraSource::Usb { .. } => super::shared::dir_for(&cfg.id),
        CameraSource::Rtsp { .. } => None,
    }
}

/// One frame from the camera as JPEG, at most `max_width` wide.
/// A webcam with a watcher running is read from the watcher's files, since it
/// can't be opened twice.
pub async fn snapshot(ffmpeg: &str, cfg: &CameraConfig, max_width: u32) -> Result<Vec<u8>, String> {
    if let Some(dir) = watched_usb(cfg) {
        return super::shared::snapshot(&dir, max_width).await;
    }
    let input = video_input(ffmpeg, cfg).await?;
    let skip = match cfg.source {
        CameraSource::Usb { .. } => WEBCAM_SETTLE_FRAMES,
        CameraSource::Rtsp { .. } => 0,
    };
    let mut args = strings(&["-nostdin"]);
    args.extend(input.args);
    args.extend(snapshot_output(max_width, skip));
    run(
        ffmpeg,
        &args,
        GRAB_TIMEOUT,
        &input.creds,
        "Taking a picture",
    )
    .await
}

/// Width and height of a [`fingerprint`].
pub(crate) const FINGERPRINT_W: usize = 64;
pub(crate) const FINGERPRINT_H: usize = 36;

/// A tiny greyscale copy of a camera's picture: enough to tell whether the
/// view changed.
pub(crate) async fn fingerprint(ffmpeg: &str, cfg: &CameraConfig) -> Result<Vec<u8>, String> {
    gray_frame(ffmpeg, cfg, FINGERPRINT_W, FINGERPRINT_H).await
}

/// Frames a webcam just opened sets its exposure over; the first come out
/// dark. A snapshot skips them all: a Logitech BRIO settles by frame 15, a
/// Microsoft LifeCam Studio in a dim room by about 60 (2 s), its first frame
/// a quarter as bright. A [`fingerprint`] only compares views, so it skips
/// fewer and keeps a turn's check quick.
const WEBCAM_SETTLE_FRAMES: u32 = 60;
const WEBCAM_WARMUP_FRAMES: u32 = 10;

/// The filter that drops the first `n` frames, or nothing.
fn skip_frames(n: u32) -> String {
    if n == 0 {
        String::new()
    } else {
        format!("select=gte(n\\,{n}),")
    }
}

/// A camera's picture as `w` × `h` greyscale bytes, row by row. A network
/// camera's from its main stream: a D1's substream is slower to give its
/// first frame (2.1 s against 1.35 s).
pub(crate) async fn gray_frame(
    ffmpeg: &str,
    cfg: &CameraConfig,
    w: usize,
    h: usize,
) -> Result<Vec<u8>, String> {
    let input = video_input(ffmpeg, cfg).await?;
    let skip = match cfg.source {
        CameraSource::Usb { .. } => skip_frames(WEBCAM_WARMUP_FRAMES),
        CameraSource::Rtsp { .. } => String::new(),
    };
    let mut args = strings(&["-nostdin"]);
    args.extend(input.args);
    args.extend(strings(&[
        "-frames:v",
        "1",
        "-vf",
        &format!("{skip}scale={w}:{h},format=gray"),
        "-f",
        "rawvideo",
        "-",
    ]));
    let raw = run(
        ffmpeg,
        &args,
        GRAB_TIMEOUT,
        &input.creds,
        "Taking a picture",
    )
    .await?;
    if raw.len() != w * h {
        return Err("The picture came back the wrong size.".into());
    }
    Ok(raw)
}

/// Whether two [`fingerprint`]s show the same view. Correlation rather than
/// a plain difference, so the camera adjusting its exposure between them
/// doesn't count as a change. On a Cinnado D1 a turn that hit the end of its
/// travel scored 0.975 or more, every real turn 0.38 or less.
pub(crate) fn same_view(a: &[u8], b: &[u8]) -> bool {
    correlation(a, b) >= SAME_VIEW
}

/// The correlation of two [`fingerprint`]s, -1 to 1. Fingerprints of
/// different sizes score -1. A flat picture (a lens cap, a blank wall)
/// scores 1 against another equally bright one and 0 otherwise.
pub(crate) fn correlation(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return -1.0;
    }
    let n = a.len() as f64;
    let mean = |v: &[u8]| v.iter().map(|&x| f64::from(x)).sum::<f64>() / n;
    let (ma, mb) = (mean(a), mean(b));
    let (mut cov, mut va, mut vb) = (0.0, 0.0, 0.0);
    for (&x, &y) in a.iter().zip(b) {
        let (dx, dy) = (f64::from(x) - ma, f64::from(y) - mb);
        cov += dx * dy;
        va += dx * dx;
        vb += dy * dy;
    }
    if va == 0.0 || vb == 0.0 {
        return if (ma - mb).abs() < 4.0 { 1.0 } else { 0.0 };
    }
    cov / (va * vb).sqrt()
}

const SAME_VIEW: f64 = 0.95;

/// How far the view moved up or down between two greyscale pictures `w`
/// wide: [`horizontal_shift`] on the pictures turned on their side, so
/// positive when the scene moved up, that is the camera tilted down.
pub(crate) fn vertical_shift(a: &[u8], b: &[u8], w: usize) -> (i32, f64) {
    if w == 0 || a.len() != b.len() || !a.len().is_multiple_of(w) {
        return (0, 0.0);
    }
    let h = a.len() / w;
    let turn = |p: &[u8]| -> Vec<u8> { (0..w * h).map(|i| p[(i % h) * w + i / h]).collect() };
    horizontal_shift(&turn(a), &turn(b), h)
}

/// How far the view moved sideways between two greyscale pictures `w` wide:
/// the shift in pixels that lines them up best (positive when the scene moved
/// left, that is the camera turned right) and how well they line up there
/// (correlation, 1 is perfect). Only shifts that leave a quarter of the
/// picture overlapping are tried.
pub(crate) fn horizontal_shift(a: &[u8], b: &[u8], w: usize) -> (i32, f64) {
    if w == 0 || a.len() != b.len() || !a.len().is_multiple_of(w) {
        return (0, 0.0);
    }
    let h = a.len() / w;
    let max = (w * 3 / 4) as i32;
    let mut best = (0, f64::MIN);
    for s in -max..=max {
        let (mut n, mut sa, mut sb) = (0.0, 0.0, 0.0);
        let (mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0);
        for y in 0..h {
            for x in 0..w {
                let x2 = x as i32 - s;
                if x2 < 0 || x2 >= w as i32 {
                    continue;
                }
                let p = f64::from(a[y * w + x]);
                let q = f64::from(b[y * w + x2 as usize]);
                n += 1.0;
                sa += p;
                sb += q;
                saa += p * p;
                sbb += q * q;
                sab += p * q;
            }
        }
        let cov = sab - sa * sb / n;
        let var = (saa - sa * sa / n) * (sbb - sb * sb / n);
        let r = if var > 0.0 { cov / var.sqrt() } else { 0.0 };
        if r > best.1 {
            best = (s, r);
        }
    }
    best
}

/// `seconds` (at most [`MAX_LISTEN_SECS`]) of the camera's sound, as 16 kHz
/// mono WAV with its sizes filled in.
pub async fn record_audio(
    ffmpeg: &str,
    cfg: &CameraConfig,
    seconds: u32,
) -> Result<Vec<u8>, String> {
    let seconds = seconds.clamp(1, MAX_LISTEN_SECS);
    if let Some(dir) = watched_usb(cfg) {
        if let CameraSource::Usb { audio_device, .. } = &cfg.source {
            if audio_device.as_deref().is_none_or(|d| d.trim().is_empty()) {
                return Err(NO_MICROPHONE.into());
            }
        }
        return super::shared::record_audio(&dir, seconds).await;
    }
    let input = audio_input(ffmpeg, cfg).await?;
    let mut args = strings(&["-nostdin"]);
    args.extend(input.args);
    args.extend(audio_output(seconds));
    let timeout = Duration::from_secs(u64::from(seconds)) + GRAB_TIMEOUT;
    let mut wav = run(ffmpeg, &args, timeout, &input.creds, "Listening").await?;
    fix_wav_sizes(&mut wav)?;
    Ok(wav)
}

/// What the camera's stream holds. A USB camera has sound when it has a
/// microphone set.
pub async fn probe(ffprobe: &str, cfg: &CameraConfig) -> Result<CameraCaps, String> {
    let input = video_input(ffprobe, cfg).await?;
    let mut args = strings(&["-show_streams", "-of", "json"]);
    args.extend(input.args);
    let out = run(
        ffprobe,
        &args,
        GRAB_TIMEOUT,
        &input.creds,
        "Probing the camera",
    )
    .await?;
    let mut caps = parse_probe(&String::from_utf8_lossy(&out))?;
    if let CameraSource::Usb { audio_device, .. } = &cfg.source {
        caps.has_audio = audio_device
            .as_deref()
            .is_some_and(|d| !d.trim().is_empty());
    }
    Ok(caps)
}

/// The first picture's size and codec, and whether there is any sound.
pub(crate) fn parse_probe(json: &str) -> Result<CameraCaps, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("ffprobe's answer did not parse: {e}"))?;
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let kind = |s: &serde_json::Value, k: &str| s["codec_type"].as_str() == Some(k);
    let video = streams
        .iter()
        .find(|s| kind(s, "video"))
        .ok_or("The camera sent no picture.")?;
    Ok(CameraCaps {
        has_audio: streams.iter().any(|s| kind(s, "audio")),
        width: video["width"].as_u64().unwrap_or(0) as u32,
        height: video["height"].as_u64().unwrap_or(0) as u32,
        video_codec: video["codec_name"].as_str().unwrap_or("").to_string(),
    })
}

/// Fill in the RIFF and data sizes, which ffmpeg can't go back and write on a
/// pipe.
pub(crate) fn fix_wav_sizes(wav: &mut [u8]) -> Result<(), String> {
    crate::audio::wav_fix_sizes(wav)
        .ok_or_else(|| "The sound from the camera was not a WAV file.".to_string())
}

/// How loud 16-bit PCM WAV is overall, in dBFS (RMS). Silence is -120.
pub(crate) fn level_db(wav: &[u8]) -> f64 {
    let Some(data) = crate::audio::wav_data_start(wav) else {
        return -120.0;
    };
    let samples: Vec<f64> = wav[data..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f64::from(i16::from_le_bytes(*b)))
        .collect();
    if samples.is_empty() {
        return -120.0;
    }
    let rms = (samples.iter().map(|s| s * s).sum::<f64>() / samples.len() as f64).sqrt();
    if rms <= 0.0 {
        return -120.0;
    }
    (20.0 * (rms / 32768.0).log10()).max(-120.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tilt_shows_as_the_scene_shifting_up_or_down() {
        let (w, h) = (20, 40);
        // A scene taller than the picture: the camera sees 40 of its 120 rows.
        let tall: Vec<u8> = (0..w * 120)
            .map(|i| (((i / w) * 53 + (i % w) * 17) % 251) as u8)
            .collect();
        let view = |top: usize| -> Vec<u8> { tall[top * w..(top + h) * w].to_vec() };
        let (s, r) = vertical_shift(&view(10), &view(22), w);
        assert_eq!(s, 12);
        assert!(r > 0.99);
        assert_eq!(vertical_shift(&view(30), &view(25), w).0, -5);
    }

    #[test]
    fn a_turn_shows_as_the_scene_shifting_sideways() {
        let (w, h) = (80, 20);
        // A scene wider than the picture: the camera sees 80 of its 200 columns.
        let wide: Vec<u8> = (0..200 * h)
            .map(|i| (((i % 200) * 53 + (i / 200) * 17) % 251) as u8)
            .collect();
        let view = |left: usize| -> Vec<u8> {
            (0..w * h)
                .map(|i| wide[(i / w) * 200 + left + i % w])
                .collect()
        };
        let (s, r) = horizontal_shift(&view(10), &view(40), w);
        assert_eq!(s, 30);
        assert!(r > 0.99);
        assert_eq!(horizontal_shift(&view(40), &view(25), w).0, -15);
    }

    #[test]
    fn a_view_is_the_same_through_an_exposure_change_and_not_after_a_turn() {
        let n = FINGERPRINT_W * FINGERPRINT_H;
        let scene: Vec<u8> = (0..n).map(|i| ((i * 37) % 200) as u8).collect();
        // The same picture a little brighter: the camera adjusted its exposure.
        let brighter: Vec<u8> = scene.iter().map(|&x| x.saturating_add(30)).collect();
        assert!(same_view(&scene, &brighter));
        // The picture shifted a quarter of the way across: the camera turned.
        let turned: Vec<u8> = (0..n)
            .map(|i| {
                scene
                    [(i / FINGERPRINT_W) * FINGERPRINT_W + (i % FINGERPRINT_W + 16) % FINGERPRINT_W]
            })
            .collect();
        assert!(!same_view(&scene, &turned));
        assert!(same_view(&[9; 4], &[10; 4]));
        assert!(!same_view(&[9; 4], &[90; 4]));
        assert!(!same_view(&scene, &scene[1..]));
    }
    use crate::camera::{CameraPermission, PtzKind, WatcherConfig};
    use crate::video::binaries::{resolve_tool, BinaryOverrides, Tool};

    fn usb(video: &str, audio: Option<&str>) -> CameraConfig {
        CameraConfig {
            id: "c1".into(),
            name: "Desk".into(),
            source: CameraSource::Usb {
                video_device: video.into(),
                audio_device: audio.map(str::to_string),
            },
            permission: CameraPermission::Ask,
            ptz: PtzKind::None,
            onvif: None,
            watcher: WatcherConfig::default(),
            caps: None,
            calibration: None,
            note: None,
            alerts: Default::default(),
        }
    }

    const MJPEG_1080: SnapshotMode = SnapshotMode {
        width: 1920,
        height: 1080,
        mjpeg: true,
    };

    #[test]
    fn usb_inputs_per_platform() {
        assert_eq!(
            usb_video_input(Platform::Linux, "/dev/video0", None),
            ["-f", "v4l2", "-i", "/dev/video0"]
        );
        assert_eq!(
            usb_video_input(Platform::Linux, "/dev/video0", Some(MJPEG_1080)),
            [
                "-f",
                "v4l2",
                "-input_format",
                "mjpeg",
                "-video_size",
                "1920x1080",
                "-i",
                "/dev/video0"
            ]
        );
        assert_eq!(
            usb_video_input(Platform::Mac, "FaceTime HD Camera", None),
            ["-f", "avfoundation", "-i", "FaceTime HD Camera:none"]
        );
        assert_eq!(
            usb_video_input(Platform::Windows, "Integrated Camera", None),
            ["-f", "dshow", "-i", "video=Integrated Camera"]
        );
        assert_eq!(
            usb_video_input(Platform::Windows, "Integrated Camera", Some(MJPEG_1080)),
            [
                "-f",
                "dshow",
                "-vcodec",
                "mjpeg",
                "-video_size",
                "1920x1080",
                "-i",
                "video=Integrated Camera"
            ]
        );
        let raw = SnapshotMode {
            mjpeg: false,
            ..MJPEG_1080
        };
        assert_eq!(
            usb_video_input(Platform::Windows, "LifeCam", Some(raw)),
            [
                "-f",
                "dshow",
                "-video_size",
                "1920x1080",
                "-i",
                "video=LifeCam"
            ]
        );
        assert_eq!(
            usb_audio_input(Platform::Linux, "alsa_input.usb-OBSBOT.mono"),
            ["-f", "pulse", "-i", "alsa_input.usb-OBSBOT.mono"]
        );
        assert_eq!(
            usb_audio_input(Platform::Linux, "hw:2,0"),
            ["-f", "alsa", "-i", "hw:2,0"]
        );
        assert_eq!(
            usb_audio_input(Platform::Mac, "1"),
            ["-f", "avfoundation", "-i", ":1"]
        );
        assert_eq!(
            usb_audio_input(Platform::Windows, "Microphone (OBSBOT)"),
            ["-f", "dshow", "-i", "audio=Microphone (OBSBOT)"]
        );
    }

    #[test]
    fn rtsp_input_uses_tcp_and_a_timeout() {
        assert_eq!(
            rtsp_input("rtsp://cam/ch0"),
            [
                "-rtsp_transport",
                "tcp",
                "-timeout",
                "10000000",
                "-i",
                "rtsp://cam/ch0"
            ]
        );
        let out = snapshot_output(1280, 0);
        assert!(out
            .windows(2)
            .any(|w| w == ["-vf", "scale='min(1280,iw)':-2"]));
        assert!(snapshot_output(1280, 60)
            .windows(2)
            .any(|w| w == ["-vf", "select=gte(n\\,60),scale='min(1280,iw)':-2"]));
        assert_eq!(out.last().map(String::as_str), Some("-"));
        let audio = audio_output(12);
        assert!(audio.windows(2).any(|w| w == ["-t", "12"]));
        assert!(audio.windows(2).any(|w| w == ["-ar", "16000"]));
    }

    #[test]
    fn rtsp_input_private_hides_credentials_from_argv() {
        let (plain, guard) = rtsp_input_private("rtsp://cam/ch0").unwrap();
        assert!(guard.is_none());
        assert_eq!(plain, rtsp_input("rtsp://cam/ch0"));

        let (args, guard) = rtsp_input_private("rtsp://admin:supersecret@cam/ch0").unwrap();
        assert!(guard.is_some());
        assert!(!args.iter().any(|a| a.contains("supersecret")));
        let idx = args.iter().position(|a| a == "-i").unwrap();
        let file = std::path::PathBuf::from(&args[idx + 1]);
        let body = std::fs::read_to_string(&file).unwrap();
        assert!(body.contains("file 'rtsp://admin:supersecret@cam/ch0'"));
        assert!(body.contains("option rtsp_transport tcp"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        drop(guard);
        assert!(!file.exists());
    }

    #[tokio::test]
    async fn a_usb_camera_without_a_mic_says_so() {
        let err = audio_input("ffmpeg", &usb("/dev/video0", None))
            .await
            .err()
            .unwrap();
        assert_eq!(err, NO_MICROPHONE);
        assert!(audio_input("ffmpeg", &usb("/dev/video0", Some("hw:1,0")))
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn the_password_goes_into_the_url_and_never_into_an_error() {
        crate::secrets::seed_for_test("camera:test-inject", "s3cret-pass");
        let cfg = CameraConfig {
            source: CameraSource::Rtsp {
                url: "rtsp://192.168.1.184:554/ch0".into(),
                substream_url: None,
                username: "root".into(),
                password_ref: Some("camera:test-inject".into()),
            },
            ..usb("", None)
        };
        let input = video_input("ffmpeg", &cfg).await.unwrap();
        assert!(!input.args.iter().any(|a| a.contains("s3cret-pass")));
        let idx = input.args.iter().position(|a| a == "-i").unwrap();
        let body = std::fs::read_to_string(&input.args[idx + 1]).unwrap();
        assert!(body.contains("file 'rtsp://root:s3cret-pass@192.168.1.184:554/ch0'"));
        let stderr = "[rtsp @ 0x5] Could not find codec parameters for \
                      rtsp://root:s3cret-pass@192.168.1.184:554/ch0";
        let shown = explain(stderr, &input.creds);
        assert!(!shown.contains("s3cret-pass"), "{shown}");
        assert!(
            explain("method DESCRIBE failed: 401 Unauthorized", &input.creds)
                .contains("user name or password")
        );
        let tagged = "[rtsp @ 0x5640401404] Invalid data found when processing input";
        assert_eq!(explain(tagged, &input.creds), tagged);
    }

    #[tokio::test]
    async fn a_watched_webcam_is_read_from_the_watchers_files() {
        use crate::camera::shared;
        let dir = crate::test_util::temp_dir("camera_watched");
        let cfg = CameraConfig {
            id: "watched-usb".into(),
            ..usb("/dev/video-none", Some("hw:9,0"))
        };
        std::fs::write(
            dir.join(shared::LATEST),
            shared::tests::tiny_jpeg(1920, 1080),
        )
        .unwrap();
        let _guard = shared::register(&cfg.id, &dir);
        // No ffmpeg is run: the device is never opened.
        let jpeg = snapshot("/no/ffmpeg", &cfg, 640).await.unwrap();
        let img = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (640, 360));
        let writer = {
            let dir = dir.to_path_buf();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let wav = shared::wav_from_pcm(&vec![0x40u8; 32_000]);
                std::fs::write(dir.join("seg004.wav"), wav).unwrap();
            })
        };
        let wav = record_audio("/no/ffmpeg", &cfg, 1).await.unwrap();
        writer.await.unwrap();
        assert_eq!(crate::audio::wav_data_start(&wav), Some(44));
        assert_eq!(wav.len(), 44 + 32_000);
        let no_mic = CameraConfig {
            id: "watched-usb".into(),
            ..usb("/dev/video-none", None)
        };
        assert_eq!(
            record_audio("/no/ffmpeg", &no_mic, 1).await.unwrap_err(),
            NO_MICROPHONE
        );
    }

    #[test]
    fn probe_output_is_read() {
        let json = r#"{"streams":[
            {"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080},
            {"index":1,"codec_type":"audio","codec_name":"aac"}]}"#;
        assert_eq!(
            parse_probe(json).unwrap(),
            CameraCaps {
                has_audio: true,
                width: 1920,
                height: 1080,
                video_codec: "h264".into()
            }
        );
        assert!(parse_probe(r#"{"streams":[]}"#).is_err());
    }

    #[test]
    fn level_of_silence_and_full_scale() {
        let mut wav = b"RIFF\xff\xff\xff\xffWAVEfmt \x10\x00\x00\x00".to_vec();
        wav.extend([0u8; 16]);
        wav.extend(b"data\xff\xff\xff\xff");
        let header = wav.len();
        wav.extend([0u8; 200]);
        fix_wav_sizes(&mut wav).unwrap();
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize,
            wav.len() - 8
        );
        assert_eq!(
            u32::from_le_bytes(wav[header - 4..header].try_into().unwrap()),
            200
        );
        assert_eq!(level_db(&wav), -120.0);
        for pair in wav[header..].as_chunks_mut::<2>().0 {
            pair.copy_from_slice(&i16::MAX.to_le_bytes());
        }
        assert!(level_db(&wav) > -0.01);
    }

    /// ffmpeg, if one resolves, for the tests that stand a lavfi source in
    /// for a camera.
    async fn ffmpeg() -> Option<String> {
        resolve_tool(Tool::Ffmpeg, &BinaryOverrides::default())
            .await
            .ok()
    }

    async fn run_lavfi(ffmpeg: &str, input: &[&str], output: Vec<String>) -> Vec<u8> {
        let mut args = strings(&["-nostdin", "-f", "lavfi", "-i"]);
        args.extend(strings(input));
        args.extend(output);
        run(ffmpeg, &args, GRAB_TIMEOUT, &Credentials::default(), "test")
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_snapshot_is_a_jpeg_no_wider_than_asked() {
        let Some(ffmpeg) = ffmpeg().await else {
            eprintln!("skipped: no ffmpeg");
            return;
        };
        let jpeg = run_lavfi(
            &ffmpeg,
            &["testsrc=size=1920x1080:rate=5"],
            snapshot_output(640, 0),
        )
        .await;
        let img = image::load_from_memory(&jpeg).unwrap();
        assert_eq!(&jpeg[..2], b"\xff\xd8");
        assert_eq!((img.width(), img.height()), (640, 360));
    }

    #[tokio::test]
    async fn recorded_sound_is_16k_mono_wav_of_the_asked_length() {
        let Some(ffmpeg) = ffmpeg().await else {
            eprintln!("skipped: no ffmpeg");
            return;
        };
        let mut wav = run_lavfi(
            &ffmpeg,
            &["sine=frequency=440:sample_rate=44100"],
            audio_output(2),
        )
        .await;
        fix_wav_sizes(&mut wav).unwrap();
        let data = crate::audio::wav_data_start(&wav).unwrap();
        // fmt: mono, 16 kHz, 16-bit.
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16);
        let len = u32::from_le_bytes(wav[data - 4..data].try_into().unwrap()) as usize;
        assert_eq!(len, wav.len() - data);
        assert_eq!(len, 2 * 16_000 * 2);
        // lavfi's sine is at 1/8 of full scale: about -21 dBFS RMS.
        let level = level_db(&wav);
        assert!((-24.0..-18.0).contains(&level), "{level}");
    }

    #[tokio::test]
    async fn a_stream_without_sound_has_no_microphone() {
        let Some(ffmpeg) = ffmpeg().await else {
            eprintln!("skipped: no ffmpeg");
            return;
        };
        let mut args = strings(&["-nostdin", "-f", "lavfi", "-i", "testsrc"]);
        args.extend(audio_output(1));
        let err = run(
            &ffmpeg,
            &args,
            GRAB_TIMEOUT,
            &Credentials::default(),
            "Listening",
        )
        .await
        .unwrap_err();
        assert!(err.contains(NO_MICROPHONE), "{err}");
    }

    #[tokio::test]
    async fn a_probe_reads_the_picture_size() {
        let Ok(ffprobe) = resolve_tool(Tool::Ffprobe, &BinaryOverrides::default()).await else {
            eprintln!("skipped: no ffprobe");
            return;
        };
        let args = strings(&[
            "-show_streams",
            "-of",
            "json",
            "-f",
            "lavfi",
            "-i",
            "testsrc",
        ]);
        let out = run(
            &ffprobe,
            &args,
            GRAB_TIMEOUT,
            &Credentials::default(),
            "probe",
        )
        .await
        .unwrap();
        let caps = parse_probe(&String::from_utf8_lossy(&out)).unwrap();
        assert_eq!((caps.width, caps.height, caps.has_audio), (320, 240, false));
    }
}
