---
title: A spoken conversation from a script
description: Send a microphone to Haruspex and play its speech from your own page or script, through Remote control's WebSocket /api/v1/voice: its messages, limits and close codes.
---

# A spoken conversation from a script

`/api/v1/voice` is a WebSocket on Remote control's HTTP API. Your page or script sends the sound of a microphone and gets back what was said. It also sends sentences to speak and gets their sound. To connect, see the `remote-control-api` page. It needs the **Drive** permission, and guests can't use it.

It hears and speaks, and nothing more: to have a model answer, send what was said with `chat.send` or `session.send`, and pass the answer back a sentence at a time.

`GET /api/v1/voice/ready` says whether you can start, as `{"ready": …, "reason": …}`.

## Start

Send `{"type":"start","takeTurns":false}` within 10 seconds of connecting. With `takeTurns` on, it doesn't listen while it speaks: use that when your side can't take the echo of its speech out of the microphone, as a browser can. The first start may take minutes, since it downloads the speech models. `Started` says that it listens.

The speech model is the one in Settings → Audio → Speech model. The spoken language and the conversation voice are your own settings.

## Sound

- **The microphone** goes up as binary messages: 16 kHz, mono, 16-bit little-endian, 20 ms in each. Keep sending while nobody talks, because it tells the time by this sound. Samples that are all 0 count as a muted microphone.
- **Speech** comes down as binary messages: the sentence's `id` in 4 bytes (little-endian), then 24 kHz, mono, 16-bit sound.

## What you send

Each is a JSON text message with a `type`:

- `say` (`id`, `text`): speak a sentence, up to 4000 characters. Use a new number for each `id`.
- `hush`: drop everything that is left to say.
- `resume`: go on after an interruption.
- `hold` (`on`): stop listening and speaking for a while, or go on.
- `played` (`id`, `done`): with `done` false when a sentence starts to sound, and again when it goes on after a pause. With `done` true when it has sounded to its end.
- `silent` (`latencyMs`): your speakers have gone quiet, after a pause, a clear or the last sentence. `latencyMs` is how much later the microphone stops hearing them.

`played` and `silent` matter: they are how it tells its own voice from yours. When a `silent` doesn't come, it waits 2 seconds.

## What you get

- `output` with an `action`: `pause` and `resume` your speakers, `clear` drops all the speech you have, and `end` (`id`) says that nothing more comes of that sentence.
- `UserSpeaking` (`speaking`), then `Utterance` (`text`, `interrupted`) or `Dismissed`, for a cough or its own voice. After an `interrupted` one, speech stays paused until you send `resume` or `hush`.
- `Speaking` and `Spoken` (`id`), `SpeechIdle` when nothing is left to say, `Held` and `TakingTurns`.
- `Notice` (`message`): another voice or speech model took over. `Error` (`message`): something failed, with the `id` of a sentence that couldn't be spoken.
- `NoSound`: the microphone's samples have all been 0 for four seconds, so it may be muted. It comes once, until there is sound again.
- `Stopped`: the conversation is over.
- `alive`, every 20 seconds.

## How it ends

Close the socket to end the conversation. Haruspex closes it with one of these codes, after an `Error` that says why:

- 4001: the same sign-in started another conversation. Each has one at a time.
- 4002: there are 4 conversations already, the most it holds.
- 4003: Haruspex was installed without its speech programs.
- 4004: the device's access ended.
- 4005: Haruspex stopped or is starting again.
- 4006: a speech model couldn't be downloaded or started.

It also ends when a message is over 64 KB, when two pings in a row get no answer, or when your side takes no sound for 10 seconds.

## What it doesn't do

- It keeps no sound and doesn't write down what was said, in a log or anywhere else.
- It doesn't take the echo of its speech out of your microphone.
