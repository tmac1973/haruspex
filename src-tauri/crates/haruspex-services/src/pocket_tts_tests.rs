//! Pocket TTS against a stand-in for its server, which fetches the voice it
//! is told to and answers with samples. No model runs and nothing is
//! downloaded.

use super::*;
use crate::test_util::{temp_dir, TestDir};
use axum::body::{Body, Bytes};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use std::collections::{HashSet, VecDeque};

/// How one start of the stand-in goes.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Start {
    Works,
    /// Its first so many sentences come out right. The next breaks off after
    /// half of it, and so does every one after that.
    BreaksAfter(usize),
    /// Every answer is only the header.
    Silent,
    Fails,
}

/// What the stand-in saw.
#[derive(Default)]
pub(crate) struct Seen {
    pub starts: usize,
    /// Each sentence, and what the voice file in its address held.
    pub asked: Vec<(String, String)>,
    /// The sentences without end that somebody stopped waiting for.
    pub dropped: usize,
}

pub(crate) type Notes = Arc<std::sync::Mutex<Seen>>;

/// The samples that stand for `text`: one for each of its bytes, and none is
/// silence.
pub(crate) fn samples_of(text: &str) -> Vec<f32> {
    text.bytes().map(|b| f32::from(b) / 256.0).collect()
}

fn wav_of(text: &str) -> Vec<u8> {
    let pcm = text
        .bytes()
        .flat_map(|b| (i16::from(b) * 128).to_le_bytes());
    // Loud, so that a header taken for sound would show.
    std::iter::repeat_n(0x7f, WAV_HEADER).chain(pcm).collect()
}

struct Dropped(Notes);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.lock().unwrap().dropped += 1;
    }
}

/// The answer for `text`, in pieces that break samples and the header apart.
/// "endless" never comes to its end.
fn answer(text: &str, breaks: bool, notes: &Notes) -> Response {
    let mut wav = wav_of(text);
    if breaks {
        wav.truncate(WAV_HEADER + text.len());
    }
    let mut pieces: Vec<std::io::Result<Bytes>> = Vec::new();
    let mut sizes = [1, 40, 5, 3, 1, 7].into_iter().cycle();
    while !wav.is_empty() {
        let rest = wav.split_off(wav.len().min(sizes.next().unwrap()));
        pieces.push(Ok(std::mem::replace(&mut wav, rest).into()));
    }
    let pieces = futures_util::stream::iter(pieces);
    if breaks {
        // Once what came before it is on its way: the server drops that too.
        let crash = futures_util::stream::once(async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            Err(std::io::Error::other("it crashed"))
        });
        return Body::from_stream(pieces.chain(crash)).into_response();
    }
    if text == "endless" {
        let dropped = Dropped(Arc::clone(notes));
        let never = futures_util::stream::once(async move {
            let _dropped = dropped;
            std::future::pending().await
        });
        return Body::from_stream(pieces.chain(never)).into_response();
    }
    Body::from_stream(pieces).into_response()
}

