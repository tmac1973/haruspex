//! `generate_speech` with no window: text spoken into a WAV in the audio
//! cache, with the engine Settings → Audio → Speech engine picks.
//!
//! The rules, limits and answers are the window tool's
//! (`src/lib/agent/tools/speech-gen.ts`, `src/lib/audio/speak.ts`). The
//! speaking itself was always Rust's: `tts_synthesize_to_cache` for the
//! bundled Kokoro, `speech_server_synthesize` for a llama.cpp server, and
//! `audio_stretch` for a speed the server can't do.

use haruspex_core::tools::native::media_gen::{KOKORO_VOICES, SPEECH_MAX_CHARS, SPEECH_MAX_LINES};
use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::Value;

use super::MediaHost;
use super::{
    api_key, cache_url, failed, minutes_and_seconds, owner_of, prepare_save, save_cached_audio,
    text_setting, trimmed, SaveTarget, TurnMedia,
};
use haruspex_core::db::{InstanceDb, UserDb};

const MIN_SPEED: f64 = 0.5;
const MAX_SPEED: f64 = 2.0;
/// `DEFAULT_TTS_VOICE` in `src/lib/stores/settings/defaults.ts`.
const DEFAULT_VOICE: &str = "af_heart";
/// Speech runs about 15 characters a second at normal speed.
const CHARS_PER_SECOND: f64 = 15.0;

/// The engine that speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Kokoro,
    /// A llama.cpp `/tts` server, which can speak in a saved voice.
    Server,
}

/// One thing to say, cleaned, with what was changed on the way.
#[derive(Clone, Debug, PartialEq)]
pub struct SpeechArgs {
    pub text: String,
    /// A Kokoro voice id, or a saved voice's name; `None` for the server's own.
    pub voice: Option<String>,
    pub speed: f64,
    /// Another take, on a llama.cpp server.
    pub seed: Option<u64>,
    pub title: String,
    pub path: String,
    pub overwrite: bool,
    pub notes: Vec<String>,
}

/// What the call's arguments are read against.
pub struct Voices<'a> {
    pub engine: Engine,
    /// Settings → Audio's voice, for Kokoro.
    pub default_voice: &'a str,
    /// The saved voices' names, for a server.
    pub saved: &'a [String],
}

/// A title from the text when none was given: its first six words.
fn title_of(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let head = words.iter().take(6).copied().collect::<Vec<_>>().join(" ");
    let head = head.trim_end_matches(['.', ',', ';', ':', '!', '?']);
    if words.len() > 6 {
        format!("{head}…")
    } else {
        head.to_string()
    }
}

/// The voice for `asked`, and a note when it is not the one asked for.
fn voice_for(asked: &str, voices: &Voices<'_>) -> (Option<String>, Option<String>) {
    if voices.engine == Engine::Kokoro {
        let voice = if asked.is_empty() {
            voices.default_voice
        } else {
            asked
        };
        if KOKORO_VOICES.contains(&voice) {
            return (Some(voice.to_string()), None);
        }
        return (
            Some(DEFAULT_VOICE.to_string()),
            Some(format!(
                "There is no voice \"{voice}\", so it used {DEFAULT_VOICE}."
            )),
        );
    }
    if asked.is_empty() {
        return (None, None);
    }
    if let Some(saved) = voices
        .saved
        .iter()
        .find(|name| name.to_lowercase() == asked.to_lowercase())
    {
        return (Some(saved.clone()), None);
    }
    // A Kokoro id means nothing to the server: its own voice it is.
    if KOKORO_VOICES.contains(&asked) {
        return (
            None,
            Some(format!(
                "{asked} is a Kokoro voice, so it used the server's own voice."
            )),
        );
    }
    (Some(asked.to_string()), None)
}

