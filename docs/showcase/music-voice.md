---
title: Music & voice
description: Make and change songs, hear answers read aloud, record voiceovers, save your own voice, and talk to the assistant instead of typing.
---

## Make a song

Ask for a song with a length, mood or your own lyrics. The assistant writes the style tags and lyrics, and the song plays in the answer.

Tab: Chat
Required settings: Settings → Music generation → Music models (a llama-toolchest with ACE-Step or ACE Music, or an ace-server you run)

Prompt:

> A 45-second lo-fi track about rain on a tin roof.

Example output:

The assistant says what it made: style tags such as "lo-fi, mellow, piano, soft drums, slow", the lyrics with `[verse]` and `[chorus]` tags, the length and the seed. A player appears in the answer.

<!-- media: Chat answer with style tags, lyrics and the song player -->

Read more: music, media-skills

## Change a song

Restyle, redo a stretch, extend, trim, or add or pull out an instrument. Works on a song it made, or an audio file you drop on the message box.

Tab: Chat or Code
Required settings: Settings → Music generation → Music models with an ACE-Step model (ACE Music makes new songs, score covers and retakes); a base model such as ACE-Step 1.5 XL base for instrument changes

Prompt:

> Redo 0:30 to 0:45 with a guitar solo, then add 30 seconds at the end.

Example output:

The original is kept, and the new version plays as a new song in the answer.

<!-- media: two song players, the original and the changed version -->

Read more: music, media-skills

## Keep the tune, change the style

Make a cover that follows a song's score: the same melody and chords in a new style. Works on a song ACE Music made, or an ABC score in the working folder.

Tab: Chat or Code
Required settings: Settings → Music generation → Music models with ACE Music on llama-toolchest

Prompt:

> Make that last song a smoky jazz trio, same lyrics.

Example output:

The new song plays in the answer. It has the original's tune and length, sung over brushed drums, upright bass and piano.

<!-- media: two song players, the original and its jazz cover -->

Read more: music-scores, music


## Make sound effects for a game

Describe a sound and get several takes to pick from, saved as WAV files where the game loads them.

Tab: Code
Required settings: Settings → Sound effects → Sound models (a llama-toolchest with a sound-effect instance, such as MOSS-SoundEffect)

Prompt:

> Make three takes of a sword hitting a wooden shield, 2 seconds each, and save them as assets/sfx/sword_hit.wav.

Example output:

Three players appear on the step, one per take, with their seeds. The files are written as `assets/sfx/sword_hit-1.wav` to `sword_hit-3.wav`.

<!-- media: Code step with three sound-effect players and the saved file names -->

Read more: sound-effects
## Keep the start, retake the rest

Keep the opening of a song ACE Music made today and have it write everything after again, with the same lyrics, tempo and key.

Tab: Chat or Code
Required settings: Settings → Music generation → Music models with ACE Music on llama-toolchest

Prompt:

> I love the first 40 seconds of that one. Keep them and try the rest again.

Example output:

A new take plays in the answer. Its first 40 seconds match the original, and the chorus and ending are new.

<!-- media: two song players, the original and the retake -->

Read more: music-scores

## Make music for a game

Ask for a loop and the assistant saves it where your code loads its music.

Tab: Code
Required settings: Settings → Music generation → Music models

Prompt:

> Background music for the title screen at assets/bgm.mp3, an instrumental loop.

Example output:

The song plays on the step and is written to `assets/bgm.mp3`: an instrumental loop with no intro or outro. An existing file is kept unless you ask to replace it.

<!-- media: Code tab step with the song player and the saved file path -->

Read more: music, media-skills

## Hear an answer read aloud

Click the speaker icon on an answer, or press `F3`. It runs on your computer and starts after the first sentence.

Tab: Chat
Required settings: None

Prompt:

> Explain how a heat pump works, in a few paragraphs.

Example output:

Press `F3` and the answer is read aloud in the voice from Settings → Audio → Text-to-speech voice. Press `F3` again to stop.

<!-- media: answer with the speaker icon active while it is read aloud -->

Read more: speech

## Make a voiceover

The assistant writes the text for the ear, shows it with the voice it picked, and waits for your OK before recording a WAV file.

Tab: Chat or Code
Required settings: None

Prompt:

> /narrate a 30-second voiceover for my bakery's opening video, warm female voice

Example output:

The script appears first, in short sentences, with the chosen voice. After your OK the WAV plays in the answer; for a set length it is measured and recorded again faster or slower to fit.

<!-- media: narrate skill showing the script, then the WAV player -->

Read more: speech, media-skills

## Voice a scene for your game

Each character gets one voice, kept for all their lines, and every line is saved as its own WAV where the game loads its sounds.

Tab: Code
Required settings: None

Prompt:

> /narrate the innkeeper greets the player, the player asks for a room, and the innkeeper says it's two silver. Gruff man and young woman.

Example output:

The script appears first with a voice for each character. After your OK all three lines are made in one go, a player for each, saved under the game's sound folder with names like `innkeeper_greet.wav`, and a table lists character, line and file.

