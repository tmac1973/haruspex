# Phase 03 — Conversation engine

**Depends on:** 01, 02 · **Enables:** 05, 08, 11, 12, 13, 15

## Goal
The part that listens and speaks at once, with no devices and no window. Mic samples and
sentences to speak go in; utterances and audio to play come out. It decides when your turn is
over, pauses speech when you talk, never acts on its own voice, and changes to taking turns when
echo can't be cancelled.

Step 9's rule was tried on 2026-12-24 on phase 01's five room recordings, with the pause simulated and
the echo fading out in 100 to 200 ms:

- It caught 102 of 109 leaks, and 88 of 90 openings with a canceller that did nothing. Over the five
  whole quiet halves, 26 s each, one leak got through, on the webcam.
- Of short things such as "Stop." said over speech, it lost at most 6 of 330 in a normal voice, 24
  of 320 that were 10 dB quieter, and 16 of 783 on headphones. In the first second of speech it lost
  14 of 202 in a normal voice.
- The browser's version caught 98 of 109 leaks and lost at most 4 of 330 and 45 of 320.

The numbers were chosen on the same recordings, from one room. Nearly all the leaks came from one webcam,
and the short things were computer voices. So phase 14 tries it again with a person.

The built engine was tried on them again, on 2026-12-24. That trial had known the quiet room and the
echo's delay from the start, and every recording began cold, with speech at once. A conversation begins
with quiet, so the replay now also puts 1 and 3 s of the quiet room first. It uses the echo's
real delay (224, 81, 85, 78 and 110 ms), which is up to 52 ms more than the canceller reports.
- From a cold start: nothing got through in any recording, the webcam included.
- After quiet, with the one canceller of then: one phrase got through on `windows-jlab`, both times, and one on `windows-webcam`, once in
  two. The canceller had taken only 3 to 5 dB off the first, in the first 3 s of speech. A person who
  talks over speech loses about as much, so 6 dB stays. Both microphones then took turns, after 7 s and
  after 4 or 15 s. The other three stayed full duplex.
- With a canceller that did nothing, two phrases got through on `desk`, where the echo is so weak that it
  passes for headphones, and none on the others. All five took turns within 5 s.
- `windows-jlab` passed phase 01's room check only because that starts cold. After quiet, the
  canceller leaks four or five short bursts in its first 9 s, whatever the engine does. A longer filter
  (26 or 40 blocks instead of 13) made it worse.
- The canceller mutes the first 60 to 270 ms of a voice that starts over speech. Whisper wrote "No, use the
  other file." down as "And we'll use the other file.", and lost the "So" of "So the thing". Nothing after
  that is missing. Phase 12 is safe, since it wants `interrupted` to be false.

### Three cancellers
Before phase 14 both faults above were worked on, with the same recordings. More than a hundred settings
of one canceller showed that none does both: what stops the leaks cuts holes in a voice that talks over
speech, and what keeps the voice whole leaks. So `EchoCanceller` now runs three, and `Cleaned` holds what
each leaves:
- `clean`, with the settings from before. The voice detector hears it, and step 9 judges by it. Both were
  chosen with it, and step 9 fails on the bad microphones with a gentler one.
- `strict` expects an echo to ring for longer (`ep_strength.default_len` 0.975 instead of 0.83). Over
  speech, 6 of the voiced frames in a row must hold a voice in it too before an utterance opens
  (`SURE_OVER_SPEECH`). 5 and 7 work as well. It doesn't open them alone, since a voice has holes in it.
- `gentle` lets an echo be about five times as loud next to a voice before it takes it down. It is what
  gets written down, so the first word is kept.

When nothing at all comes back of the speech, as on headphones, the engine hears the bare microphone
(`SelfEcho::no_echo`): at least 85% of the frames of speech within 4 dB of the quiet room, or under
-80 dBFS. A canceller expects an echo until it has learned better, and took a person for one in the first
seconds. At 75% the weak echo on `desk` passes for none, and comes back as phrases.