/// A number as the page prints it: `2`, not `2.0`.
fn plain(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

/// Parse and clamp the arguments, or say what is wrong.
pub fn parse_args(args: &Value, voices: &Voices<'_>) -> Result<SpeechArgs, String> {
    let text = trimmed(args.get("text"));
    if text.is_empty() {
        return Err("generate_speech needs the \"text\" to speak.".into());
    }
    let length = text.chars().count();
    if length > SPEECH_MAX_CHARS {
        return Err(format!(
            "The text is {length} characters; the most is {SPEECH_MAX_CHARS}. Split it into parts."
        ));
    }
    let mut notes = Vec::new();
    let (voice, note) = voice_for(trimmed(args.get("voice")), voices);
    notes.extend(note);
    let seed = args.get("seed").and_then(Value::as_u64);
    let asked = args
        .get("speed")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .unwrap_or(1.0);
    let speed = asked.clamp(MIN_SPEED, MAX_SPEED);
    if speed != asked {
        notes.push(format!(
            "Speed set to {} ({}–{}).",
            plain(speed),
            plain(MIN_SPEED),
            plain(MAX_SPEED)
        ));
    }
    let path = trimmed(args.get("path"));
    if !path.is_empty() && !path.to_lowercase().ends_with(".wav") {
        return Err("path must end in .wav.".into());
    }
    let title = trimmed(args.get("title"));
    Ok(SpeechArgs {
        text: text.to_string(),
        voice,
        speed,
        seed,
        title: if title.is_empty() {
            title_of(text)
        } else {
            title.to_string()
        },
        path: path.to_string(),
        overwrite: args.get("overwrite").and_then(Value::as_bool) == Some(true),
        notes,
    })
}

const LINES_SHAPE: &str = "lines must be a list of {voice, text}.";

/// The file name of `path` without its folder or `.wav`.
fn stem_of(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or("");
    match name.len().checked_sub(4) {
        Some(cut) if name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(".wav") => {
            &name[..cut]
        }
        _ => name,
    }
}

/// The `lines` list, also sent as a JSON string, or what is wrong with the call.
fn raw_lines(args: &Value) -> Result<Vec<Value>, String> {
    let lines = match args.get("lines") {
        Some(Value::String(json)) => {
            serde_json::from_str::<Value>(json).map_err(|_| LINES_SHAPE.to_string())?
        }
        Some(other) => other.clone(),
        None => Value::Null,
    };
    let lines = match lines {
        Value::Array(lines) if !lines.is_empty() => lines,
        _ => return Err(LINES_SHAPE.into()),
    };
    if !trimmed(args.get("text")).is_empty() {
        return Err("Give \"text\" or \"lines\", not both.".into());
    }
    if !trimmed(args.get("path")).is_empty() {
        return Err("With lines, give each line its own path.".into());
    }
    if lines.len() > SPEECH_MAX_LINES {
        return Err(format!(
            "There are {} lines; the most is {SPEECH_MAX_LINES} a call. Split them.",
            lines.len()
        ));
    }
    Ok(lines)
}

/// Parse `lines`, one [`SpeechArgs`] a line, or say what is wrong. A line's
/// voice and speed default to the call's; `seed` and `overwrite` are the
/// call's for every line.
pub fn parse_lines(args: &Value, voices: &Voices<'_>) -> Result<Vec<SpeechArgs>, String> {
    let mut parsed: Vec<SpeechArgs> = Vec::new();
    let mut chars = 0;
    for (i, line) in raw_lines(args)?.iter().enumerate() {
        let n = i + 1;
        if !line.is_object() {
            return Err(format!("Line {n} must be {{voice, text}}."));
        }
        let path = trimmed(line.get("path"));
        let or_the_calls = |key: &str, own: Option<&Value>| match own {
            Some(value) if !value.is_null() => value.clone(),
            _ => args.get(key).cloned().unwrap_or(Value::Null),
        };
        let voice = match trimmed(line.get("voice")) {
            "" => args.get("voice").cloned().unwrap_or(Value::Null),
            own => Value::String(own.to_string()),
        };
        let title = match trimmed(line.get("title")) {
            "" => stem_of(path),
            own => own,
        };
        let one = serde_json::json!({
            "text": line.get("text"),
            "voice": voice,
            "speed": or_the_calls("speed", line.get("speed")),
            "seed": args.get("seed"),
            "title": title,
            "path": path,
            "overwrite": args.get("overwrite"),
        });
        let one = parse_args(&one, voices).map_err(|e| format!("Line {n}: {e}"))?;
        if !one.path.is_empty() {
            let taken = parsed
                .iter()
                .position(|earlier| earlier.path.to_lowercase() == one.path.to_lowercase());
            if let Some(first) = taken {
                return Err(format!(
                    "Lines {} and {n} both save to {}.",
                    first + 1,
                    one.path
                ));
            }
        }
        chars += one.text.chars().count();
        parsed.push(one);
    }
    if chars > SPEECH_MAX_CHARS {
        return Err(format!(
            "The lines are {chars} characters together; the most is {SPEECH_MAX_CHARS}. Split them."
        ));
    }
    Ok(parsed)
}

/// A note when the audio is far shorter than the text should take: Kokoro
/// without its phoneme data makes a second of noise for any text.
pub fn short_note(text: &str, speed: f64, seconds: f64) -> Option<String> {
    let expected = text.chars().count() as f64 / CHARS_PER_SECOND / speed;
    if expected < 3.0 || seconds >= expected * 0.3 {
        return None;
    }
    Some(format!(
        "It came out {} s long, far shorter than this text takes (about {} s): it is probably broken, so tell the user.",
        seconds.round(),
        expected.round()
    ))
}

/// What was spoken, as the cache has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Spoken {
    pub hash: String,
    pub seconds: f64,
    pub engine: Engine,
    /// Said when something was dropped on the way.
    pub note: Option<String>,
}

