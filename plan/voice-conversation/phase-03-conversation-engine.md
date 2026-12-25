# Phase 03 — Conversation engine

**Depends on:** 01, 02 · **Enables:** 05, 08, 11, 12, 13, 15

## Goal
The part that listens and speaks at once, with no devices and no window. Mic samples and
sentences to speak go in; utterances and audio to play come out. It decides when your turn is
over, pauses speech when you talk, never acts on its own voice, and changes to taking turns when
echo can't be cancelled.

## Files touched
All in `src-tauri/crates/haruspex-services/src/voice/`:
- `events.rs`: `ConversationEvent`, `ConversationStop` (`#[ts(export)]`).
- `listener.rs`: end-of-turn state machine, pure.
- `speech.rs`: `SpeechOutput` trait and the speaking task.
- `self_echo.rs`: recognises its own words.
- `engine.rs`: `Conversation`, the worker thread and its traits.
- `mod.rs`: exports.

## Steps
1. `ConversationEvent`, tagged by `type`, each with `session: u32`: `Started`,
   `UserSpeaking { seq, speaking }` at every opening and close, `Utterance { seq, text,
   interrupted, quiet_ms, clean }`, `Dismissed { seq, own, failed }`, `Speaking { id }`, `Spoken { id }`,
   `SpeechIdle`, `Held { held }`, `TakingTurns`, `Error { message, id }`,
   `Stopped { reason: User | Device }`.
   - `interrupted`: speech was audible or queued at any time from the opening until this event.
   - `quiet_ms`: how long speech had been silent at its first voiced frame; 0 when it was audible.
   - `clean`: the 200 ms before its first voiced frame were mic audio that was not dropped and held
     no voice, so its first word can't be missing. Both count back from that frame, not from the
     opening, which comes 3 or 8 voiced frames later. It is false for an utterance that a hold or
     the 3-minute limit ended, since more may have followed.
   - `Spoken`: that id was heard to its end. It is never sent for speech that was cut or failed.
   - `own`: it was dismissed as the engine's own words (step 9). `failed`: it couldn't be transcribed.
2. Traits the host fills: `Transcribe { fn transcribe(&self, wav: Vec<u8>) -> BoxFuture<Result<String, String>> }`,
   `Synthesize { fn stream(&self, text: String, on: SampleSink) -> BoxFuture<Result<(), String>> }`,
   `SpeechOutput { play(id, Vec<f32>), pause(), resume(), clear(), audible() -> bool }`, and a
   sink for events. `EchoMode::Here` runs phase 01's canceller; `EchoMode::Upstream` trusts
   audio the browser has already cleaned. `ConversationOptions { echo: EchoMode, take_turns: bool }`.
   `Synthesize` is the only thing that knows which speech engine is used.
3. Worker thread: resample the mic to 16 kHz with `SincResampler`, cancel echo in 160-sample
   frames, regroup to 256-sample frames for earshot, and feed `Listener`. Voice is a score of 0.5.
4. `Listener` constants, in 16 ms frames:
   - Opens after 3 voiced frames, or 8 (128 ms) while speech is audible.
   - Keeps 20 frames from before the opening.
   - `CHECK` = 13 frames of quiet (208 ms): ask the turn detector, and start transcribing the
     same audio at once so neither waits for the other.
   - `RECHECK` = 38 frames (608 ms) when the first answer was "unfinished".
   - `HARD_END` = 188 frames (3 s): the turn ends whatever the detector says.
   - A detector error counts as "unfinished".
   - Speech before the turn ends drops both results and carries on with the same utterance.
   - Under 10 voiced frames (160 ms) is not speech. Constant listening's 19 would drop "No."
5. The speech models hear 30 s at most. At a check, if the audio not yet kept is over 8 s, so that a
   long turn still ends quickly on a slow processor, keep its
   transcript and start a new piece. With no pause at all, cut at 28 s, at the quietest frame of
   the last 2 s. The utterance is the pieces joined, and ends after 3 minutes whatever happens.
6. Barge-in: on opening while any samples are left to play, audible or not, call `pause()` at once. Then:
   - no speech, or an empty transcript → `Dismissed`, and the engine calls `resume()` itself;
   - text → `Utterance { interrupted: true }`; speech stays paused until the caller sends
     `resume` or `hush`.