That lasts until 15% of the last 5 s of speech was heard, so it doesn't end by itself when an echo begins
during a reply: when headphones come off with the same output, or speakers are turned up. The bare
microphone then hands Haruspex its own words, up to five phrases in a row. So an utterance that opens over
speech is compared with what was played (`alike.rs`). An echo is the same sound a moment later; a person
isn't. A match of 9 or more makes it the engine's own, and the canceller has to prove itself again. An echo
that nothing takes out rings on past the stop, so up to 19 voiced frames after it still count as one here.

The five recordings with the echo let in from 24 moments of a reply on, 2 to 20 s after it began:

| Of 120 replays | Without the comparison | With it |
| --- | --- | --- |
| Its own words came back | 120 | 24 |
| Phrases of its own | 283 | 24 |
| Took turns | 89 | 15 |

What is left is one phrase at most each time: the first, when it scores under the limit. A person can score
as high by chance, and is then dismissed on headphones, unless they go on for 20 voiced frames after the
stop. So the limit weighs a rare fault against a common use. The last two columns are 61 phrases of real and
generated voices, each against 30 moments of a reply, and the 32 of them that last 0.64 s or less:

| Limit | Replays with a phrase of its own | A person's phrases | Short ones |
| --- | --- | --- | --- |
| 8 | 17 of 120 | 2.2% | 3.0% |
| 9 | 24 of 120 | 0.4% | 0.7% |
| 10 | 31 of 120 | 0.2% | 0.4% |

An echo can also get past a canceller that had worked for a minute. On 2026-12-26 Tim moved their chair during
two replies, and "So." and "I'm not sure." were sent. That was very likely Haruspex's own voice: it was saying
"I'm not quite sure where you're heading", the two phrases matched what was played with 11 and 12, and they
were 6 and 14 dB quieter than Tim. The canceller had taken only 2 and 3 dB off. The
comparison ran only while no echo had been heard, so it said nothing. Now it always runs, and how loud an
utterance is counts too (step 9). A match alone isn't enough here: the microphone holds the echo as well as
the person, so 6% of short phrases over speech score 9.

Phase 01's recordings again, with the echo's reflections changed at 24 moments of a reply, three times each,
and 180 generated phrases said over the reply at each loudness. The "good" microphones are those that passed
the room check:

| | Good, before | Good, now | Others, before | Others, now |
| --- | --- | --- | --- | --- |
| Phrases of its own, 216 and 144 replays | 10 | 1 | 16 | 3 |
| Took turns | 0 | 0 | 62 | 62 |
| Heard of a person at their usual loudness | 108 of 108 | 108 of 108 | 67 of 72 | 67 of 72 |
| 3 dB quieter | 107 of 108 | 107 of 108 | 60 of 72 | 53 of 72 |
| 6 dB quieter | 105 of 108 | 99 of 108 | 50 of 72 | 49 of 72 |

Its own phrases were "Okay.", "Thank you.", "So.", "Yeah." and the like. None of 26 stood in the sentence that
was being spoken, so their words can't tell.

The same day Tim took a microphone off hold twice while Haruspex spoke, and said "Stop." a second after the
second time. On hold it sends silence, which looks like headphones. So each time an echo began that the canceller didn't know. It
was its own, rightly, and the canceller had to prove itself again. That made the "Stop." Haruspex's own as well,
though it was as loud as Tim always is and matched what was played with only 6. The two echoes and the "Stop."
were three of its own within a minute, so it took turns for the rest of the conversation. Now an utterance that is
as loud as the user and unlike the speech is the user's before that proof too (step 9), and the first echo doesn't
count towards taking turns (step 10). Replayed, Tim's recording gives every "Stop.", one of them only without
the one 3 s before it: the replay talks on after a "Stop.", and three short phrases in 10 s are too many (step 10).

Phase 01's recordings, all five together, with a generated phrase begun 0.5 to 2.5 s after the echo began, or 0.2
to 2 s after a break in the sound. Runs with nobody speaking are counted under its own phrases and taking turns too:

| | Before | Now |
| --- | --- | --- |
| Echo begins: a person is heard, of 160 | 140 | 148 |
| Phrases of its own, 320 replays | 54 | 54 |
| Took turns, 320 replays | 39 | 20 |
| Break in the sound: a person is heard, of 200 | 142 | 157 |
| Phrases of its own, 400 replays | 1 | 1 |
| Took turns, 400 replays | 67 | 67 |

