---
title: Voice input
description: Talking to the assistant instead of typing, push-to-talk, dictating with constant listening, the "send it" and "delete that" commands, and picking the speech model and spoken language.
---

# Voice input

Haruspex turns speech into text with Cohere Nano, a small speech model that runs on your computer's processor. Nothing you say leaves it. The first time, the model is downloaded (about 470 MB).

Voice input works in the Chat tab, the Shell tab's assistant sidebar, the Code tab and a notebook's chat, the panel beside it in the Notebooks tab.

## Talk instead of typing: push-to-talk

Hold the microphone button, or hold `F2`, and speak. Let go and what you said is sent as a message. On the button, press `Esc` or move the pointer off it to throw the recording away.

In the Notebooks tab, open a notebook first. `F2` and `Shift + F2` show its chat if it is hidden. If the chat can't take a message yet, because it is still reading a document you dropped on it or the notebook is on another computer whose agent is working, what you said stays in the box.

## Talk from a browser

On the web page for Settings → Remote control, or on haruspex-server, push-to-talk records with the microphone of the device you're using, and the computer Haruspex runs on turns it into text. The browser asks to use the microphone the first time; the page has to be open over HTTPS, as it is. A spoken conversation works there too (see the `conversation` page). Constant listening needs the desktop app.

## Dictate with constant listening

For brainstorming or a long message, right-click the microphone button and choose **Constant listening**, or press `Shift + F2`. The microphone stays on, and each phrase you say is added to the end of the chat box when you pause. Nothing is sent until you say so, and you can type or edit in the box while it listens.

- Say **"send it"** at the end of a phrase to send the box. The words "send it" are left out, and listening carries on for the next message.
- Say **"delete that"** to remove the last phrase it added. This works once, and only while the box still ends with that phrase. "Strike that" and "scratch that" work too, said on their own.
- Click the microphone button, or press `Shift + F2` again, to stop.

While it listens the button has a glowing ring, which spins while a phrase is being turned into text. In the Shell tab's sidebar, "send it" waits until the assistant has finished answering. Say it again then.

## When it stops or pauses by itself

- It stops when you switch tab, conversation, notebook, or Code or Shell session, so text never lands in the wrong box.
- It stops after 5 minutes without speech, and when the microphone is unplugged or the computer's sound stops working. A message says so. On Linux it may go on instead when the microphone is unplugged: with another microphone that is connected, or, while another program plays sound, by waiting until you plug one in. A message then asks whether the microphone is muted.
- It pauses while an answer is read aloud, or audio or video plays in the page, so it doesn't type out what the speakers say. It carries on afterwards.

## Pick the speech model

Settings → Audio → **Speech model**:

- **Cohere Nano (14 languages)**: the default. It needs no graphics card memory.
- **Whisper large-v3-turbo (about 99 languages)**: for a language Nano doesn't know. It is a 1.6 GB download, shared with the video tools, runs on the graphics card, and finds out the language itself.

A change counts from the next time you press the microphone. The model starts when you first speak and stops five minutes after you last used it.

Settings → Audio → **Audio input (microphone)** picks the microphone. Silence comes back as nothing rather than as made-up words.

## Speak another language

With Cohere Nano, Settings → Audio → **Spoken language** names the language you speak: English (the default), Arabic, Chinese, Dutch, French, German, Greek, Italian, Japanese, Korean, Polish, Portuguese, Spanish or Vietnamese. Naming it helps with short phrases. **Detect** finds it out from each phrase, for when you switch between languages. "Send it" and "delete that" are English only.

## A message says "The microphone sends no sound. Is it muted?"

The microphone sends complete silence, which even a quiet room never is. Check these:

- the mute button on the microphone or headset (some mute themselves);
- the microphone in your system's sound settings;
- Settings → Audio → **Audio input (microphone)**, in case it names another one. On a web page, the browser picks the microphone.

Push-to-talk says it when you let go. Constant listening says it after four seconds, keeps listening, and says it again only when sound has come back and stopped once more. A microphone or program that cuts out all sound while nobody speaks (a noise gate) brings the message too: set it to let a little through.

## A message says voice input uses Whisper

When Cohere Nano can't be downloaded or can't start, voice input uses a whisper model you already have, and a message says so once. It goes back to Nano by itself. For another language than English, only large-v3-turbo stands in.

## What it doesn't do

- It doesn't read answers aloud by itself. To talk and hear the answers, right-click the microphone button, or tap the arrow beside it on a touch screen, and choose **Conversation** (see the `conversation` page). To hear one answer, click the speaker icon or press `F3` (see the `speech` page).
- Text arrives a phrase at a time, after each pause, not word by word.
- Push-to-talk, constant listening and a conversation can't run at once: only one can use the microphone.
- It doesn't type into other apps.
