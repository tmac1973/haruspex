//! Voice input against stand-ins: a small HTTP server for Nano, which notes
//! what it is asked, and one for whisper. No model runs and nothing is
//! downloaded.

use super::*;
use crate::proxy::ProxyConfig;
use crate::test_util::{temp_dir, TestDir};
use crate::voice::test_room;
use crate::whisper::VideoWhisper;
use axum::body::Bytes;
use axum::routing::post;
use haruspex_core::events::EventBus;
use std::collections::VecDeque;

/// How one start of the stand-in Nano goes.
#[derive(Clone, Copy, PartialEq)]
enum Start {
    Works,
    /// The same, but "no words" was nearly as likely as each word.
    Guesses,
    /// Up, but every request finds it dead.
    Dies,
    Fails,
}

/// What the stand-ins saw.
#[derive(Default)]
struct Seen {
    starts: usize,
    /// Each request's `language`, and its seconds of sound.
    asked: Vec<(Option<String>, f64)>,
    running: Vec<Arc<Mutex<SidecarStatus>>>,
}

type Notes = Arc<std::sync::Mutex<Seen>>;

/// What `/v1/chat/completions` answers when Nano writes `tokens`: each with
/// its likelihood, and before that "no words" with `none`.
fn answer(none: f32, tokens: &[(&str, f32)]) -> serde_json::Value {
    let token = |token: &str, p: f32| serde_json::json!({ "token": token, "logprob": p.ln() });
    let mut content: Vec<_> = tokens.iter().map(|(t, p)| token(t, *p)).collect();
    content[0]["top_logprobs"] = [&content[0], &token(" ", none), &token(" Um", 0.01)]
        .into_iter()
        .cloned()
        .collect();
    let text: String = tokens.iter().map(|(t, _)| *t).collect();
    serde_json::json!({ "choices": [{ "message": { "content": text }, "logprobs": { "content": content } }] })
}

/// The value of `name` in a multipart body.
fn field(body: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    let (_, rest) = text.split_once(&format!("name=\"{name}\"\r\n\r\n"))?;
    Some(rest.split("\r\n").next()?.to_string())
}

/// Serve `app` on a port of its own.
async fn serve(app: axum::Router) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

/// A Nano that answers its first request "one", its second "two", and so on.
/// "No words" has the likelihood `none`.
async fn working_nano(notes: Notes, none: f32) -> u16 {
    let hear = move |axum::Json(body): axum::Json<serde_json::Value>| async move {
        assert_eq!(body["temperature"], 0);
        let messages = body["messages"].as_array().unwrap();
        let sound = &messages.last().unwrap()["content"][0]["input_audio"];
        assert_eq!(sound["format"], "wav");
        let wav = BASE64.decode(sound["data"].as_str().unwrap()).unwrap();
        let language = (messages.len() == 2).then(|| {
            let task = messages[0]["content"].as_str().unwrap();
            let task = task.strip_prefix("<|verbatim|><|").unwrap();
            task.strip_suffix("|>").unwrap().to_string()
        });
        let mut seen = notes.lock().unwrap();
        seen.asked.push((language, crate::wav::wav_seconds(&wav)));
        let words = [" one", " two", " three", " four", " five", " six", " seven"];
        let word = words[seen.asked.len() - 1];
        axum::Json(answer(none, &[(word, 0.6), (" ", 0.9), ("", 1.0)]))
    };
    serve(axum::Router::new().route("/v1/chat/completions", post(hear))).await
}

/// A server that hangs up on everyone.
async fn dead_nano() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { while listener.accept().await.is_ok() {} });
    port
}

/// Voice input on stand-ins, with the models that `files` names on disk.
struct Rig {
    stt: SpeechToText,
    transcriber: Transcriber,
    models: ModelManager,
    notes: Notes,
    /// The language whisper was asked for, each time.
    whisper_asked: Arc<std::sync::Mutex<Vec<String>>>,
    _dir: TestDir,
}