The table before this one stays as it was. A very short word is still easily lost in the first second or so after
an echo began: in a simulated room, 99 of 144 words of 0.3 or 0.4 s were heard, and 93 before.

Asking for a match in both halves of the last 512 ms instead loses more echoes for the same gain.

Nine pauses of 0 to 4 s, at the start or in the middle, on each of the five recordings; then the same with
four phrases said over each, written down by Nano:

| | One canceller | Three |
| --- | --- | --- |
| `desk`, `mac-jlab`, `windows-jlab`: phrases of its own, runs that took turns, of 27 | 6, 4 | 0, 0 |
| `mac`, `windows-webcam`: the same, of 18 | 4, 10 | 3, 4 |
| First word right, the three that passed, of 108 | 100 | 105 |
| The same, 6 dB quieter | 88 | 100 |
| First word right, the other two, of 72 | 53 | 59 |
| The same, 6 dB quieter | 45 | 47 |
| First word right with no echo, as on headphones, of 180 | 143 | 170 |
| Speech pauses after a voice begins, half of the time and 90% | 178, 226 ms | 184, 233 ms |

Three take 1.5% of a core on Tim's computer. A dev build optimizes their crates, since without that they
take 70%.

## Files touched
All in `src-tauri/crates/haruspex-services/src/voice/`:
- `events.rs`: `ConversationEvent`, `ConversationStop` (`#[ts(export)]`).
- `listener.rs`: end-of-turn state machine, pure.
- `speech.rs`: `SpeechOutput` trait and the speaking task.
- `self_echo.rs`: recognises its own voice.
- `ears.rs`: resampling, cancelling and voice detection, frame by frame.
- `alike.rs`: whether the microphone hears what was just played.
- `echo.rs`: `ECHO_LIKELY` goes, since nothing uses it.
- `engine.rs`: `Conversation`, the worker thread and its traits.
- `mod.rs`: exports.
- `engine_tests.rs`, `test_room.rs`: the engine's tests, and the synthetic room and voice clips that
  they share with `echo.rs` and `turn.rs`.

## Steps
1. `ConversationEvent`, tagged by `type`, each with `session: u32`: `Started`, `UserSpeaking { seq,
   speaking }` at every opening and close, `Utterance { seq, text, interrupted, quiet_ms, clean }`,
   `Dismissed { seq, own, failed }`, `Speaking { id }`, `Spoken { id }`, `SpeechIdle`, `Held { held
   }`, `TakingTurns`, `Error { message, id }`, `Stopped { reason: User | Device }`.
   - *Audible*, in every step here, means in the room: from the first sample played until the last
     one that isn't silence has reached the mic. With `EchoMode::Here` that is `delay_ms` after it
     was played, or 500 ms until 1 s of speech has been played. While `delay_ms` is still 0 after
     that, as it is on headphones, it is 100 ms once the canceller has proved itself (step 9), and
     500 ms before. With `EchoMode::Upstream` the caller says it: `speech_stopped(latency_ms)`,
     called in order with the mic audio. `latency_ms` can be below 0. So a slow speaker, such as a
     Bluetooth one, is still audible after its last sample was sent. The engine works all of this out
     itself, from the audio it is given and from `playing` and `played` (step 2). Silence is
     anything under -60 dBFS, which is what Kokoro ends its sentences with. Speech that has been
     silent for 2 s in the middle of a sentence has run dry, and is not audible until it goes on.
   - `interrupted`: speech was audible or queued at any time from the opening until this event.
   - `quiet_ms`: how long speech had been silent at its first voiced frame; 0 when it was audible.
   - `clean`: the 200 ms before its first voiced frame were mic audio that was not dropped and held
     no voice, so its first word can't be missing. Both count back from that frame, not from the
     opening, which comes 3 or 8 voiced frames later. It is false for an utterance that a hold or
     the 3-minute limit ended, since more may have followed, and when audio was dropped inside it.
   - `Spoken`: that id was heard to its end. It is never sent for speech that was cut or failed, or that
     had no sound in it, which gives an `Error`.
   - `own`: it was dismissed as the engine's own voice (step 9). `failed`: it couldn't be transcribed.