/// The tool's answer for one spoken line.
pub fn answer(args: &SpeechArgs, made: &Spoken, url: &str, saved: Option<&str>) -> String {
    let voice = args.voice.as_deref().unwrap_or("the server's own voice");
    // The server makes a new take each time, so its hash tells two apart.
    let take = match made.engine {
        Engine::Server => format!(
            ", {:.2} s, take {}",
            made.seconds,
            made.hash.get(..12).unwrap_or(&made.hash)
        ),
        Engine::Kokoro => String::new(),
    };
    let mut lines = vec![
        format!(
            "Made \"{}\" ({}, voice {voice}{take}).",
            args.title,
            minutes_and_seconds(made.seconds)
        ),
        format!("Put ![{}]({url}) in your answer.", args.title),
    ];
    lines.extend(saved.map(str::to_string));
    lines.extend(args.notes.iter().cloned());
    lines.extend(made.note.clone());
    lines.extend(short_note(&args.text, args.speed, made.seconds));
    lines.join(" ")
}

/// The engine Settings → Audio → Speech engine picks.
pub fn engine_of(db: &InstanceDb) -> Engine {
    if text_setting(db, "speechBackendKind") == "llama-server" {
        Engine::Server
    } else {
        Engine::Kokoro
    }
}

/// Speak `args` into the audio cache with the chosen engine.
async fn speak(
    media: &TurnMedia,
    args: &SpeechArgs,
    engine: Engine,
    ctx: &ToolExecContext,
) -> Result<Spoken, String> {
    let overrides = super::video_binary_overrides(ctx);
    speak_for(
        &media.host,
        (&media.db, &media.user),
        args,
        engine,
        owner_of(ctx),
        overrides,
    )
    .await
}

/// [`speak`] for a chat or Code session `owner`, or none (a job's line),
/// stretching with the video tools `overrides` names.
pub async fn speak_for(
    host: &MediaHost,
    (db, user): (&InstanceDb, &UserDb),
    args: &SpeechArgs,
    engine: Engine,
    (conversation_id, code_session_id): (Option<String>, Option<String>),
    overrides: crate::video::binaries::BinaryOverrides,
) -> Result<Spoken, String> {
    let title = (!args.title.is_empty()).then(|| args.title.clone());
    if engine == Engine::Kokoro {
        let voice = args.voice.clone().unwrap_or_else(|| {
            let saved = voice_setting(db, user);
            if saved.is_empty() {
                DEFAULT_VOICE.to_string()
            } else {
                saved
            }
        });
        let made = crate::tts::synthesize_to_cache(
            &host.koko,
            &host.sidecars,
            host.data_dir.as_deref().ok(),
            user,
            &host.audio_dir()?,
            args.text.clone(),
            voice,
            Some(args.speed as f32),
            title,
            conversation_id,
            code_session_id,
        )
        .await?;
        return Ok(Spoken {
            hash: made.hash,
            seconds: made.seconds,
            engine,
            note: None,
        });
    }

    let model = text_setting(db, "speechServerModelId");
    if model.is_empty() {
        return Err("No speech model is chosen — Settings → Audio → Speech engine.".into());
    }
    let key = api_key(db, &text_setting(db, "speechServerApiKeyId")).await;
    let made = crate::speech_server::synthesize_to_cache(
        host.user_data(),
        user,
        text_setting(db, "speechServerBaseUrl"),
        key,
        model,
        args.text.clone(),
        args.voice.clone(),
        args.seed,
        None,
        title.clone(),
        conversation_id.clone(),
        code_session_id.clone(),
    )
    .await?;
    let mut spoken = Spoken {
        hash: made.hash,
        seconds: made.seconds,
        engine,
        note: made.note,
    };
    // The server can't change pace, so a speed other than 1 is applied after.
    if (args.speed - 1.0).abs() > 0.001 {
        let stretched = crate::tts::stretch_cached(
            user,
            &host.audio_dir()?,
            spoken.hash.clone(),
            args.speed,
            title,
            conversation_id,
            code_session_id,
            overrides,
        )
        .await?;
        spoken.hash = stretched.hash;
        spoken.seconds = stretched.seconds;
    }
    Ok(spoken)
}