const NANO: [&str; 2] = [
    "speech/cohere-nano/cohere-transcribe-2.0-nano-Q8_0.gguf",
    "speech/cohere-nano/mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf",
];
const TURBO: &str = "whisper/ggml-large-v3-turbo.bin";
const BASE: &str = "whisper/ggml-base.en.bin";

async fn rig(starts: &[Start], files: &[&str]) -> Rig {
    let dir = temp_dir("stt");
    for file in files {
        let path = dir.join("models").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    }
    let models = ModelManager::new_in(&dir, EventBus::default());
    // Nobody listens there, so a download fails at once and asks nobody.
    models
        .set_proxy(Some(ProxyConfig {
            mode: "manual".into(),
            url: "http://127.0.0.1:1".into(),
            ..Default::default()
        }))
        .await;

    let notes = Notes::default();
    let plan = Arc::new(std::sync::Mutex::new(VecDeque::from(starts.to_vec())));
    let seen = notes.clone();
    let start: Starter = Box::new(move |_, _, _| {
        let how = plan.lock().unwrap().pop_front().unwrap_or(Start::Works);
        let notes = seen.clone();
        Box::pin(async move {
            notes.lock().unwrap().starts += 1;
            let port = match how {
                Start::Works => working_nano(notes.clone(), 0.001).await,
                Start::Guesses => working_nano(notes.clone(), 0.3).await,
                Start::Dies => dead_nano().await,
                Start::Fails => return Err("no such program".into()),
            };
            let status = Arc::new(Mutex::new(SidecarStatus::Ready));
            notes.lock().unwrap().running.push(status.clone());
            Ok(Started {
                url: base_url(port),
                status,
                child: None,
            })
        })
    });

    let whisper_asked = Arc::<std::sync::Mutex<Vec<String>>>::default();
    let asked = whisper_asked.clone();
    let hear = move |body: Bytes| async move {
        asked
            .lock()
            .unwrap()
            .push(field(&body, "language").unwrap());
        axum::Json(serde_json::json!({ "text": "whisper heard it",
            "segments": [{ "start": 0.0, "end": 1.0, "text": " whisper heard it" }] }))
    };
    let port = serve(axum::Router::new().route("/inference", post(hear))).await;
    let models_dir = models.models_dir().to_path_buf();
    let model = crate::video::transcribe::model_for(&models_dir).unwrap_or_default();
    let transcriber = Transcriber {
        sidecars: SidecarHost::default(),
        whisper: VideoWhisper(Arc::new(WhisperServer::stand_in(port, &model))),
        models_dir,
        fetch_model: Arc::new(|| Box::pin(async { Err("not in this test".into()) })),
    };
    let stt = SpeechToText::with(
        NanoServer::new(start),
        WhisperServer::stand_in(port, &model),
    );
    Rig {
        stt,
        transcriber,
        models,
        notes,
        whisper_asked,
        _dir: dir,
    }
}

fn wants(language: &str) -> Wants {
    Wants {
        model: SpeechModel::Nano,
        language: language.into(),
        mic: Mic::Here,
    }
}

impl Rig {
    async fn lease(&self, wants: Wants) -> Result<SpeechLease, String> {
        let host = SpeechHost {
            transcriber: &self.transcriber,
            models: &self.models,
            progress: &|_| {},
        };
        self.stt.lease(&host, wants).await
    }

    fn languages(&self) -> Vec<Option<String>> {
        let seen = self.notes.lock().unwrap();
        seen.asked.iter().map(|(l, _)| l.clone()).collect()
    }

    fn starts(&self) -> usize {
        self.notes.lock().unwrap().starts
    }
}

/// "No, use the other file."
fn sentence() -> Vec<u8> {
    test_room::CLIPS[1].1.to_vec()
}

fn said(text: &str) -> Heard {
    Heard {
        text: text.into(),
        notice: None,
    }
}

#[tokio::test]
async fn silence_is_nothing_and_nano_is_not_asked() {
    let rig = rig(&[], &NANO).await;
    let lease = rig.lease(wants("en")).await.unwrap();
    let silence = wav_of(&vec![0.0; 2 * RATE as usize]);
    assert_eq!(lease.transcribe(silence).await.unwrap(), said(""));
    assert!(rig.languages().is_empty());
    assert!(lease.transcribe(b"no wav".to_vec()).await.is_err());
}