2. Traits the host fills: `Transcribe { fn transcribe(&self, wav: Vec<u8>) ->
   BoxFuture<Result<String, String>> }`, `Synthesize { fn stream(&self, text: String, on:
   SampleSink) -> BoxFuture<Result<(), String>> }`, `SpeechOutput { play(id, Vec<f32>), end(id),
   pause(), resume(), clear() }`, and a sink for events. `end` says that nothing more comes of an id.
   There is no `audible()`: an answer read from another thread can be older or newer than the audio
   being looked at. `room_audio(mic_rate)` makes the way in for audio, a `RoomAudio` that any thread may
   call and that never waits: `mic(samples)`, `speakers(samples)` with everything played, silence too,
   `playing(id)` when an id's first sample is played, and again when it goes on after a pause,
   `played(id)` after its last one, and `speech_stopped(latency_ms)`. They arrive in the order they
   are called in, and the mic's samples are the engine's only clock. When 2 s of either side are waiting,
   more is dropped, counted, and replaced by silence, so both sides stay in step.
   `EchoMode::Here` runs phase 01's
   canceller; `EchoMode::Upstream` trusts audio the browser has already cleaned.
   `ConversationOptions { echo: EchoMode, take_turns: bool }`. `Synthesize` is the only thing that
   knows which speech engine is used.
3. Worker thread: resample the mic to 16 kHz with `SincResampler`, cancel echo in 160-sample
   frames, regroup to 256-sample frames for earshot, and feed `Listener`. Voice is a score of 0.5.
4. `Listener` constants, in 16 ms frames:
   - Opens after 3 voiced frames, or 8 (128 ms) while speech is audible, of which the strict canceller
     confirms 6.
   - Keeps 20 frames from before the opening.
   - `CHECK` = 13 frames of quiet (208 ms): ask the turn detector, and start transcribing the
     same audio at once so neither waits for the other.
   - `RECHECK` = 75 frames (1.2 s) when the first answer was "unfinished". It was 38 (608 ms) until
     phase 14: the longer the quiet, the more the detector takes a pause for the end.
     Text that is written with dots at its end ("I need...") isn't over at this look either.
   - `HARD_END` = 188 frames (3 s): the turn ends whatever the detector says.
   - A detector error counts as "unfinished".
   - Speech before the turn ends drops both results and carries on with the same utterance.
   - Under 10 voiced frames (160 ms) is not speech. Constant listening's 19 would drop "No."
5. The speech models hear 30 s at most. At a check, if the audio not yet kept is over 8 s, so that a
   long turn still ends quickly on a slow processor, keep its
   transcript and start a new piece. With no pause at all, cut at 28 s, at the quietest frame of
   the last 2 s. The utterance is the pieces joined, and ends after 3 minutes whatever happens.
6. Barge-in: on opening while any samples are left to play, audible or not, call `pause()` at once.
   Then:
   - no speech, or an empty transcript → `Dismissed`, and the engine calls `resume()` itself;
   - text → `Utterance { interrupted: true }`; speech stays paused until the caller sends
     `resume` or `hush`. So the caller answers each `interrupted` one with either, also when nothing
     was left to say.
7. Speaking: `say(id, text)` queues; one task streams each to `play`. `hush` cancels the stream in
   flight, empties the queue, calls `clear()` and leaves the output unpaused, so the next `say` is
   heard. `Speaking` is sent as each id becomes audible, `Spoken` when it ends, and `SpeechIdle` when
   nothing is left. A failed synthesis sends `Error` with the id and goes on to the next. Silence in
   the audio is held back until more sound follows it, so the last sample of an id is sound and
   `Spoken` doesn't come late. At most 200 ms of the silence that a sentence ended with is played before
   the next one, if that is already waiting. Kokoro ends a sentence with 400 to 600 ms.
8. Never start speaking over the user: while an utterance is open or being transcribed, or while
   held (step 11), queued speech waits. It plays when the hold ends, after `Dismissed`, or after the
   caller answers the `Utterance` with `resume`; `hush` drops it.
