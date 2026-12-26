//! A conversation's voice against stand-ins: Pocket TTS's own
//! (`pocket_tts::tests`), and one for Kokoro.

use super::*;
use crate::models::PresetVoice;
use crate::pocket_tts::tests::{rig, samples_of, Rig, Start};

/// What a stand-in for Kokoro does.
#[derive(Clone, Copy, PartialEq)]
enum Kokoro {
    Works,
    /// Its files are missing, so it can't be started.
    Missing,
    /// It is up, and can't say this.
    Refuses,
}

struct FakeKokoro {
    does: Kokoro,
    up: Arc<Mutex<bool>>,
    said: Arc<Mutex<Vec<String>>>,
}

const KOKORO: f32 = -0.5;

impl StandIn for FakeKokoro {
    fn start(&self) -> BoxFuture<Result<(), String>> {
        self.revive()
    }

    fn speak(&self, text: String, sound: Sound) -> BoxFuture<Result<(), String>> {
        let up = *self.up.lock().unwrap();
        let works = self.does == Kokoro::Works;
        if up && works {
            self.said.lock().unwrap().push(text);
        }
        Box::pin(async move {
            if !up {
                return Err("not ready".into());
            }
            if !works {
                return Err("can't say it".into());
            }
            sound.give(vec![KOKORO; 3]);
            Ok(())
        })
    }

    fn revive(&self) -> BoxFuture<Result<(), String>> {
        let can = self.does != Kokoro::Missing;
        *self.up.lock().unwrap() = can;
        Box::pin(async move { can.then_some(()).ok_or("its files are missing".into()) })
    }

    fn answers(&self) -> BoxFuture<bool> {
        let up = *self.up.lock().unwrap();
        Box::pin(async move { up })
    }
}

/// What the user and the app are told, and what Kokoro said.
#[derive(Default, Clone)]
struct Told {
    notices: Arc<Mutex<Vec<String>>>,
    gone: Arc<Mutex<usize>>,
    kokoro: Arc<Mutex<Vec<String>>>,
    kokoro_up: Arc<Mutex<bool>>,
}

/// A voice on `rig`'s Pocket TTS, or on Kokoro alone.
async fn voice(rig: Option<&Rig>, does: Kokoro) -> (Result<ConversationVoice, String>, Told) {
    let told = Told::default();
    let kokoro = FakeKokoro {
        does,
        up: Arc::clone(&told.kokoro_up),
        said: Arc::clone(&told.kokoro),
    };
    let pocket = match rig {
        Some(rig) => Some(rig.lease(PresetVoice::Anna).await),
        None => None,
    };
    let (notices, gone) = (Arc::clone(&told.notices), Arc::clone(&told.gone));
    let voice = ConversationVoice::with(
        pocket,
        Box::new(kokoro),
        Box::new(move |notice| notices.lock().unwrap().push(notice)),
        Box::new(move || *gone.lock().unwrap() += 1),
    );
    (voice.await, told)
}

async fn say(voice: &ConversationVoice, text: &str) -> Result<Vec<f32>, String> {
    let all = Arc::new(Mutex::new(Vec::new()));
    let on = Arc::clone(&all);
    let on: SampleSink = Box::new(move |s| on.lock().unwrap().extend(s));
    voice.stream(text.into(), on).await?;
    let all = std::mem::take(&mut *all.lock().unwrap());
    Ok(all)
}

/// Half of `text`, a pause, and then all of what comes after it.
fn again(text: &str, then: Vec<f32>) -> Vec<f32> {
    let half = samples_of(text)[..text.len() / 2].to_vec();
    [half, vec![0.0; BEFORE_AGAIN], then].concat()
}

#[tokio::test]
async fn after_a_crash_every_sentence_is_still_heard_whole_in_the_same_voice() {
    let rig = rig(&[Start::BreaksAfter(1), Start::BreaksAfter(2)]);
    let (voice, told) = voice(Some(&rig), Kokoro::Works).await;
    let voice = voice.unwrap();
    assert_eq!(say(&voice, "One.").await.unwrap(), samples_of("One."));
    let two = say(&voice, "Two.").await.unwrap();
    assert!(two == again("Two.", samples_of("Two.")));
    assert_eq!(say(&voice, "Three.").await.unwrap(), samples_of("Three."));
    // Another crash, much later, is no different.
    let four = say(&voice, "Four.").await.unwrap();
    assert!(four == again("Four.", samples_of("Four.")));

    let seen = rig.notes.lock().unwrap();
    assert_eq!(seen.starts, 3);
    assert!(seen.asked.iter().all(|(_, voice)| voice == "anna"));
    assert_eq!(told.notices.lock().unwrap().len(), 0);
    assert!(!*told.kokoro_up.lock().unwrap());
}

