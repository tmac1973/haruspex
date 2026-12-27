//! Constant listening: the mic stays open, speech is split into phrases at
//! pauses (earshot), and each phrase is turned into text ([`crate::stt`]) in
//! order. Everything goes out as `voice://listen` events; audio never
//! crosses IPC.

use crate::audio::{
    encode_wav, open_input_stream, MicGuard, MicLock, MicUser, WHISPER_SAMPLE_RATE,
};
use crate::audio_line::{Line, Watch, LOOK};
use crate::stt::{SpeechLease, SpeechModel};
use crate::sync_util::LockExt;
use crate::tts::TtsEngine;
use haruspex_services::voice::resample::StreamResampler;
use haruspex_services::voice::segmenter::{Segmenter, FRAME};
use haruspex_services::voice::silence::Silence;
use haruspex_services::voice::Detector;
use log::{info, warn};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

const EVENT: &str = "voice://listen";
/// No phrase for this long and listening stops by itself.
const IDLE_STOP: Duration = Duration::from_secs(300);
/// After audio stops playing, keep ignoring the mic this long (room echo).
const HOLD_TAIL: Duration = Duration::from_millis(400);
/// Mic chunks waiting for the worker; more than this and new ones are dropped.
const CHUNK_QUEUE: usize = 64;

/// Why listening ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub enum StopReason {
    User,
    Idle,
    Device,
}

/// What the listener tells the webviews. Every event names its session so
/// each window acts only on the one it started.
#[derive(Clone, Debug, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum ListenEvent {
    Started {
        session: u32,
    },
    Paused {
        session: u32,
        paused: bool,
    },
    PhraseQueued {
        session: u32,
        seq: u32,
    },
    Phrase {
        session: u32,
        seq: u32,
        text: String,
    },
    Error {
        session: u32,
        message: String,
    },
    /// Whisper took over from Cohere's Nano, and why.
    Notice {
        session: u32,
        message: String,
    },
    /// The microphone sends no sound at all, so it may be muted. It comes once,
    /// until sound has come back, and never while listening is paused.
    NoSound {
        session: u32,
    },
    Stopped {
        session: u32,
        reason: StopReason,
    },
}

fn emit(app: &AppHandle, evt: ListenEvent) {
    let _ = app.emit(EVENT, evt);
}

struct ActiveListen {
    session: u32,
    stop: Arc<AtomicBool>,
    hold: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    // Dropped after the worker is told to stop: the stream first (no more
    // callbacks), then the mic lock.
    _stream: cpal::Stream,
    _guard: MicGuard,
}

pub struct VoiceListener {
    active: Mutex<Option<ActiveListen>>,
    next_session: AtomicU32,
}

impl VoiceListener {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
            next_session: AtomicU32::new(1),
        }
    }

    /// Take the active session if it is `session`; the worker ends its own
    /// session this way (it can't join itself, so its handle is detached).
    fn clear_if(&self, session: u32) -> bool {
        let mut active = self.active.lock_or_recover();
        if active.as_ref().is_some_and(|a| a.session == session) {
            if let Some(mut a) = active.take() {
                a.stop.store(true, Ordering::SeqCst);
                a.worker.take();
            }
            true
        } else {
            false
        }
    }
}

/// Pause / echo-tail / idle-timeout state machine for [`Worker::run`].
struct HoldState {
    held: bool,
    tail_until: Option<Instant>,
    last_activity: Instant,
}

struct HoldStep {
    paused_event: Option<bool>,
    reset_audio: bool,
    suppress_audio: bool,
    idle_expired: bool,
}

impl HoldState {
    fn new(now: Instant) -> Self {
        Self {
            held: false,
            tail_until: None,
            last_activity: now,
        }
    }

    fn note_activity(&mut self, now: Instant) {
        self.last_activity = now;
    }

    fn step(&mut self, want_hold: bool, now: Instant) -> HoldStep {
        let mut paused_event = None;
        let mut reset_audio = false;

        if want_hold && !self.held {
            self.held = true;
            self.tail_until = None;
            reset_audio = true;
            paused_event = Some(true);
        } else if !want_hold && self.held {
            self.held = false;
            self.tail_until = Some(now + HOLD_TAIL);
        }
        if self.tail_until.is_some_and(|t| now >= t) {
            self.tail_until = None;
            paused_event = Some(false);
        }
        let suppress_audio = self.held || self.tail_until.is_some();
        if suppress_audio {
            self.last_activity = now;
        }
        let idle_expired = now.saturating_duration_since(self.last_activity) >= IDLE_STOP;

        HoldStep {
            paused_event,
            reset_audio,
            suppress_audio,
            idle_expired,
        }
    }
}