7. Speaking: `say(id, text)` queues; one task streams each to `play`. `hush` cancels the stream in
   flight, empties the queue, calls `clear()` and leaves the output unpaused, so the next `say` is
   heard. `Speaking` is sent as each id becomes audible, `Spoken` when it ends, and `SpeechIdle` when
   nothing is left. A failed synthesis sends `Error` with the id and goes on to the next. Silence in
   the audio is held back until more sound follows it, and at most 200 ms of it is played at the end
   of a sentence, so `Spoken` doesn't come late.
8. Never start speaking over the user: while an utterance is open or being transcribed, or while
   held (step 11), queued speech waits. It plays when the hold ends, after `Dismissed`, or after the caller answers the `Utterance` with
   `resume`; `hush` drops it.
9. `self_echo.rs`: an utterance is the engine's own words, and becomes `Dismissed { own: true }`,
   when it opened while speech was audible or within 300 ms after, and its words match what was
   playing:
   - 3 or more words: at least 60% of them, in order (80% with `EchoMode::Upstream`, which has no
     echo statistics);
   - 1 or 2 words: all of them, in order;
   - and, with `EchoMode::Here`, `residual_likelihood` reached `ECHO_LIKELY` while it was open.
   "What was playing" runs from 1 s before the opening until the close. A word's time is its share
   of its sentence's letters, over the length of the sentence's audio, give or take 500 ms.
10. Taking turns: enter it for the rest of the session after 2 of step 9's utterances. With
    `EchoMode::Here`, also when, over 5 s of playback, the mic sits at least 10 dB above its quiet
    level (the median of the last 10 s with no speech playing and no voice), ERLE stays under 3 dB and `residual_likelihood` is at least `ECHO_LIKELY` for half of
    it. Headphones with a noisy room fail the last test, so they stay full duplex. Send
    `TakingTurns` once, or right after `Started` when `take_turns` was set. From then on, drop
    mic audio while speech is audible and for 400 ms after. Step 8 means speech never starts
    during an utterance, so none is cut in half.
11. `hold(source, on)`, with `source` `Page` or `ReadAloud`: held while either is on, so one ending
    doesn't release the other. A hold pauses speech that is playing, and nothing plays until every
    hold has ended, whatever `Dismissed` or `resume` does. Starting a hold ends an open utterance as if its turn were over,
    then drops mic audio, keeps speech waiting and sends `Held`. There is no idle timeout. A failed transcription
    sends `Error`, then `Dismissed { failed: true }`.

## Build gate
As phase 01, plus `./scripts/export-ipc-types.sh` with no drift.

## Test plan
Fakes for every trait and a scripted clock:
- Finished speech is sent after one check; unfinished speech with a 1 s gap is one utterance;
  a detector that always says "unfinished" still ends at 3 s.
- Speech resumed while a check is running loses nothing and sends nothing early.
- 45 s of talk gives one utterance with every piece in order.
- Barge-in calls `pause` within 10 frames of the first voiced one; a cough resumes; real words wait.
- `hush` stops a stream in flight, and no sample of an old id plays afterwards.
- After `hush`, the next `say` is audible, also when the output had been paused.
- A sentence queued while the user is speaking waits, then plays after `Dismissed`, and the
  utterance is `interrupted`.
- Its own sentence heard back, with echo likely, is dismissed; the second time gives
  `TakingTurns`. The same words with echo unlikely arrive, as does "use the other file" said
  just after it was spoken.
- A one-word leak ("approve", "two") with echo likely is dismissed and counts towards taking
  turns; "stop" said over other words arrives.
- A sentence queued while an utterance is still being transcribed makes that utterance `interrupted`.
- An utterance that opens right after dropped audio isn't `clean`; an ordinary one after 200 ms of
  quiet is, and its `quiet_ms` is right to a frame.
- A read-aloud and a page hold that overlap release only when both have ended. Speech pauses at the
  first and carries on after the last, also after a `resume` in between.
- "Approve" cut by a hold, or by the 3-minute limit, isn't `clean`.
- Loud noise during playback with echo unlikely doesn't give `TakingTurns`.
- 60 s of voice with no pause is cut into pieces under 30 s; 4 minutes ends at 3.
- `take_turns` from the start sends `Started`, then `TakingTurns`.
- The phase 02 fixtures played through the synthetic room give the right utterances.

## Commit
`feat(voice): add the conversation engine`

## Rollback
Revert the commit. Nothing outside the module uses it yet.