#[tokio::test]
async fn kokoro_speaks_when_pocket_tts_does_not_start() {
    let rig = rig(&[Start::Fails]);
    let (voice, told) = voice(Some(&rig), Kokoro::Works).await;
    let voice = voice.unwrap();
    assert_eq!(say(&voice, "Hello.").await.unwrap(), [KOKORO; 3]);
    assert_eq!(
        *told.notices.lock().unwrap(),
        ["Kokoro is speaking, because the conversation voice didn't start: no port"]
    );
}

/// The user approves what they hear: all of a command, or none of it.
#[tokio::test]
async fn a_long_command_is_asked_for_in_pieces_that_come_out_whole() {
    let rig = rig(&[]);
    let (voice, _) = voice(Some(&rig), Kokoro::Works).await;
    let command = "remove slash home slash tim slash music ".repeat(20);
    let heard = say(&voice.unwrap(), &command).await.unwrap();
    let seen = rig.notes.lock().unwrap();
    let asked: Vec<&str> = seen.asked.iter().map(|(text, _)| text.as_str()).collect();
    assert!(asked.len() > 1);
    assert!(asked.iter().all(|t| t.split_whitespace().count() < 50));
    assert_eq!(asked.join(" "), command.trim());
    assert!(heard == samples_of(&asked.concat()));
}

/// The way of a computer without AVX2, and of the setting that picks Kokoro.
#[tokio::test]
async fn kokoro_alone_speaks_without_a_word_about_it() {
    let (voice, told) = voice(None, Kokoro::Works).await;
    let voice = voice.unwrap();
    // Kokoro reads digits itself.
    assert_eq!(say(&voice, "It costs $5.").await.unwrap(), [KOKORO; 3]);
    assert_eq!(*told.kokoro.lock().unwrap(), ["It costs $5."]);
    assert!(told.notices.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_second_crash_hands_this_sentence_and_the_rest_to_kokoro() {
    let rig = rig(&[Start::BreaksAfter(1), Start::BreaksAfter(0)]);
    let (voice, told) = voice(Some(&rig), Kokoro::Works).await;
    let voice = voice.unwrap();
    say(&voice, "One.").await.unwrap();
    let two = say(&voice, "Two 2.").await.unwrap();
    let kokoro = again("Two two.", vec![KOKORO; 3]);
    assert!(two == again("Two two.", kokoro));
    assert_eq!(say(&voice, "Three.").await.unwrap(), [KOKORO; 3]);

    assert_eq!(*told.kokoro.lock().unwrap(), ["Two 2.", "Three."]);
    let notices = told.notices.lock().unwrap().clone();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].starts_with("Kokoro is speaking, because the conversation voice stopped"));
    assert_eq!(*told.gone.lock().unwrap(), 0);
    // Nobody holds the server any more.
    assert_eq!(rig.notes.lock().unwrap().starts, 2);
    for _ in 0..400 {
        if !crate::models::pocket_dir(&rig.dir).join("home").exists() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("Pocket TTS still runs");
}

#[tokio::test]
async fn it_is_gone_when_neither_can_speak() {
    let rig = rig(&[Start::BreaksAfter(0), Start::Fails]);
    let (voice, told) = voice(Some(&rig), Kokoro::Missing).await;
    let failed = say(&voice.unwrap(), "One.").await;
    assert_eq!(failed.unwrap_err(), "its files are missing");
    assert_eq!(*told.gone.lock().unwrap(), 1);
    // Kokoro doesn't speak, so nobody says that it does.
    assert!(told.notices.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_conversation_does_not_start_without_any_voice() {
    let rig = rig(&[Start::Fails]);
    let (voice, told) = voice(Some(&rig), Kokoro::Missing).await;
    assert_eq!(voice.err().unwrap(), "its files are missing");
    assert_eq!(*told.gone.lock().unwrap(), 0);
}

#[tokio::test]
async fn kokoro_is_started_again_when_it_dies() {
    let (voice, told) = voice(None, Kokoro::Works).await;
    let voice = voice.unwrap();
    *told.kokoro_up.lock().unwrap() = false;
    assert_eq!(say(&voice, "One.").await.unwrap(), [KOKORO; 3]);
    assert_eq!(*told.gone.lock().unwrap(), 0);
}

/// A sentence that can't be said is lost, and the conversation goes on.
#[tokio::test]
async fn a_sentence_that_nobody_can_say_ends_nothing() {
    let (voice, told) = voice(None, Kokoro::Refuses).await;
    assert!(say(&voice.unwrap(), "One.").await.is_err());
    assert_eq!(*told.gone.lock().unwrap(), 0);

    let rig = rig(&[]);
    let (voice, told) = self::voice(Some(&rig), Kokoro::Works).await;
    let voice = voice.unwrap();
    assert_eq!(say(&voice, "...").await.unwrap_err(), "No text to speak");
    assert_eq!(say(&voice, "One.").await.unwrap(), samples_of("One."));
    assert!(told.notices.lock().unwrap().is_empty());
    assert_eq!(rig.notes.lock().unwrap().starts, 1);
}