<!-- media: narrate skill's script with two voices, then three line players -->

Read more: speech, media-skills

## Save your own voice and use it

Save a clean 5–30 s clip of yourself, then ask for speech in your voice. Only use your own voice, or one you have clear permission to use.

Tab: Chat or Code
Required settings: Settings → Audio → Speech engine → llama.cpp server; Settings → Audio → Saved voices

Prompt:

> Save my voice from ep012/raw/cam.mp4, then say "welcome back to the workshop" in my voice.

Example output:

The assistant picks 10–20 s of you speaking with no music and asks you to confirm it is your voice. Once saved, it speaks the line in that voice into a WAV that plays in the answer.

<!-- media: confirmation prompt for the saved voice, then the test line player -->

Read more: speech, video-skills

## Talk instead of typing

Hold the microphone button, or hold `F2`, and speak. Let go and what you said is sent. It runs on your computer.

Tab: Chat, Notebooks, Code or Shell
Required settings: None

Prompt:

> What's a good name for a grey cat?

Example output:

The words you said are sent as a message, and the assistant answers as if you had typed them.

<!-- media: holding the microphone button, then the transcribed message in Chat -->

Read more: voice

## Have a conversation

Right-click the microphone button and choose **Conversation**, or press `Ctrl + Shift + F2`. Talk, hear the answer, and talk over it to change course. It runs on your computer, on speakers or a headset.

Tab: Chat, Notebooks, Code or Shell
Required settings: None

Prompt:

> What's the weather like in Halifax this weekend? … Just Saturday. … Stop.

Example output:

Haruspex says that it is looking it up, then starts to speak the forecast. "Just Saturday" over it ends that answer, and the next one is about Saturday only. "Stop" ends it. Your words and the answers are in the chat as text.

<!-- media: the header's conversation sign and the glowing microphone ring, with the spoken exchange in Chat -->

Read more: conversation, voice

## Talk to it from your phone

With Remote control on, open its web page on your phone, tap the arrow beside the microphone button and choose **Conversation**. Your voice goes only to the computer Haruspex runs on. Keep the page open and the screen on.

Tab: a phone's browser on your network
Required settings: Settings → Remote control → Let your other computers use this Haruspex

Prompt:

> What should I pack for a weekend in Halifax? … It's going to rain.

Example output:

Haruspex answers aloud from the phone's speaker. "It's going to rain" over it ends that answer, and the next one has a raincoat in it. The chat is on the computer as well.

<!-- media: Remote control's web page on a phone with the arrow's menu open, then the conversation sign in the header -->

Read more: conversation, remote-control

## Approve a command by voice

In a conversation, Haruspex reads out what it wants to run and waits for your word. Anyone in the room can approve, so keep that in mind.

Tab: Code
Required settings: None

Prompt:

> Run the tests, please. … Approve.

Example output:

"It wants to run: npm test. Shall I?" After "approve" the tests run, and Haruspex tells you the result. "No" refuses, and the dialog stays on screen for a click.

<!-- media: Code tab with the command dialog open during a conversation -->

Read more: conversation

## Speak to it in French

Pick your language in Settings → Audio → Spoken language and push-to-talk writes down what you say in it. It knows 14 languages; Whisper large-v3-turbo knows about 99.

Tab: Chat, Code or Shell
Required settings: Settings → Audio → Spoken language

Prompt:

> Quel est un bon nom pour un chat gris ?

Example output:

The words you said are sent in French, and the assistant answers in French.

<!-- media: Spoken language in Settings → Audio, then a French message in Chat -->

Read more: voice

## Dictate a long message

Turn on constant listening with `Shift + F2`. Each phrase is added to the chat box when you pause; say "send it" to send, or "delete that" to remove the last phrase.

Tab: Chat, Notebooks, Code or Shell
Required settings: None

Prompt:

> Let's plan the garden for next spring… we want tomatoes along the fence… delete that… beans along the fence and tomatoes by the shed… send it

Example output:

The box fills a phrase at a time: "delete that" removes the phrase about tomatoes, and "send it" sends the rest, leaving the words "send it" out. Listening carries on for the next message.

<!-- media: chat box filling during constant listening, with the glowing microphone ring -->

Read more: voice

## Make a song with Suno

Add Suno from the catalog's sign-in servers and approve Haruspex on Suno's page. The assistant can then write a song description, make the song with Suno, and find songs in your Suno library. It asks before each song, since each one uses your Suno credits.

Tab: Chat
Required settings: Settings → MCP servers → Add from the catalog → Suno → Add, then Sign in

Prompt:

> Make a 90-second upbeat synth-pop song about a cat who runs a bakery, and tell me how many credits I have left.

Example output:

The assistant asks before calling Suno's song tool, waits for the song, and answers with its title and a link to it in your Suno library, then your remaining credits.
<!-- media: Chat with the Suno approval prompt and the finished song's link, beside the signed-in Suno server card -->

Read more: mcp-servers
