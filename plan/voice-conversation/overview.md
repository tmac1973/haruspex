# Voice Conversation — Project Overview

## Problem

Voice input in Haruspex stops halfway. Push-to-talk sends one message per key press.
Constant listening keeps the mic open, but it only dictates: phrases pile up in the
composer until you say "send it", and the answer appears as silent text. To hear it you
click the speaker icon or press F3, and the mic is deaf while it plays.

So you can't ask for something from across the room, hear what came of it, correct it and
carry on. The open issue "Hands-free voice conversation mode"
(https://github.com/tmac1973/haruspex/issues/1119) lists the missing parts: sending without
a command, reading replies aloud as they stream, not hearing itself, talking over a reply,
and knowing when the speaker has finished.

## Goals

- Right-click any mic button → **Conversation** turns on a spoken, full-duplex conversation
  with that chat or session. `Ctrl+Shift+F2` toggles it for the current tab, and a click on
  the mic button turns it off.
- You talk normally. Haruspex works out when you have finished, sends what you said, does
  the work with its usual tools, and answers aloud.
- Speech is written down by Cohere Transcribe 2 Nano, for push-to-talk and constant listening too.
- Replies are spoken by Pocket TTS, in a preset voice or a copy of one of your saved voices.
- The mic stays open while Haruspex speaks, on speakers as well as headphones. Echo
  cancellation keeps it from hearing itself. Talk over it and it stops speaking and listens.
- Replies in this mode are written to be heard: a few spoken sentences, with code, tables and
  long detail left on screen. Speech starts with the first finished sentence.
- Someone who can't see the screen can have whole replies read, with a setting or by asking for it.
- During long work you hear short updates: the model's own remarks between tool calls, or the
  current step after a quiet stretch.
- Speech during a running turn steers it. Talk over an answer that is still being written and it
  ends there, so the next one comes at once. "Stop" or "cancel that", said alone, ends the turn.
- Questions and approvals are read out and answered by voice.
- "Hold on" pauses the conversation, and "I'm back" resumes it.
- It works in the Chat tab, the Shell tab's assistant sidebar, the Code tab and the notebook
  chat panel, which gets a mic button with push-to-talk and constant listening too.
- After the desktop app, it works in a browser on Remote control and haruspex-server.

## Non-goals

- A speech-to-speech model. This stays speech to text → the user's chat model → text to
  speech, so every tool, skill and backend keeps working.
- A wake word, or starting by itself. The mode is always turned on by hand.
- Telling speakers apart. Anyone in the room can talk to it, and approve an action.
- Spoken "always allow". Voice approves one action at a time; lasting grants stay a click.
- Spoken commands in languages other than English. Conversation itself can use any language
  the chosen speech model understands, but the chosen voice's language decides how replies sound.
- Pocket TTS for anything but conversations: reading answers aloud, `generate_speech` and video
  narration keep the engines they have.
- Pocket TTS's models for other languages. Its English one is used; Kokoro's voices stay available.
- A mic on notebook cards, or dictation into other apps.
- Conversation with a session on another computer (instance sync). The menu item is disabled
  there, with the reason in its tooltip.
- Guest chat on Remote control. Only the owner's web client and haruspex-server users get it.
- Cancelling sound that Haruspex doesn't play itself, such as music from another app or a TV.
- Changing how push-to-talk or constant listening work in the composers that already have them. They
  only get the new speech model.
- Replacing whisper in the video tools, which need the time of each word.

## Users & primary flow

Anyone who uses Haruspex by voice, with hands or eyes busy elsewhere.

1. Right-click the mic in a chat → **Conversation**. The first time, the speech, turn-detection
   and voice models download. That chat's mic button shows the conversation state, and an
   indicator in the window names the conversation it belongs to. Other chats' mics are off until
   it ends.
2. "What's the weather doing this weekend… in Halifax?" At the pause after "weekend" the turn
   detector hears an unfinished thought and waits. After "Halifax" it sends. The words appear
   as an ordinary user message.
3. If no words are ready after about 3 seconds, Haruspex says something short ("Let me
   think"). While it searches, it speaks the model's remarks as they come.
4. The answer is spoken sentence by sentence while it streams on screen.
5. The user talks over it: "just Saturday". Speech pauses as soon as they start. A cough or
   "mm-hm" lets it carry on where it stopped. Real words end the speech and go to the model,
   as steering while the turn still works and as a new message when it has ended. An answer that
   is still being written ends there too, and what is written of it stays.
6. The model wants to run a command. Haruspex says what the command is and asks. "Approve" or
   "yes, do it" runs it once, "no" refuses, and anything else makes it ask again. The dialog is
   on screen the whole time and can still be clicked.
7. The user switches to another tab to look at a file. The conversation carries on with the
   chat it started in.
8. "Hold on." It stops reacting while the user talks to someone else. "I'm back" resumes.
9. A click on its chat's mic button, the indicator's ×, or `Ctrl+Shift+F2` turns it off. A click on the
   indicator itself goes back to the conversation. Once it is taking turns, a click on the mic
   while it speaks only silences it, since talking over it doesn't work then.

## Constraints

- Tauri 2 + Svelte 5 runes. On the desktop, capture (`src-tauri/src/audio.rs`, cpal) and
  playback (`src-tauri/src/tts.rs`, rodio) are both in Rust, so echo cancellation has to be
  there too. The webview never opens the mic.
- Echo cancellation needs the exact samples being played as its reference. Songs, videos and
  previews play in the webview, outside that path, so the mic holds while they are audible,
  as it does for constant listening today.
- The listener (`src-tauri/src/voice_listen/`) already splits phrases with earshot and
  transcribes them in order. Conversation extends it.
  Constant listening's 800 ms phrase end and its hold during speech must not change.
- Pocket TTS and koko run on the CPU and give 24 kHz mono PCM a sentence at a time. They must keep
  up while the chat model, speech to text and possibly a GPU job are busy.
- Kyutai gives the model that copies voices only to people who accept their terms, so Haruspex
  doesn't host it. Only preset voices whose recordings allow any use are offered.
- One microphone user at a time (`MicLock`): push-to-talk, constant listening or
  conversation.
- New native code must build on Linux, Windows and macOS in CI. Pure Rust is strongly
  preferred to a C++ toolchain dependency. Two libraries were tried on 2026-12-24 and work:
  `sonora` 0.3 (BSD-3, a Rust port of WebRTC's echo canceller) in a simulated room, and
  pipecat's Smart Turn v3.2 (BSD-2, 8.7 MB) for the end of a turn, run by the ONNX Runtime that
  memory already uses. Real speakers are still to be tried, in phase 01.
- Audio stays on the machine Haruspex runs on. In a browser it goes only to that host, over
  the existing authenticated HTTPS connection.
- An approval by voice follows the same path and records as a click. It never widens a grant,
  and a server user's limits (`denied_tools`, `command_reach`) still apply.
- Spoken-style instructions apply to voice turns only. Typed messages in the same chat get
  normal answers.
- Conversation is off when the app starts and has no idle timeout, so the indicator must be
  visible from every tab while the mic is open.
- UI copy: one short sentence, details in `title` tooltips, Settings paths in full.
- Guide: a new `conversation` page (`voice.md` points at it; the other pages are full),
  `shortcuts.md` matching `src/lib/shortcuts.ts`, and a showcase card. Pages stay under 6 000
  bytes; `speech.md` and `notebooks.md` are already within 70 bytes of that.
- A new Tauri command or `#[ts(export)]` type means running `./scripts/export-ipc-types.sh`.

## Success criteria

- With a model that answers at once and thinking off, the first spoken word comes within
  2 seconds of the end of a finished sentence, on the user's desktop.
- A sentence with a 1-second pause in the middle is sent as one message.
- On laptop or desktop speakers at normal volume, a one-minute reply plays to the end, and
  Haruspex doesn't answer itself. With a mic that lets echo through, it may pause a few times for
  about half a second, and one stray phrase may be sent, before it changes to taking turns.
- Talking over a reply silences it within 300 ms, and the first word spoken is not lost.
- "Mm-hm" or a cough during a reply doesn't end it.
- With whole replies read, a reply with a table and a list is understood without looking at the screen,
  and so is everything that an approval allows.
- When echo can't be cancelled, the conversation changes to taking turns, says so once, and
  from then on never answers itself.
- "Stop" ends a running turn in all four places. Other speech during a turn reaches the model
  as steering in all four.
- A command approval can be approved and refused by voice. Unclear speech, or a phrase that
  only contains "approve", runs nothing.
- Switching tab, chat or session doesn't stop the conversation or send words elsewhere.
- Turning it off releases the microphone, and the OS mic indicator goes out.
- Push-to-talk, constant listening and F3 behave as before, apart from the speech model.
- The same conversation works from Chrome on a phone and on a desktop against Remote control.
- `cargo test`, `cargo clippy`, `npm run check`, `npm run lint`, `npm run test` and the Guide
  check pass on each phase.

## Decisions

- **Talking while it speaks** → the mic stays open with echo cancellation, on speakers too;
  speaking over it stops it.
- **End of your turn** → a small local model judges whether the thought is finished; an
  unfinished one waits longer, then sends after a few seconds of silence.
- **What is spoken** → the reply is written for speech. The voice starts with its first sentence and
  stops at the first table, code block, heading or list; the rest is on screen. Changed on 2026-12-25:
  it was "read in full, without code blocks", but in phase 06's live check the models wrote up to 202
  more words after saying that the details are on screen.
- **Hearing the whole reply** → a setting, off by default, for anyone who can't see the screen. All of
  the reply is read, tables too, and the model is told not to point at the screen. Code isn't read out:
  the voice says that it is there and how long it is. "Read the rest" does the same for one reply.
- **While it works** → short updates: the model's remarks between tool calls, or the current
  step when it has been quiet.
- **Speech during a turn** → steers it; "stop" or "cancel that" alone cancels it; talking over
  an answer that is still being written ends it, and what was said is the next message. Said while
  the voice is quiet, it waits for the answer's end, and Haruspex says that it will answer then. (Until
  phase 10, talking over it only silenced the speech, and the next answer waited until the old
  one was written: 34 seconds for a long report in Code.)
- **Stray speech** → everything counts while the mode is on; coughs and fillers are ignored;
  "hold on" pauses and "I'm back" resumes.
- **Questions and approvals** → voice answers all of them. Two exceptions follow from how they
  work: trusting a repository is a lasting grant, so it stays a click, and an email drafted from
  a browser opens in the desktop window, so it is answered there.
- **Answering while a question is still being read** → the answer counts and is said back ("Okay,
  Postgres."). An approval never counts then. Decided on 2026-12-25.
- **What a spoken approval needs** → a read-back, then a set phrase said on its own; one action
  only, and "always allow" stays a click.
- **Notebooks** → the chat panel gets the mic button with all three modes; cards don't.
- **Browser** → the desktop comes first; the browser is the last phases of this plan.
- **Switching tab or chat** → the conversation stays with the one it started in, with an
  indicator that names it and turns it off.
- **Idle** → it stays on until turned off, and is off after a restart.
- **Speech to text** → Cohere Transcribe 2 Nano, after a test on 2026-12-24: as accurate as whisper
  large-v3-turbo, and as fast on the processor alone as that is on the GPU. Whisper stays for the
  video tools and as the choice for languages outside Nano's 14.
- **Voice** → Pocket TTS, chosen after a test on 2026-12-24: it starts sooner than Kokoro, uses less
  CPU and memory, and can speak in a copy of a saved voice. The voice is set in Settings → Audio.
  Kokoro still reads answers aloud (F3), and is the fallback.
- **Thinking** → follows the existing Think toggle; a short remark after about 3 seconds
  without words.
- **Beside constant listening** → two menu items, "Constant listening" and "Conversation";
  only one on at a time.
- **Shortcut** → `Ctrl+Shift+F2`. `Ctrl+F2` was dropped because KDE uses it to switch desktops.
- **How it knows its own voice** → by sound, not by words: an echo stops when the speech pauses, and the
  canceller takes most of it away. Tested on room recordings on 2026-12-24, where leaked echo was never
  written down as the words that were playing.
- **When echo cancellation fails** → it changes to taking turns by itself for the rest of the
  conversation, with one notice.
- **Testing the libraries** → before the phases were written, in a scratch folder.
- **Where the logic lives** → the conversation's logic is TypeScript in the window; the audio
  engine is in `haruspex-services`. A conversation ends when its window or page closes.
- **How it ships** → one PR per phase. The menu item stays behind a hidden setting until the
  desktop version passes the speaker test, then the browser follows.
- **What a spoken approval doesn't read out** → Python code, a tool's details, an email's text and the
  end of a long command are only on screen, and Haruspex says so. With whole replies read, all of it is
  read out before it asks, Python code too, so nobody approves what they can't know. Decided on
  2026-12-25.
- **"Override"** → counts as "overwrite" at a file conflict, because the speech models tried often
  confuse the two.
- **Voice input's models** → whisper base.en leaves the list and its users move to Nano; the video tools
  fetch base.en themselves. Before the switch, Tim reads 24 lines into a mic, and Nano must do no worse
  than large-v3-turbo.
- **Copying a saved voice** → needs Kyutai's own file, which each user downloads and adds by hand.
- **A click on the mic** → turns the conversation off. When it is taking turns, a click while it speaks
  only silences it.
- **Phase order** → approved on 2026-12-24, with 16 phases. Phases 04 and 09 are visible as soon as they
  merge; conversation mode is hidden until phase 14.