9. `self_echo.rs` decides whether an utterance is the engine's own voice. Words can't tell: Nano writes
   leaked echo down as "Okay.", "Thank you." or "Two.", hardly ever as what was playing. Three facts can.
   An echo ends when the speech stops, and step 6 stops it as soon as a voice opens. The canceller
   takes most of an echo away, but little of a person. And what it lets through is quieter than the
   user, or sounds like what was played.
   - It judges every utterance with 10 or more voiced frames that opened while speech was audible or
     within 300 ms after. A shorter one isn't speech: step 4 dismisses it, with `own: false`.
   - *The stop* is 50 ms after speech stopped being audible, by the pause or by itself. An utterance
     that ends before the stop has nothing after it. While `delay_ms` is 0, it is 550 ms after the last
     sample, also on headphones: an echo that is weak enough to pass for headphones would otherwise
     go on after the stop, count as a person and never as a short one. On the `desk` recording that let
     five phrases through instead of two, and an echo 400 ms late never stopped.
   - Its own if the last 512 ms of it match what was played (see "Three cancellers") and it has fewer than
     20 voiced frames after the stop. A match is 9 or more when no echo has come back so far, as on
     headphones, or when the utterance is 5 dB or more quieter than the user's usual voice. Else it is
     15 or more. The canceller then has to prove itself again. With `EchoMode::Here` only.
   - When no echo has come back so far, anything else is the user's.
   - 10 or more voiced frames (160 ms) after the stop, or none before it: the user's.
   - Otherwise, with `EchoMode::Here`, it is its own when the canceller took 6 dB or more off its voiced
     frames before the stop, comparing the mic with the cleaned audio, or when it is 12 dB or more
     quieter than the user's usual voice. While the canceller hasn't proved itself, it is also its own,
     unless it is less than 5 dB quieter than the user's usual voice and matches what was played with
     less than 9.
   - The canceller has proved itself when, over the last 5 s of speech played, at least 30 frames
     were good and there were at least twice as many good as bad. Only frames with no utterance open
     count, while the reference, `delay_ms` earlier, is over -45 dBFS. A frame is good when the mic
     stays within 10 dB of the quiet room (headphones), or when the canceller takes 6 dB or more
     off. The quiet room is the quietest 200 ms of the last 60 s that isn't digital silence.
   - *After a break in the sound* (`RoomAudio::broke_off`, an underrun or overrun of the speakers or the
     mic) the canceller compares the mic with the wrong moment. For about a second it lets the echo
     through at full strength, and finds a delay that is too short by the length of the break. So it has
     to prove itself again, and the first 0.5 s of speech after the break don't count, since it still
     looks good then. Until it has, the delay is at least the one from before the break, and the stop is
     550 ms after the last sample. With breaks of 20 to 400 ms
     put in phase 01's recordings, none of 200 replays gives its own words back; before this, a break of
     200 ms did so nearly every time on the `desk` recording. When taking turns only the delay is kept,
     since nothing is heard over speech that could prove it again.
   - Otherwise, with `EchoMode::Upstream`, it is its own when its voiced frames are 12 dB or more
     quieter than the user's usual voice: the median of the last five utterances that opened with
     nothing playing. With none yet, it is its own.
   It decides at `CHECK`, or when a hold ends the utterance, without waiting for the transcript. When it
   is its own, it sends `Dismissed { own: true }` and lets speech carry on. So a leak costs a pause of
   about half a second.
10. Taking turns: enter it for the rest of the session at the first of these, where *short* means fewer
    than 10 voiced frames after the stop:
    - the third utterance that was its own within 60 s of playback. An echo that begins where none had
      come back doesn't count: the canceller couldn't have known it. A microphone that goes on and off
      hold does that each time;
    - the third short one within 10 s of playback that step 9 judged, whoever it said it was. Echo that
      is too loud for step 9 opens again as soon as speech starts: with a canceller that did nothing,
      the third came within 3.3 s. A person's short words seldom come that close together;
    - the fifth short opening of any length within 10 s of playback, so bursts of echo don't make a
      reply stutter.
    Send `TakingTurns` once, or right after `Started` when `take_turns` was set. From then on, drop mic
    audio while speech is audible and for 200 ms after, or for 700 ms after the last sample while
    `delay_ms` is 0, since a late echo may still come then. Step 8 means speech never starts during an
    utterance, so none is cut in half. The utterance that brings it about is dismissed with `own:
    true`, whoever step 9 said it was, so nothing is sent from then on that may be an echo.