/// The microphone's next audio, or none when a [`LOOK`] passes without any.
/// Fails when the microphone is lost.
fn hear(rx: &Receiver<Vec<f32>>, mic: &mut Watch) -> Result<Option<Vec<f32>>, StopReason> {
    match rx.recv_timeout(LOOK) {
        Ok(chunk) => Ok(Some(chunk)),
        Err(RecvTimeoutError::Timeout) if !mic.is_lost() => Ok(None),
        // Disconnected: an unplugged microphone ends cpal's thread, and the
        // sender with it. Closing the stream does too, but then the session is
        // over already.
        Err(_) => Err(StopReason::Device),
    }
}

/// Everything the worker thread needs.
struct Worker {
    app: AppHandle,
    session: u32,
    rx: Receiver<Vec<f32>>,
    native_rate: u32,
    stop: Arc<AtomicBool>,
    hold: Arc<AtomicBool>,
    mic: Watch,
    phrases: UnboundedSender<(u32, Vec<f32>)>,
}

impl Worker {
    fn end(&self, reason: StopReason) {
        if self.app.state::<VoiceListener>().clear_if(self.session) {
            info!("Constant listening stopped: {reason:?}");
            emit(
                &self.app,
                ListenEvent::Stopped {
                    session: self.session,
                    reason,
                },
            );
        }
    }

    fn run(mut self) {
        let mut resampler = StreamResampler::new(self.native_rate, WHISPER_SAMPLE_RATE);
        let mut detector = Detector::default_boxed();
        let mut segmenter = Segmenter::default();
        let mut silence = Silence::new(self.native_rate);
        let mut pending: Vec<f32> = Vec::new();
        let mut hold_state = HoldState::new(Instant::now());
        let mut seq: u32 = 0;
        let mut frame = [0f32; FRAME];

        loop {
            if self.stop.load(Ordering::SeqCst) {
                return;
            }

            let want_hold =
                self.hold.load(Ordering::SeqCst) || self.app.state::<TtsEngine>().is_playing();
            let step = hold_state.step(want_hold, Instant::now());
            if step.reset_audio {
                segmenter.reset();
                detector.reset();
                pending.clear();
                silence.start_over();
            }
            if let Some(paused) = step.paused_event {
                emit(
                    &self.app,
                    ListenEvent::Paused {
                        session: self.session,
                        paused,
                    },
                );
            }
            if step.idle_expired {
                return self.end(StopReason::Idle);
            }

            let chunk = match hear(&self.rx, &mut self.mic) {
                Ok(Some(chunk)) => chunk,
                Ok(None) => continue,
                Err(reason) => return self.end(reason),
            };
            if step.suppress_audio {
                continue;
            }
            if silence.hears(&chunk) {
                info!("Constant listening: the microphone sends no sound");
                let session = self.session;
                emit(&self.app, ListenEvent::NoSound { session });
            }

            resampler.push(&chunk, &mut pending);
            let mut used = 0;
            while pending.len() - used >= FRAME {
                for (dst, src) in frame.iter_mut().zip(&pending[used..used + FRAME]) {
                    *dst = src.clamp(-1.0, 1.0);
                }
                used += FRAME;
                let score = detector.predict_f32(&frame);
                if let Some(phrase) = segmenter.push(&frame, score) {
                    seq += 1;
                    hold_state.note_activity(Instant::now());
                    emit(
                        &self.app,
                        ListenEvent::PhraseQueued {
                            session: self.session,
                            seq,
                        },
                    );
                    let _ = self.phrases.send((seq, phrase));
                }
            }
            pending.drain(..used);
        }
    }
}

/// Transcribe phrases one at a time, so their text comes out in order. The
/// lease keeps the speech model up until listening ends.
fn spawn_transcriber(
    app: AppHandle,
    session: u32,
    lease: SpeechLease,
) -> UnboundedSender<(u32, Vec<f32>)> {
    let (tx, mut rx) = unbounded_channel::<(u32, Vec<f32>)>();
    tauri::async_runtime::spawn(async move {
        // `speech_to_text_ready` has told the page this one.
        let mut told = lease.notice().await;
        while let Some((seq, samples)) = rx.recv().await {
            let heard = match encode_wav(&samples, WHISPER_SAMPLE_RATE) {
                Ok(wav) => lease.transcribe(wav).await,
                Err(message) => Err(message),
            };
            let evt = match heard {
                Ok(heard) => {
                    if let Some(message) = heard.notice.clone().filter(|_| told != heard.notice) {
                        emit(&app, ListenEvent::Notice { session, message });
                    }
                    told = heard.notice;
                    ListenEvent::Phrase {
                        session,
                        seq,
                        text: heard.text,
                    }
                }
                Err(message) => ListenEvent::Error { session, message },
            };
            // A failed phrase still settles its place in the queue.
            if let ListenEvent::Error { .. } = evt {
                emit(
                    &app,
                    ListenEvent::Phrase {
                        session,
                        seq,
                        text: String::new(),
                    },
                );
            }
            emit(&app, evt);
        }
    });
    tx
}