/// A server that answers as `start` says, on a port of its own.
async fn serve(start: Start, home: PathBuf, notes: Notes) -> String {
    let left = Arc::new(std::sync::Mutex::new(match start {
        Start::BreaksAfter(n) => n,
        _ => usize::MAX,
    }));
    let fetching: Arc<std::sync::Mutex<HashSet<String>>> = Arc::default();
    let speak = move |form: Bytes| async move {
        let form: HashMap<_, _> = url::form_urlencoded::parse(&form).into_owned().collect();
        let address = form["voice_url"].clone();
        // As the real one keeps it.
        let kept = home.join(".cache").join("pocket_tts");
        std::fs::create_dir_all(&kept).unwrap();
        let kept = kept.join(format!("{}.safetensors", sha256_bytes(address.as_bytes())));
        if !kept.exists() {
            // The real one fails too when it is to fetch one file twice at once.
            if !fetching.lock().unwrap().insert(address.clone()) {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            fetching.lock().unwrap().remove(&address);
        }
        let voice = reqwest::get(&address).await.unwrap();
        if !voice.status().is_success() {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        let voice = voice.text().await.unwrap();
        std::fs::write(&kept, &voice).unwrap();
        let text = form["text"].clone();
        notes.lock().unwrap().asked.push((text.clone(), voice));
        let breaks = {
            let mut left = left.lock().unwrap();
            let breaks = *left == 0;
            *left = left.saturating_sub(1);
            breaks
        };
        if start == Start::Silent {
            return wav_of("").into_response();
        }
        answer(&text, breaks, &notes)
    };
    let app = axum::Router::new().route("/tts", post(speak));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base_url(port)
}

/// A tokenizer with one token for each word.
const WORDS: &str = r#"{"version": "1.0", "truncation": null, "padding": null,
    "added_tokens": [], "normalizer": null, "pre_tokenizer": {"type": "WhitespaceSplit"},
    "post_processor": null, "decoder": null,
    "model": {"type": "WordLevel", "vocab": {"-": 0}, "unk_token": "-"}}"#;

/// Pocket TTS on stand-ins, with the voices "alba" and "anna" on disk.
pub(crate) struct Rig {
    pub pocket: PocketTts,
    pub notes: Notes,
    pub dir: TestDir,
}

/// `starts` says how each start goes, and any after them works.
pub(crate) fn rig(starts: &[Start]) -> Rig {
    let dir = temp_dir("pocket");
    std::fs::create_dir_all(pocket_dir(&dir)).unwrap();
    for voice in [PresetVoice::Alba, PresetVoice::Anna] {
        std::fs::write(preset_voice_path(&dir, voice), voice.name()).unwrap();
    }
    std::fs::write(pocket_tokenizer_path(&dir), WORDS).unwrap();
    let notes = Notes::default();
    let seen = Arc::clone(&notes);
    let starts = std::sync::Mutex::new(VecDeque::from(starts.to_vec()));
    let pocket = PocketTts::with(Box::new(move |setup, _| {
        let start = starts.lock().unwrap().pop_front().unwrap_or(Start::Works);
        let notes = Arc::clone(&seen);
        Box::pin(async move {
            notes.lock().unwrap().starts += 1;
            if start == Start::Fails {
                return Err("no port".into());
            }
            Ok(Started {
                url: serve(start, setup.home(), notes).await,
                status: Arc::new(Mutex::new(SidecarStatus::Ready)),
                child: None,
            })
        })
    }));
    Rig { pocket, notes, dir }
}

impl Rig {
    pub async fn lease(&self, voice: PresetVoice) -> Result<PocketLease, String> {
        let file = preset_voice_path(&self.dir, voice);
        self.pocket
            .lease(SidecarHost::default(), &self.dir, &file)
            .await
    }

    fn home(&self) -> PathBuf {
        pocket_dir(&self.dir).join("home")
    }

    fn fetched(&self) -> usize {
        std::fs::read_dir(self.home().join(".cache").join("pocket_tts")).map_or(0, Iterator::count)
    }
}

async fn spoken(lease: &PocketLease, text: &str) -> Result<Vec<f32>, String> {
    let mut all = Vec::new();
    let pieces = [text.to_string()];
    lease.speak(&pieces, &mut |s| all.extend(s), || {}).await?;
    Ok(all)
}

/// Until `done`, which something in the background brings about.
async fn eventually(done: impl Fn() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("it never came about");
}

#[tokio::test]
async fn samples_come_without_the_header_however_the_bytes_are_split() {
    let rig = rig(&[]);
    let lease = rig.lease(PresetVoice::Alba).await.unwrap();
    for text in [
        "a",
        "Hello there.",
        "The quick brown fox & 100% of it, ünïcode.",
    ] {
        assert_eq!(spoken(&lease, text).await.unwrap(), samples_of(text));
    }
    let asked = &rig.notes.lock().unwrap().asked;
    assert_eq!(asked[1], ("Hello there.".into(), "alba".into()));
    assert_eq!(asked[2].0, "The quick brown fox & 100% of it, ünïcode.");
}

#[tokio::test]
async fn pieces_come_one_after_the_other_and_a_crash_repeats_only_its_own() {
    let rig = rig(&[Start::BreaksAfter(1)]);
    let lease = rig.lease(PresetVoice::Alba).await.unwrap();
    let pieces = ["One.", "Two.", "Three."].map(String::from);
    let all = std::sync::Mutex::new(Vec::new());
    let mut on = |samples: Vec<f32>| all.lock().unwrap().extend(samples);
    let spoken = lease.speak(&pieces, &mut on, || all.lock().unwrap().push(-1.0));
    spoken.await.unwrap();
    let heard = [samples_of("One.Tw"), vec![-1.0], samples_of("Two.Three.")].concat();
    assert!(*all.lock().unwrap() == heard);
}

#[tokio::test]
async fn an_answer_without_sound_is_no_success() {
    let rig = rig(&[Start::Silent, Start::Silent]);
    let lease = rig.lease(PresetVoice::Alba).await.unwrap();
    assert_eq!(spoken(&lease, "Hi.").await.unwrap_err(), "it said nothing");
    assert_eq!(rig.notes.lock().unwrap().asked.len(), 2);
}

#[tokio::test]
async fn a_start_that_comes_after_the_last_lease_starts_nothing() {
    let rig = rig(&[]);
    let lease = rig.lease(PresetVoice::Alba).await.unwrap();
    let (pocket, setup, name) = (rig.pocket.clone(), lease.setup.clone(), lease.name.clone());
    drop(lease);
    assert!(pocket.running(&setup, &name, None).await.is_err());
    assert_eq!(rig.notes.lock().unwrap().starts, 1);
}

#[tokio::test]
async fn nothing_starts_it_again_once_haruspex_closes() {
    let rig = rig(&[]);
    let lease = rig.lease(PresetVoice::Alba).await.unwrap();
    rig.pocket.stop().await;
    assert!(spoken(&lease, "Hi.").await.is_err());
    assert_eq!(rig.notes.lock().unwrap().starts, 1);
}

#[tokio::test]
async fn dropping_a_sentence_ends_the_request() {
    let rig = rig(&[]);
    let lease = rig.lease(PresetVoice::Alba).await.unwrap();
    let wait = Duration::from_millis(200);
    let waited = tokio::time::timeout(wait, spoken(&lease, "endless")).await;
    assert!(waited.is_err());
    eventually(|| rig.notes.lock().unwrap().dropped == 1).await;
    assert_eq!(spoken(&lease, "Next.").await.unwrap(), samples_of("Next."));
    assert_eq!(rig.notes.lock().unwrap().starts, 1);
}

#[tokio::test]
async fn it_runs_from_the_first_lease_to_the_last() {
    let rig = rig(&[]);
    let first = rig.lease(PresetVoice::Alba).await.unwrap();
    let second = rig.lease(PresetVoice::Anna).await.unwrap();
    spoken(&first, "One.").await.unwrap();
    spoken(&second, "Two.").await.unwrap();
    spoken(&first, "Three.").await.unwrap();
    let voices: Vec<String> = {
        let seen = rig.notes.lock().unwrap();
        assert_eq!(seen.starts, 1);
        seen.asked.iter().map(|(_, voice)| voice.clone()).collect()
    };
    assert_eq!(voices, ["alba", "anna", "alba"]);
    assert_eq!(rig.fetched(), 2);

    // Its voice is gone from the server's folder, and the other one stays.
    drop(second);
    eventually(|| rig.fetched() == 1).await;
    assert_eq!(spoken(&first, "Four.").await.unwrap(), samples_of("Four."));

    drop(first);
    eventually(|| !rig.home().exists()).await;
    assert!(rig.pocket.0.run.lock().await.is_none());
    let again = rig.lease(PresetVoice::Alba).await.unwrap();
    spoken(&again, "Five.").await.unwrap();
    assert_eq!(rig.notes.lock().unwrap().starts, 2);
}

#[tokio::test]
async fn conversations_in_one_voice_can_begin_to_speak_at_the_same_moment() {
    let rig = rig(&[]);
    let first = rig.lease(PresetVoice::Alba).await.unwrap();
    let second = rig.lease(PresetVoice::Alba).await.unwrap();
    let (one, two) = tokio::join!(spoken(&first, "One."), spoken(&second, "Two."));
    assert_eq!(one.unwrap(), samples_of("One."));
    assert_eq!(two.unwrap(), samples_of("Two."));
    assert_eq!(rig.notes.lock().unwrap().starts, 1);

    drop(first);
    eventually(|| rig.fetched() == 1).await;
    assert!(rig
        .pocket
        .speaks_in(&preset_voice_path(&rig.dir, PresetVoice::Alba)));
}

#[tokio::test]
async fn a_lease_that_comes_as_the_last_one_goes_keeps_a_server() {
    let rig = rig(&[]);
    for _ in 0..20 {
        let old = rig.lease(PresetVoice::Alba).await.unwrap();
        let (new, ()) = tokio::join!(rig.lease(PresetVoice::Alba), async { drop(old) });
        let new = new.unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert_eq!(
            spoken(&new, "Still here.").await.unwrap(),
            samples_of("Still here.")
        );
    }
}

#[tokio::test]
async fn voice_files_are_served_only_while_in_use_and_only_under_their_secret_path() {
    let dir = temp_dir("voice_files");
    let path = dir.join("a.safetensors");
    std::fs::write(&path, "mine").unwrap();
    std::fs::write(dir.join("b.safetensors"), "other").unwrap();
    let in_use = InUse::default();
    let files = VoiceFiles::serve(Arc::clone(&in_use)).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let get = |url: String| {
        let client = client.clone();
        async move {
            let answer = client.get(url).send().await.unwrap();
            let ok = answer.status().is_success();
            ok.then_some(answer.text().await.unwrap())
        }
    };

    assert!(files.url.starts_with("http://127.0.0.1:"));
    let url = files.url_of("a.safetensors");
    assert_eq!(get(url.clone()).await, None);
    in_use
        .lock()
        .unwrap()
        .insert("a.safetensors".into(), path.clone());
    assert_eq!(get(url.clone()).await.as_deref(), Some("mine"));

    let (server, secret) = files.url.rsplit_once('/').unwrap();
    assert_eq!(secret.len(), 32);
    for wrong in [
        format!("{server}/a.safetensors"),
        format!("{server}/{}/a.safetensors", "0".repeat(32)),
        files.url.clone(),
        files.url_of("b.safetensors"),
        files.url_of("..%2Fb.safetensors"),
        files.url_of(&path.to_string_lossy().replace('/', "%2F")),
    ] {
        assert_eq!(get(wrong.clone()).await, None, "{wrong}");
    }
    in_use.lock().unwrap().clear();
    assert_eq!(get(url).await, None);

    let other = VoiceFiles::serve(in_use).await.unwrap();
    assert_ne!(other.url.rsplit_once('/').unwrap().1, secret);
}

/// Pocket TTS fetches whatever its config names on the network.
#[test]
fn the_config_names_only_files_on_this_computer() {
    assert!(!CONFIG.contains("hf://"));
    assert!(!CONFIG.contains("http"));
    let weights = Path::new(r#"C:\Users\A "b" {c}\model.safetensors"#);
    let filled = config(weights, Path::new("/home/ü: #1/tokenizer.json"));
    let yaml: serde_json::Value = serde_norway::from_str(&filled).unwrap();
    assert_eq!(yaml["weights_path"], weights.to_str().unwrap());
    let table = &yaml["flow_lm"]["lookup_table"];
    assert_eq!(table["tokenizer_path"], "/home/ü: #1/tokenizer.json");
    assert!(yaml.get("weights_path_without_voice_cloning").is_none());
}

#[tokio::test]
async fn only_the_right_file_is_kept_for_copying_voices() {
    let dir = temp_dir("cloning");
    let kept = dir.join("models");
    let file = dir.join("model.safetensors");
    std::fs::write(&file, "right").unwrap();
    let sha256 = sha256_bytes(b"right");
    let refused = [
        add_checked(&kept, &file, 6, &sha256).await,
        add_checked(&kept, &file, 5, &sha256_bytes(b"other")).await,
    ];
    for refused in refused {
        assert!(refused.unwrap_err().starts_with("This isn't the file."));
        let left = std::fs::read_dir(&kept).map_or(0, Iterator::count);
        assert_eq!(left, 0);
    }
    assert!(add_cloning_model(&dir, &file).await.is_err());
    add_checked(&kept, &file, 5, &sha256).await.unwrap();
    assert_eq!(std::fs::read(kept.join(CLONING_FILE)).unwrap(), b"right");
}

fn save_voice(root: &Path, id: &str) -> PathBuf {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let voice = serde_json::json!({
        "id": id, "name": id, "source": "file", "sourcePath": null, "fromSecs": null,
        "toSecs": null, "refText": "", "secs": 8.0, "consentedAt": 1
    });
    std::fs::write(dir.join("voice.json"), voice.to_string()).unwrap();
    std::fs::write(dir.join("reference.wav"), "recording").unwrap();
    dir
}

#[test]
fn a_setting_names_a_voice_and_one_that_is_gone_is_the_default() {
    let root = temp_dir("choice");
    std::fs::write(save_voice(&root, "tim").join(COPY_FILE), "copy").unwrap();
    save_voice(&root, "sam");
    let of = |setting| VoiceChoice::of(setting, &root);
    let default = VoiceChoice::Preset(PresetVoice::Anna);
    assert_eq!(of("kokoro"), VoiceChoice::Kokoro);
    assert_eq!(of("pocket:bill"), VoiceChoice::Preset(PresetVoice::Bill));
    assert_eq!(of("saved:tim"), VoiceChoice::Saved("tim".into()));
    for gone in [
        "saved:sam",
        "saved:nobody",
        "saved:../tim",
        "pocket:jean",
        "",
        "x",
    ] {
        assert_eq!(of(gone), default, "{gone}");
    }
    let status = status(&root, &root);
    assert_eq!(status.copied, ["tim"]);
    assert!(!status.can_copy);
}

#[tokio::test]
async fn a_saved_voice_goes_with_its_copies_unless_a_conversation_speaks_in_it() {
    let rig = rig(&[]);
    let root = rig.dir.join("voices");
    let dir = save_voice(&root, "tim");
    std::fs::write(dir.join(COPY_FILE), "tim's").unwrap();
    let file = VoiceChoice::of("saved:tim", &root).file(&rig.dir, &root);
    let other = rig.lease(PresetVoice::Alba).await.unwrap();
    let lease = rig
        .pocket
        .lease(SidecarHost::default(), &rig.dir, &file.unwrap())
        .await
        .unwrap();
    spoken(&lease, "Hello.").await.unwrap();
    assert_eq!(rig.notes.lock().unwrap().asked[0].1, "tim's");

    let refused = rig.pocket.delete_voice(&root, "tim").unwrap_err();
    assert_eq!(
        refused,
        "A conversation is using this voice. Turn it off first."
    );
    assert!(dir.exists());
    drop(lease);
    rig.pocket.delete_voice(&root, "tim").unwrap();
    assert!(!dir.exists());
    eventually(|| rig.fetched() == 0).await;
    assert_eq!(
        VoiceChoice::of("saved:tim", &root),
        VoiceChoice::Preset(PresetVoice::Anna)
    );
    drop(other);
}

/// `sh` in Pocket TTS's place: its arguments are the program's.
#[cfg(unix)]
#[tokio::test]
async fn a_voice_is_copied_whole_or_not_at_all() {
    let root = temp_dir("copies");
    let dir = save_voice(&root, "tim");
    let copy = |script: &str| {
        let mut sh = crate::sidecar_process::program_command(Path::new("/bin/sh"));
        sh.args(["-c", script, "pocket-tts"]);
        let root = root.to_path_buf();
        async move { export_voice(sh, &SidecarHost::default(), &root, "tim", "config").await }
    };
    let left = || {
        let entries = std::fs::read_dir(&dir).unwrap();
        let mut names: Vec<String> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };

    let failed = copy(r#"echo half > "$5"; echo "ERROR: out of memory" >&2; exit 1"#).await;
    assert_eq!(
        failed.unwrap_err(),
        "The voice wasn't copied: ERROR: out of memory"
    );
    assert_eq!(left(), ["reference.wav", "voice.json"]);

    // export-voice --config <config> <recording> <copy>
    copy(r#"test "$1 $2" = "export-voice --config" && cat "$3" "$4" > "$5""#)
        .await
        .unwrap();
    assert_eq!(left(), [COPY_FILE, "reference.wav", "voice.json"]);
    let copied = std::fs::read_to_string(dir.join(COPY_FILE)).unwrap();
    assert_eq!(copied, "configrecording");

    let sh = crate::sidecar_process::program_command(Path::new("/bin/sh"));
    let nobody = export_voice(sh, &SidecarHost::default(), &root, "nobody", "").await;
    assert_eq!(nobody.unwrap_err(), "No saved voice nobody.");
}
