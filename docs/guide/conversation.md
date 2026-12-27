---
title: Spoken conversation
description: Talking with Haruspex and hearing it answer, on this computer, in a browser or on a phone; "stop" and "hold on", approving actions by voice, and choosing or copying its voice.
---

# Spoken conversation

You talk, Haruspex works out when you have finished, does the work, and answers aloud. The microphone stays open, so you can talk over it. All of it runs on your computer, apart from the model if you use a remote one.

## Turn it on and off

Right-click the microphone button and choose **Conversation**, or press `Ctrl + Shift + F2`. It works in the Chat tab, the Shell tab's assistant sidebar, the Code tab and a notebook's chat. The first time, it downloads the speech and voice models, about 700 MB.

It stays with the chat or session it started in, also when you switch tabs. The header shows what it is doing: click there to go back to that chat, or × to turn it off. Clicking the chat's microphone button or pressing `Ctrl + Shift + F2` turns it off too. It has no time limit, and it is off when Haruspex starts.

## Talk

Speak normally. A pause in the middle of a thought is fine: it waits for the rest. Only the start of an answer is read out, up to the first table, list or code, and the rest is on screen.

Start talking while it speaks and it goes quiet and listens. A cough or "mm-hm" lets it carry on. If it is still working, what you say steers the work. If it is still writing the answer, the answer ends there.

These work when they are all you say:

- **"Stop"** or **"cancel that"**: it stops talking and ends the work.
- **"Hold on"**: it stops listening to you, for when you talk to somebody else. **"I'm back"** brings it back, and it says what you missed.
- **"Read the rest"** or **"keep reading"**: it reads what it left on screen. After "stop", it goes on with the sentence that you cut off.

## What you hear while it works

It says what it is about to do, and "Let me think" when an answer takes more than three seconds. In long work it tells you the current step now and then.

## Answer questions and approve actions

It reads a question with its options. Say the number, the option or your own answer, also while it is still reading.

When it needs your OK, for example to run a command or send an email, it says what it wants to do and asks "Shall I?". When it has finished, say **"approve"** or **"yes, do it"**. **"No"** refuses, and **"say that again"** repeats it. For a file that exists, say "overwrite", "keep both" or "cancel". The window stays on screen, so you can click instead.

Know this before you approve by voice:

- **Anyone in the room can approve.** Haruspex can't tell voices apart.
- Python code, a tool's details, an email's text and the end of a long command are **only on screen**, unless whole replies are read aloud.
- An approval counts once. "Always allow" and trusting a folder need a click.

## Talk from a browser or a phone

It works the same on the web page for Settings → Remote control, and on haruspex-server. Your voice goes only to the computer Haruspex runs on. On a touch screen, tap the small arrow beside the microphone button and choose **Conversation**.

- Keep the page open and the phone's screen on. When you lock the phone or switch to another app, the conversation ends.
- If the connection drops, it tries again for a few seconds. It asks you to repeat what it may have missed.
- A second tab of the same browser takes the conversation over from the first.
- An email draft to look over opens in Haruspex on the computer, not in the browser.

## Have whole replies read aloud

If you can't see the screen, turn on Settings → Audio → Conversation voice → **Read whole replies aloud**. Then it also reads tables and lists, and everything you are asked to approve. Code in a reply isn't read out: it says that there is code and how long it is.

## Choose or copy a voice

Settings → Audio → **Conversation voice** has seven voices, your saved voices, and **Text-to-speech voice (Kokoro)**, which is the one that reads answers aloud. If your computer can't run the seven, Kokoro speaks.

To speak in a saved voice (see the `speech` page), it needs a file from Kyutai, who made the voice model. Pick the saved voice, press **Get the file…**, accept their terms, download it, and press **Add file…**. Only copy your own voice, or one you have clear permission to use.

## If it hears itself, or doesn't hear you

- **"Your speakers echo, so Haruspex listens after it speaks."** It couldn't keep its own voice out, so for the rest of this conversation you take turns. A click on the microphone button while it speaks silences it. Turning the conversation off and on tries again.
- **Talking over it doesn't work, or it answers itself:** use a headset, or turn the speakers down. Speak as loudly as you usually do. A word said just after you unmute the microphone or move can be missed, so say it again.
- **"The microphone sends no sound. Is it muted?"** The microphone or headset is probably muted. The conversation goes on when sound comes back. See the `voice` page.
- **It answers before you have finished:** keep talking. What you add steers it.
- **It writes the wrong words:** set Settings → Audio → **Spoken language**, and see the `voice` page.

## What it doesn't do

- "Stop", "approve" and the other set phrases are English only. You can talk in any language that voice input knows, but the voices are made for English.
- It doesn't tell people apart, and it can take a TV or another app's music for you. It waits while a song or video plays in Haruspex.
- It doesn't work in guest chat, or with a chat or session on another computer (see the `other-computers` page).
- It doesn't send a "thank you" said on its own, because speech models also write that for a cough.
- It can't start by itself: there is no wake word.