/// Open the mic and start listening; returns the session id.
#[tauri::command]
pub async fn voice_listen_start(
    app: AppHandle,
    listener: tauri::State<'_, VoiceListener>,
    mic: tauri::State<'_, MicLock>,
    device_name: Option<String>,
    model: SpeechModel,
    language: String,
) -> Result<u32, String> {
    let lease = crate::stt::lease(&app, model, language).await?;
    if listener.active.lock_or_recover().is_some() {
        return Err("Already listening".into());
    }
    let guard = mic.try_take(MicUser::Listening)?;

    let (tx, rx) = sync_channel::<Vec<f32>>(CHUNK_QUEUE);
    let line = Arc::new(Line::default());
    let (heard, failed) = (line.clone(), line.clone());
    let mut last_drop_warn: Option<Instant> = None;
    let (stream, native_rate) = open_input_stream(
        device_name.as_deref(),
        move |mono| {
            heard.sound();
            if let Err(TrySendError::Full(_)) = tx.try_send(mono.to_vec()) {
                if last_drop_warn.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                    warn!("Constant listening is falling behind; dropping mic audio");
                    last_drop_warn = Some(Instant::now());
                }
            }
        },
        move |err| {
            // Windows says this when another microphone becomes the default,
            // and the old one is still heard. Where it isn't, it is lost
            // because it is silent.
            if err.kind() != cpal::ErrorKind::StreamInvalidated {
                failed.error(err);
            }
        },
    )?;

    let session = listener.next_session.fetch_add(1, Ordering::SeqCst);
    let stop = Arc::new(AtomicBool::new(false));
    let hold = Arc::new(AtomicBool::new(false));
    let worker = Worker {
        app: app.clone(),
        session,
        rx,
        native_rate,
        stop: stop.clone(),
        hold: hold.clone(),
        mic: Watch::new(line),
        phrases: spawn_transcriber(app.clone(), session, lease),
    };
    let handle = std::thread::Builder::new()
        .name("voice-listen".into())
        .spawn(move || worker.run())
        .map_err(|e| format!("Couldn't start listening: {e}"))?;

    *listener.active.lock_or_recover() = Some(ActiveListen {
        session,
        stop,
        hold,
        worker: Some(handle),
        _stream: stream,
        _guard: guard,
    });
    info!("Constant listening started (session {session}, {native_rate} Hz)");
    emit(&app, ListenEvent::Started { session });
    Ok(session)
}

/// Stop listening and let the mic go. Does nothing when not listening.
#[tauri::command]
pub async fn voice_listen_stop(
    app: AppHandle,
    listener: tauri::State<'_, VoiceListener>,
) -> Result<(), String> {
    let Some(mut active) = listener.active.lock_or_recover().take() else {
        return Ok(());
    };
    active.stop.store(true, Ordering::SeqCst);
    let session = active.session;
    let worker = active.worker.take();
    drop(active);
    if let Some(worker) = worker {
        let _ = tauri::async_runtime::spawn_blocking(move || worker.join()).await;
    }
    info!("Constant listening stopped by the user");
    emit(
        &app,
        ListenEvent::Stopped {
            session,
            reason: StopReason::User,
        },
    );
    Ok(())
}