11. `hold(source, on)`, with `source` `Page` or `ReadAloud`: held while either is on, so one ending
    doesn't release the other. A hold pauses speech that is playing, and nothing plays until every
    hold has ended, whatever `Dismissed` or `resume` does. Starting a hold ends an open utterance as
    if its turn were over, then drops mic audio, keeps speech waiting and sends `Held`. The mic stays
    off for 400 ms after the last hold has ended, as constant listening's does, since what was playing
    may still sound in the room. There is no idle timeout. A failed transcription sends `Error`, then
    `Dismissed { failed: true }`.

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
- A leak that ends with the pause, and that the canceller took 6 dB off, is dismissed whatever its words
  are ("Okay.", "approve", "two"). Speech carries on within 600 ms, and no `Utterance` comes. The third
  within 60 s of playback gives `TakingTurns`; three that are further apart don't.
- "Stop" said over speech arrives when it goes on after the pause, and also when it ends with the
  pause but the canceller took little off it. Nothing compares words, so a repeat of what was playing
  is no different.
- A canceller that takes nothing off: every opening is dismissed, and the third gives `TakingTurns`.
  With no echo at all, it has proved itself after about half a second of speech.
- Echo with a delay of 400 ms: a leak of a sentence's last word is dismissed, and nothing arrives with a
  `quiet_ms` that counts from before the echo had ended. The same while taking turns.
- Headphones for two minutes, then echo that isn't cancelled and comes 50 to 400 ms late, with no delay
  found: at most two leaks arrive before `TakingTurns`, and nothing after it, the last of the echo
  included.
- Upstream: a leak 20 dB under the user's usual voice is dismissed. Leaks as loud as the user
  arrive, and the third within 10 s of playback gives `TakingTurns`. Before the user has spoken
  once, one that ends with the stop is dismissed, and one that goes on arrives.
- A leak that a hold cuts short is dismissed.
- Five short words of a person over one long reply, 6 s apart, that all end with the stop and aren't
  taken for its own: all arrive, and there is no `TakingTurns`.
- A leak of 8 voiced frames after the last word gives `Dismissed { own: false }`, however often it
  comes, and the fifth within 10 s of playback gives `TakingTurns`.
- On headphones, with `delay_ms` at 0, "approve" 400 ms after the speech has a `quiet_ms` of at
  least 250.
- What only `strict` takes out opens nothing, and a voice that it lets through late is still whole.
- With no echo, a person is heard whom the canceller takes out.
- In the synthetic room, an echo that begins 4 to 12.5 s into a reply gives no `Utterance`. With no echo, the
  phase 02 fixtures said over the reply arrive whole.
- An ignored test replays phase 01's room recordings from the folder in `HARUSPEX_ROOM_CHECKS`, and
  fades the recorded echo out over 100 ms once a pause has reached the mic. It does so at once, after 1 s
  and after 3 s of quiet, with the canceller and with two that do nothing. The canceller's quiet halves
  give no `Utterance`, apart from one in a run of `windows-webcam`, which failed phase 01's check. The
  others give at most two. Another puts pauses in the middle, and has the phase 02 fixtures said
  over the speech: on the three that passed, nothing comes back, and at most one of 24 is missed.
  A third lets the echo in during the speech.
- A sentence queued while an utterance is still being transcribed makes that utterance `interrupted`.
- An utterance that opens right after dropped audio isn't `clean`; an ordinary one after 200 ms of
  quiet is, and its `quiet_ms` is right to a frame.
- A read-aloud and a page hold that overlap release only when both have ended. Speech pauses at the
  first and carries on after the last, also after a `resume` in between.
- "Approve" cut by a hold, or by the 3-minute limit, isn't `clean`.
- Loud noise that goes on through the pause doesn't give `TakingTurns`.
- 60 s of voice with no pause is cut into pieces under 30 s; 4 minutes ends at 3.
- `take_turns` from the start sends `Started`, then `TakingTurns`.
- The phase 02 fixtures said over a reply in the synthetic room, 6 dB louder than its echo, give the right
  utterances, and nothing after their first 320 ms is missing.

## Commit
`feat(voice): add the conversation engine`

## Rollback
Revert the commit. Nothing outside the module uses it yet.