/// Speak what `args` asks for; its answer, or why it was not made.
async fn run_one(
    media: &TurnMedia,
    args: &SpeechArgs,
    engine: Engine,
    ctx: &ToolExecContext,
) -> Result<String, String> {
    let target: Option<SaveTarget> = if args.path.is_empty() {
        None
    } else {
        Some(prepare_save(ctx, &args.path, args.overwrite)?)
    };
    let made = speak(media, args, engine, ctx)
        .await
        .map_err(|e| format!("Could not make it: {e}"))?;
    let saved = match &target {
        Some(target) => Some(save_cached_audio(media, target, &made.hash).await),
        None => None,
    };
    let url = cache_url("haruspex-audio", &made.hash);
    Ok(answer(args, &made, &url, saved.as_deref()))
}

/// Settings → Audio → Voice, as the turn's user chose it
/// (`settings::personal`).
fn voice_setting(db: &InstanceDb, user: &UserDb) -> String {
    haruspex_core::settings::personal::value_for(db, user, "ttsVoice")
        .as_ref()
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// `generate_speech`.
pub async fn run(media: &TurnMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let engine = engine_of(&media.db);
    let default_voice = match voice_setting(&media.db, &media.user) {
        saved if saved.is_empty() => DEFAULT_VOICE.to_string(),
        saved => saved,
    };
    let saved: Vec<String> = match (engine, media.host.voices_root()) {
        (Engine::Server, Ok(root)) => crate::voices::list(&root)
            .into_iter()
            .map(|voice| voice.name)
            .collect(),
        _ => Vec::new(),
    };
    let voices = Voices {
        engine,
        default_voice: &default_voice,
        saved: &saved,
    };

    if args.get("lines").is_some_and(|lines| !lines.is_null()) {
        let lines = match parse_lines(args, &voices) {
            Ok(lines) => lines,
            Err(e) => return failed(e),
        };
        // One after another. A line that fails doesn't stop the rest; only
        // when none is made is the answer an error.
        let mut said = Vec::new();
        let mut not_made = 0;
        for (i, line) in lines.iter().enumerate() {
            match run_one(media, line, engine, ctx).await {
                Ok(text) => said.push(format!("Line {}: {text}", i + 1)),
                Err(e) => {
                    not_made += 1;
                    said.push(format!("Line {}: Not made: {e}", i + 1));
                }
            }
        }
        if not_made == lines.len() {
            return failed(said.join("\n"));
        }
        if not_made > 0 {
            said.push(format!(
                "{not_made} of {} lines were not made.",
                lines.len()
            ));
        }
        return ToolOutput::ok(said.join("\n"));
    }

    let parsed = match parse_args(args, &voices) {
        Ok(parsed) => parsed,
        Err(e) => return failed(e),
    };
    match run_one(media, &parsed, engine, ctx).await {
        Ok(text) => ToolOutput::ok(text),
        Err(e) => failed(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn kokoro() -> Voices<'static> {
        Voices {
            engine: Engine::Kokoro,
            default_voice: "am_adam",
            saved: &[],
        }
    }

    fn server(saved: &'static [String]) -> Voices<'static> {
        Voices {
            engine: Engine::Server,
            default_voice: "am_adam",
            saved,
        }
    }

    #[test]
    fn text_is_needed_and_has_a_longest() {
        assert_eq!(
            parse_args(&json!({}), &kokoro()).unwrap_err(),
            "generate_speech needs the \"text\" to speak."
        );
        let long = "a".repeat(SPEECH_MAX_CHARS + 1);
        assert_eq!(
            parse_args(&json!({ "text": long }), &kokoro()).unwrap_err(),
            "The text is 12001 characters; the most is 12000. Split it into parts."
        );
    }

    #[test]
    fn a_call_gets_the_settings_voice_a_title_and_normal_speed() {
        let parsed = parse_args(
            &json!({ "text": "  The quick brown fox jumps over the lazy dog.  " }),
            &kokoro(),
        )
        .unwrap();
        assert_eq!(parsed.voice.as_deref(), Some("am_adam"));
        assert_eq!(parsed.speed, 1.0);
        assert_eq!(parsed.title, "The quick brown fox jumps over…");
        assert_eq!(parsed.text, "The quick brown fox jumps over the lazy dog.");
        assert!(parsed.notes.is_empty());
        // A short text is its own title, without its full stop.
        let short = parse_args(&json!({ "text": "Hello there." }), &kokoro()).unwrap();
        assert_eq!(short.title, "Hello there");
    }

    #[test]
    fn a_voice_kokoro_has_not_got_is_said_and_replaced() {
        let parsed = parse_args(&json!({ "text": "hi", "voice": "narrator" }), &kokoro()).unwrap();
        assert_eq!(parsed.voice.as_deref(), Some("af_heart"));
        assert_eq!(
            parsed.notes,
            ["There is no voice \"narrator\", so it used af_heart."]
        );
    }

    #[test]
    fn a_server_speaks_in_a_saved_voice_or_its_own() {
        let saved: &'static [String] = Box::leak(Box::new(["Morgan".to_string()]));
        let own = parse_args(&json!({ "text": "hi" }), &server(saved)).unwrap();
        assert_eq!(own.voice, None);
        // By name, whatever its case.
        let named =
            parse_args(&json!({ "text": "hi", "voice": "morgan" }), &server(saved)).unwrap();
        assert_eq!(named.voice.as_deref(), Some("Morgan"));
        // A Kokoro id means nothing to the server.
        let kokoro_id =
            parse_args(&json!({ "text": "hi", "voice": "af_sky" }), &server(saved)).unwrap();
        assert_eq!(kokoro_id.voice, None);
        assert_eq!(
            kokoro_id.notes,
            ["af_sky is a Kokoro voice, so it used the server's own voice."]
        );
    }

    #[test]
    fn speed_is_held_to_its_range_with_a_note() {
        let fast = parse_args(&json!({ "text": "hi", "speed": 5 }), &kokoro()).unwrap();
        assert_eq!(fast.speed, 2.0);
        assert_eq!(fast.notes, ["Speed set to 2 (0.5–2)."]);
        let slow = parse_args(&json!({ "text": "hi", "speed": 0.1 }), &kokoro()).unwrap();
        assert_eq!(slow.notes, ["Speed set to 0.5 (0.5–2)."]);
        let fine = parse_args(&json!({ "text": "hi", "speed": 1.25 }), &kokoro()).unwrap();
        assert!(fine.notes.is_empty());
    }

    #[test]
    fn a_path_has_to_be_a_wav() {
        assert_eq!(
            parse_args(&json!({ "text": "hi", "path": "voice.mp3" }), &kokoro()).unwrap_err(),
            "path must end in .wav."
        );
        assert!(parse_args(
            &json!({ "text": "hi", "path": "audio/Voice.WAV" }),
            &kokoro()
        )
        .is_ok());
    }

    #[test]
    fn lines_take_their_own_voice_and_file_and_the_calls_defaults() {
        let lines = parse_lines(
            &json!({
                "voice": "af_sky",
                "speed": 1.5,
                "overwrite": true,
                "lines": [
                    { "text": "Who goes there?", "path": "audio/guard_01.wav" },
                    { "text": "A friend.", "voice": "am_liam", "speed": 1, "title": "Reply" }
                ]
            }),
            &kokoro(),
        )
        .unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].voice.as_deref(), Some("af_sky"));
        assert_eq!(lines[0].speed, 1.5);
        assert_eq!(lines[0].title, "guard_01");
        assert!(lines[0].overwrite);
        assert_eq!(lines[1].voice.as_deref(), Some("am_liam"));
        assert_eq!(lines[1].speed, 1.0);
        assert_eq!(lines[1].title, "Reply");
    }

    #[test]
    fn lines_also_arrive_as_a_json_string() {
        let lines = parse_lines(
            &json!({ "lines": "[{\"text\":\"one\"},{\"text\":\"two\"}]" }),
            &kokoro(),
        )
        .unwrap();
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn a_wrong_lines_call_says_what_is_wrong() {
        let wrong = |args: Value| parse_lines(&args, &kokoro()).unwrap_err();
        assert_eq!(wrong(json!({ "lines": [] })), LINES_SHAPE);
        assert_eq!(wrong(json!({ "lines": "not json" })), LINES_SHAPE);
        assert_eq!(
            wrong(json!({ "text": "hi", "lines": [{ "text": "a" }] })),
            "Give \"text\" or \"lines\", not both."
        );
        assert_eq!(
            wrong(json!({ "path": "a.wav", "lines": [{ "text": "a" }] })),
            "With lines, give each line its own path."
        );
        assert_eq!(
            wrong(json!({ "lines": ["a"] })),
            "Line 1 must be {voice, text}."
        );
        assert_eq!(
            wrong(json!({ "lines": [{ "text": "a" }, { "voice": "af_sky" }] })),
            "Line 2: generate_speech needs the \"text\" to speak."
        );
        assert_eq!(
            wrong(json!({ "lines": [
                { "text": "a", "path": "x/Line.wav" },
                { "text": "b", "path": "x/line.wav" }
            ] })),
            "Lines 1 and 2 both save to x/line.wav."
        );
        let many: Vec<Value> = (0..41).map(|_| json!({ "text": "a" })).collect();
        assert_eq!(
            wrong(json!({ "lines": many })),
            "There are 41 lines; the most is 40 a call. Split them."
        );
    }

    #[test]
    fn the_answer_names_the_voice_the_player_and_what_went_wrong() {
        let args = parse_args(
            &json!({ "text": "Welcome to the show.", "title": "Intro", "speed": 3 }),
            &kokoro(),
        )
        .unwrap();
        let made = Spoken {
            hash: "ab".repeat(32),
            seconds: 75.2,
            engine: Engine::Kokoro,
            note: None,
        };
        assert_eq!(
            answer(&args, &made, "haruspex-audio://localhost/x", Some("Wrote intro.wav.")),
            "Made \"Intro\" (1 min 15 s, voice am_adam). Put ![Intro](haruspex-audio://localhost/x) \
             in your answer. Wrote intro.wav. Speed set to 2 (0.5–2)."
        );
    }

    #[test]
    fn a_servers_answer_tells_its_takes_apart() {
        let saved: &'static [String] = Box::leak(Box::new([]));
        let args = parse_args(&json!({ "text": "Hello.", "title": "Hi" }), &server(saved)).unwrap();
        let made = Spoken {
            hash: "0123456789abcdef".repeat(4),
            seconds: 1.234,
            engine: Engine::Server,
            note: Some("The seed was dropped.".into()),
        };
        assert_eq!(
            answer(&args, &made, "u", None),
            "Made \"Hi\" (1 s, voice the server's own voice, 1.23 s, take 0123456789ab). \
             Put ![Hi](u) in your answer. The seed was dropped."
        );
    }

    #[test]
    fn speech_far_shorter_than_its_text_is_called_out() {
        let text = "a".repeat(150); // about 10 s at normal speed
        assert_eq!(
            short_note(&text, 1.0, 1.0).as_deref(),
            Some("It came out 1 s long, far shorter than this text takes (about 10 s): it is probably broken, so tell the user.")
        );
        assert_eq!(short_note(&text, 1.0, 9.0), None);
        // Too short a text to judge.
        assert_eq!(short_note("Hello.", 1.0, 0.1), None);
    }
}