#[tokio::test]
async fn a_word_that_nano_only_guesses_is_nothing() {
    let rig = rig(&[Start::Guesses], &NANO).await;
    let lease = rig.lease(wants("en")).await.unwrap();
    assert_eq!(lease.transcribe(sentence()).await.unwrap(), said(""));
    assert_eq!(rig.languages().len(), 1);
}

fn guessed(answer: serde_json::Value, language: Option<&str>) -> bool {
    let mut answer: Answer = serde_json::from_value(answer).unwrap();
    let tokens = answer.choices.remove(0).logprobs.unwrap();
    tokens.are_a_guess(language)
}

#[test]
fn only_a_few_unlikely_words_are_a_guess() {
    let guess = |none, tokens: &[(&str, f32)]| {
        let answer = answer(none, tokens);
        guessed(answer, Some("en"))
    };
    // As Nano answered sneezes, a "Yeah." that somebody said, and nothing.
    let yeah = [(" Yeah", 0.39), (".", 0.9), ("", 1.0)];
    let twice = [
        (" Yeah", 0.33),
        (",", 0.5),
        (" yeah", 0.9),
        (".", 0.9),
        ("", 1.0),
    ];
    assert!(guess(0.12, &yeah));
    assert!(guess(0.17, &twice));
    assert!(!guess(0.007, &[(" Yeah", 0.64), (".", 0.9), ("", 1.0)]));
    assert!(guess(0.9, &[(" ", 0.9), ("", 1.0)]));
    // A sentence that began with a cough.
    let long = [(" No", 0.3); 10];
    assert!(!guess(0.3, &long));
    let silent: Tokens = serde_json::from_str(r#"{ "content": [] }"#).unwrap();
    assert!(!silent.are_a_guess(None));
}

/// As Nano answered recordings in Chinese and Japanese, and coughs.
#[test]
fn a_phrase_that_begins_with_a_blank_is_judged_by_what_follows_it() {
    // The blank, the word behind it, and an end in the place of that word.
    let phrase = |blank: f32, word: (&str, f32), end: f32| {
        let mut said = answer(blank, &[(" ", blank), word, ("。", 0.9), ("", 1.0)]);
        let second = &mut said["choices"][0]["logprobs"]["content"][1];
        let others = [
            serde_json::json!({ "token": second["token"], "logprob": second["logprob"] }),
            serde_json::json!({ "token": "", "logprob": end.ln() }),
        ];
        second["top_logprobs"] = others.into_iter().collect();
        said
    };
    for language in [Some("zh"), Some("ja"), None] {
        assert!(!guessed(phrase(1.0, ("北京", 0.99), 1e-6), language));
        assert!(!guessed(phrase(0.89, ("東京", 0.98), 1e-6), language));
        assert!(!guessed(phrase(0.98, ("不是", 0.58), 0.004), language));
        // A phrase it wasn't sure of, and a cough.
        assert!(guessed(phrase(0.97, ("啊", 0.63), 0.13), language));
        assert!(guessed(phrase(0.61, ("ふ", 0.41), 0.16), language));
        // Nothing but blanks.
        assert!(guessed(answer(0.9, &[(" ", 0.9), ("", 1.0)]), language));
    }
}

#[test]
fn beside_a_chinese_or_japanese_word_a_blank_may_begin_other_words() {
    let un = || answer(0.10, &[(" う", 0.68), ("ん", 0.9), ("。", 0.9), ("", 1.0)]);
    let i_agree = || {
        answer(
            0.21,
            &[(" 我", 0.79), ("同意", 0.9), ("。", 0.9), ("", 1.0)],
        )
    };
    assert!(!guessed(un(), None));
    assert!(!guessed(i_agree(), None));
    assert!(!guessed(i_agree(), Some("zh")));
    // Coughs are often written down as "うん。" when Japanese is named.
    assert!(guessed(un(), Some("ja")));
    // An end is "no words" in any language.
    let mut ends = un();
    ends["choices"][0]["logprobs"]["content"][0]["top_logprobs"][1]["token"] = "".into();
    assert!(guessed(ends, None));
    // In other writing a blank begins nothing.
    let oh = || answer(0.10, &[(" Oh", 0.68), (".", 0.9), ("", 1.0)]);
    assert!(guessed(oh(), None) && guessed(oh(), Some("en")));
}

#[tokio::test]
async fn the_language_is_named_unless_it_is_to_be_found_out() {
    let rig = rig(&[], &NANO).await;
    // Two people at once, each with a language of their own.
    let french = rig.lease(wants("fr")).await.unwrap();
    let german = rig.lease(wants("de")).await.unwrap();
    let detect = rig.lease(wants("auto")).await.unwrap();
    for lease in [&french, &german, &detect, &french] {
        lease.transcribe(sentence()).await.unwrap();
    }
    let named = |l: &str| Some(l.to_string());
    assert_eq!(
        rig.languages(),
        [named("fr"), named("de"), None, named("fr")]
    );
    assert_eq!(rig.starts(), 1);
}

#[tokio::test]
async fn a_long_recording_is_heard_in_pieces_and_joined_in_order() {
    let rig = rig(&[], &NANO).await;
    let lease = rig.lease(wants("en")).await.unwrap();
    let mut all = Vec::new();
    while all.len() < 100 * RATE as usize {
        all.extend(test_room::samples(&sentence()));
        all.extend(vec![0.0; RATE as usize / 2]);
    }
    let heard = lease.transcribe(wav_of(&all)).await.unwrap();
    let asked = rig.notes.lock().unwrap().asked.clone();
    assert!(asked.len() >= 4 && asked.iter().all(|(_, s)| *s <= 28.1));
    let words = ["one", "two", "three", "four", "five", "six", "seven"];
    assert_eq!(heard, said(&words[..asked.len()].join(" ")));
    let total: f64 = asked.iter().map(|(_, s)| s).sum();
    assert!((total - all.len() as f64 / f64::from(RATE)).abs() < 0.1);
}

#[tokio::test]
async fn after_one_crash_the_phrase_in_flight_still_arrives() {
    let rig = rig(&[Start::Dies, Start::Works], &[NANO[0], NANO[1], TURBO]).await;
    let lease = rig.lease(wants("en")).await.unwrap();
    assert_eq!(lease.transcribe(sentence()).await.unwrap(), said("one"));
    assert_eq!(lease.transcribe(sentence()).await.unwrap(), said("two"));
    assert_eq!(rig.starts(), 2);
    assert!(rig.whisper_asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn after_a_second_crash_whisper_hears_the_rest() {
    let rig = rig(&[Start::Dies, Start::Dies], &[NANO[0], NANO[1], TURBO]).await;
    let lease = rig.lease(wants("fr")).await.unwrap();
    assert_eq!(lease.notice().await, None);
    for _ in 0..2 {
        let heard = lease.transcribe(sentence()).await.unwrap();
        assert_eq!(heard.text, "whisper heard it");
        assert_eq!(
            heard.notice.as_deref(),
            Some("Cohere Nano stopped working, so voice input uses Whisper large-v3-turbo.")
        );
    }
    assert_eq!(rig.starts(), 2);
    // whisper finds the language out, whatever is set for Nano.
    assert_eq!(*rig.whisper_asked.lock().unwrap(), ["auto", "auto"]);
}

#[tokio::test]
async fn a_conversation_is_told_once_that_whisper_took_over() {
    let told = Arc::<std::sync::Mutex<Vec<String>>>::default();
    let hear = |lease| {
        let told = told.clone();
        ConversationSpeech::new(lease, move |notice| told.lock().unwrap().push(notice))
    };
    let files = [NANO[0], NANO[1], TURBO];
    let dies = rig(&[Start::Dies, Start::Dies], &files).await;
    let speech = hear(dies.lease(wants("en")).await.unwrap()).await;
    for _ in 0..2 {
        let text = speech.transcribe(sentence()).await;
        assert_eq!(text.as_deref(), Ok("whisper heard it"));
    }
    assert_eq!(told.lock().unwrap().len(), 1);

    // Whisper stood in from the start, which the page knows.
    let fails = rig(&[Start::Fails], &files).await;
    let speech = hear(fails.lease(wants("en")).await.unwrap()).await;
    speech.transcribe(sentence()).await.unwrap();
    assert_eq!(told.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn with_no_download_a_whisper_on_disk_hears() {
    let rig = rig(&[], &[TURBO, BASE]).await;
    let mut browser = wants("fr");
    browser.mic = Mic::Browser;
    for wants in [wants("fr"), browser] {
        let lease = rig.lease(wants).await.unwrap();
        let heard = lease.transcribe(sentence()).await.unwrap();
        assert_eq!(heard.text, "whisper heard it");
        assert_eq!(heard.notice, lease.notice().await);
        assert_eq!(
            heard.notice.as_deref(),
            Some("Cohere Nano couldn't be downloaded, so voice input uses Whisper large-v3-turbo.")
        );
    }
    assert_eq!(rig.starts(), 0);
}

#[tokio::test]
async fn base_en_stands_in_for_english_only() {
    let rig = rig(&[Start::Fails; 9], &[NANO[0], NANO[1], BASE]).await;
    for language in ["en", "auto"] {
        let lease = rig.lease(wants(language)).await.unwrap();
        let heard = lease.transcribe(sentence()).await.unwrap();
        assert_eq!(
            heard.notice.as_deref(),
            Some("Cohere Nano couldn't start, so voice input uses Whisper base.en.")
        );
    }
    // The second lease didn't wait for Nano to fail again.
    assert_eq!(rig.starts(), 1);
    assert_eq!(*rig.whisper_asked.lock().unwrap(), ["en", "en"]);
    let refused = rig.lease(wants("fr")).await.err().unwrap();
    assert_eq!(refused, "Cohere Nano couldn't start: no such program");
}

#[tokio::test]
async fn large_v3_turbo_finds_the_language_out() {
    let rig = rig(&[], &[NANO[0], NANO[1], TURBO]).await;
    let mut wants = wants("en");
    wants.model = SpeechModel::LargeV3Turbo;
    let lease = rig.lease(wants).await.unwrap();
    let heard = lease.transcribe(sentence()).await.unwrap();
    assert_eq!(heard, said("whisper heard it"));
    assert_eq!(*rig.whisper_asked.lock().unwrap(), ["auto"]);
    assert_eq!(rig.starts(), 0);
}

#[tokio::test(start_paused = true)]
async fn nano_stops_five_minutes_after_its_last_lease() {
    let rig = rig(&[], &NANO).await;
    let status = |n: usize| {
        let running = rig.notes.lock().unwrap().running[n].clone();
        async move { running.lock().await.clone() }
    };
    let held = rig.lease(wants("en")).await.unwrap();
    drop(rig.lease(wants("en")).await.unwrap());
    // An hour of constant listening.
    tokio::time::sleep(Duration::from_secs(3600)).await;
    assert_eq!(status(0).await, SidecarStatus::Ready);

    // Dropped where there is no runtime.
    std::thread::spawn(move || drop(held)).join().unwrap();
    tokio::time::sleep(IDLE_STOP - Duration::from_secs(1)).await;
    assert_eq!(status(0).await, SidecarStatus::Ready);
    // One more just before the end puts the stop off.
    drop(rig.lease(wants("en")).await.unwrap());
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(status(0).await, SidecarStatus::Ready);
    tokio::time::sleep(IDLE_STOP).await;
    assert_eq!(status(0).await, SidecarStatus::Stopped);

    let _again = rig.lease(wants("en")).await.unwrap();
    assert_eq!(rig.starts(), 2);
    assert_eq!(status(1).await, SidecarStatus::Ready);
}

#[test]
fn nano_never_gets_the_gpu_and_lets_no_page_in() {
    let files = NanoFiles {
        model: "/m/nano.gguf".into(),
        mmproj: "/m/mmproj.gguf".into(),
    };
    let args = nano_args(&files, 8).join(" ");
    for part in [
        "-m /m/nano.gguf --mmproj /m/mmproj.gguf",
        "--host 127.0.0.1 --port 8769 --device none -t 8 -c 2048 --parallel 1",
        "--cors-origins haruspex-no-page://none",
        "--no-cors-credentials",
    ] {
        assert!(args.contains(part), "{part} not in {args}");
    }
    assert!((1..=3).contains(&threads()));
}

#[test]
fn pieces_join_with_a_space_where_the_language_has_one() {
    let join = |pieces: &[&str]| joined(pieces.iter().copied());
    assert_eq!(
        join(&[" Hello there.", "", " How are you? "]),
        "Hello there. How are you?"
    );
    assert_eq!(join(&["今天很好。", "明天见。"]), "今天很好。明天见。");
    assert_eq!(join(&["안녕하세요.", "네."]), "안녕하세요. 네.");
    assert_eq!(join(&[]), "");
}

/// Nano itself, on the bundled llama-server, with its real files:
/// `HARUSPEX_MODELS=<a models folder> cargo test -p haruspex-services --
/// --ignored nano_hears --nocapture`. `HARUSPEX_SPEECH` names a folder of
/// 16 kHz mono WAVs, each a different sentence, to hear one by one and then
/// as one long recording.
#[tokio::test]
#[ignore = "needs the llama-server sidecar and Nano's files"]
async fn nano_hears_the_real_clips() {
    let models_dir = PathBuf::from(std::env::var("HARUSPEX_MODELS").unwrap());
    let models = ModelManager::new_in(models_dir.parent().unwrap(), EventBus::default());
    assert_eq!(models.models_dir(), models_dir, "name the folder `models`");
    let transcriber = Transcriber {
        sidecars: SidecarHost::default(),
        whisper: WhisperServer::video(),
        models_dir,
        fetch_model: Arc::new(|| Box::pin(async { Err("not in this test".into()) })),
    };
    let host = SpeechHost {
        transcriber: &transcriber,
        models: &models,
        progress: &|_| {},
    };
    let stt = SpeechToText::new();
    let began = std::time::Instant::now();
    let lease = stt.lease(&host, wants("en")).await.unwrap();
    println!("ready in {:?}", began.elapsed());

    for (said, wav, finished) in test_room::CLIPS {
        let began = std::time::Instant::now();
        let heard = lease.transcribe(wav.to_vec()).await.unwrap();
        println!("{:?} in {:?} for {said:?}", heard.text, began.elapsed());
        if finished {
            assert_eq!(heard.text, said);
        }
    }

    // Killed from outside: the phrase in flight still arrives.
    let run = stt.0.nano.run.lock().await;
    let pid = run.as_ref().unwrap().started.child.as_ref().unwrap().pid();
    drop(run);
    crate::process_util::kill_pid(pid, crate::process_util::Signal::Kill, false);
    let heard = lease.transcribe(sentence()).await;
    assert_eq!(heard.unwrap(), said(test_room::CLIPS[1].0));

    if let Ok(folder) = std::env::var("HARUSPEX_SPEECH") {
        let mut files: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "wav"))
            .collect();
        files.sort();
        let (mut all, mut words) = (Vec::new(), 0);
        for file in files {
            let wav = std::fs::read(&file).unwrap();
            all.extend(samples(&wav).unwrap());
            let text = lease.transcribe(wav).await.unwrap().text;
            println!("{}: {text}", file.file_name().unwrap().to_string_lossy());
            assert!(!text.is_empty(), "{} came back empty", file.display());
            words += text.split_whitespace().count();
        }
        // One after another, they are cut in pieces: no sentence is lost.
        let pieces = pieces_with_voice(&all).len();
        let began = std::time::Instant::now();
        let heard = lease.transcribe(wav_of(&all)).await.unwrap().text;
        let (seconds, took) = (all.len() / RATE as usize, began.elapsed());
        println!("{seconds} s in {pieces} pieces, heard in {took:?}: {heard}");
        assert!(heard.split_whitespace().count().abs_diff(words) <= words / 30);
    }
    stt.stop().await;
}