/// Hold listening while the page plays audio or video (`true`), or let it
/// carry on (`false`). Read-aloud holds it without this.
#[tauri::command]
pub fn voice_listen_hold(listener: tauri::State<'_, VoiceListener>, hold: bool) {
    if let Some(active) = listener.active.lock_or_recover().as_ref() {
        active.hold.store(hold, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_serialize_with_a_type_tag() {
        let evt = ListenEvent::Phrase {
            session: 3,
            seq: 2,
            text: "hi".into(),
        };
        assert_eq!(
            serde_json::to_value(&evt).unwrap(),
            serde_json::json!({ "type": "Phrase", "session": 3, "seq": 2, "text": "hi" })
        );
        let stopped = ListenEvent::Stopped {
            session: 1,
            reason: StopReason::Idle,
        };
        assert_eq!(
            serde_json::to_value(&stopped).unwrap()["reason"],
            serde_json::json!("Idle")
        );
        assert_eq!(
            serde_json::to_value(ListenEvent::Started { session: 2 }).unwrap(),
            serde_json::json!({ "type": "Started", "session": 2 })
        );
        assert_eq!(
            serde_json::to_value(ListenEvent::Paused {
                session: 2,
                paused: true
            })
            .unwrap(),
            serde_json::json!({ "type": "Paused", "session": 2, "paused": true })
        );
        assert_eq!(
            serde_json::to_value(ListenEvent::Error {
                session: 2,
                message: "boom".into()
            })
            .unwrap(),
            serde_json::json!({ "type": "Error", "session": 2, "message": "boom" })
        );
        assert_eq!(
            serde_json::to_value(ListenEvent::Notice {
                session: 2,
                message: "whisper".into()
            })
            .unwrap(),
            serde_json::json!({ "type": "Notice", "session": 2, "message": "whisper" })
        );
        assert_eq!(
            serde_json::to_value(ListenEvent::NoSound { session: 2 }).unwrap(),
            serde_json::json!({ "type": "NoSound", "session": 2 })
        );
    }

    #[test]
    fn a_microphone_that_is_lost_ends_listening() {
        let (tx, rx) = sync_channel(CHUNK_QUEUE);
        let line = Arc::new(Line::default());
        let mut mic = Watch::new(line.clone());
        line.sound();
        tx.send(vec![0.5]).unwrap();
        assert_eq!(hear(&rx, &mut mic), Ok(Some(vec![0.5])));
        assert_eq!(hear(&rx, &mut mic), Ok(None));

        // PipeWire stopped: one error without end, and the stream stays.
        for _ in 0..20 {
            line.error(&cpal::Error::new(cpal::ErrorKind::BackendError));
        }
        assert_eq!(hear(&rx, &mut mic), Err(StopReason::Device));

        // Unplugged: the stream's thread is gone. What it heard still counts.
        let mut mic = Watch::new(Arc::default());
        tx.send(vec![0.25]).unwrap();
        drop(tx);
        assert_eq!(hear(&rx, &mut mic), Ok(Some(vec![0.25])));
        assert_eq!(hear(&rx, &mut mic), Err(StopReason::Device));
    }

    #[test]
    fn hold_state_pauses_keeps_echo_tail_and_resumes_after_tail() {
        let t0 = Instant::now();
        let mut hs = HoldState::new(t0);

        let s1 = hs.step(true, t0);
        assert_eq!(s1.paused_event, Some(true));
        assert!(s1.reset_audio);
        assert!(s1.suppress_audio);
        assert!(!s1.idle_expired);

        // Staying held does not re-emit Paused or reset audio again.
        let s2 = hs.step(true, t0 + Duration::from_secs(10));
        assert_eq!(s2.paused_event, None);
        assert!(!s2.reset_audio);
        assert!(s2.suppress_audio);

        // Releasing hold enters the echo tail; audio remains suppressed until HOLD_TAIL passes.
        let t_release = t0 + Duration::from_secs(11);
        let s3 = hs.step(false, t_release);
        assert_eq!(s3.paused_event, None);
        assert!(s3.suppress_audio);

        let s4 = hs.step(false, t_release + Duration::from_millis(200));
        assert_eq!(s4.paused_event, None);
        assert!(s4.suppress_audio);

        // Once HOLD_TAIL elapses, Paused(false) is emitted and audio resumes.
        let s5 = hs.step(false, t_release + HOLD_TAIL);
        assert_eq!(s5.paused_event, Some(false));
        assert!(!s5.suppress_audio);
    }

    #[test]
    fn hold_state_expires_after_idle_stop_unless_activity_or_hold_refreshes_it() {
        let t0 = Instant::now();
        let mut hs = HoldState::new(t0);

        assert!(
            !hs.step(false, t0 + IDLE_STOP - Duration::from_secs(1))
                .idle_expired
        );

        // Phrase activity pushes the idle deadline forward.
        let t_act = t0 + IDLE_STOP - Duration::from_secs(1);
        hs.note_activity(t_act);
        assert!(!hs.step(false, t_act + Duration::from_secs(10)).idle_expired);

        // Reaching IDLE_STOP without activity triggers idle expiry.
        assert!(hs.step(false, t_act + IDLE_STOP).idle_expired);

        // Being held refreshes last_activity so a long TTS read-aloud never triggers idle stop.
        let mut hs2 = HoldState::new(t0);
        assert!(
            !hs2.step(true, t0 + IDLE_STOP + Duration::from_secs(60))
                .idle_expired
        );
    }

    #[test]
    fn listener_clear_if_returns_false_when_idle() {
        let listener = VoiceListener::new();
        assert!(!listener.clear_if(1));
    }
}
