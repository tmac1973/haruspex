---
title: Sound effects
description: Setting up sound-effect models on llama-toolchest, making sound effects in Chat or the Code tab, several takes at once, saving them as WAV files, and where they are kept.
---

# Sound effects

Haruspex can have a llama-toolchest server make short sound effects: footsteps, a door, rain, an explosion, a menu click. It is off by default: nothing happens until you add a model in Settings → Sound effects.

## Turn it on

You need a llama-toolchest server with a sound-effect instance, such as MOSS-SoundEffect or Stable Audio 3. Instances are added in llama-toolchest.

Open Settings → Sound effects → **Sound models** and press **Add model**. If your chat model comes from a toolchest, its address and key are filled in; otherwise enter the **Server address** (`http://host:3000`) and an **API key** from Settings → API keys. Press **Probe**, then choose a sound instance as the **Model**. With only one, it is chosen for you. A stopped instance starts on first use.

To check a model, open its row and press **Make a test sound**. It makes one 3-second take of a door and plays it there, even when the model is switched off. **Stop** cancels it.

Some models ask for a credit where their sounds play: Stable Audio's sounds show "Powered by Stability AI" under the player, and its row says so.

Each row says how long a sound its model makes and how many takes it makes at once. With two or more models, a sound goes to the first whose server answers; a switched-off model is skipped. The assistant can also name one ("use Stable Audio").

## Make a sound effect

Ask in Chat or the Code tab: "the sound of a heavy wooden door creaking open". The assistant describes the sound for the model: what makes it, the material, the space. The sound plays in the answer. A take takes about a second on Stable Audio and half a minute or more on MOSS; the step shows your place in the queue, then which take is being made. Stopping the reply cancels it.

You can ask for:

- **A length**: 0.1 to 30 seconds, or the model's own limit. The default is 3 seconds.
- **Several takes**: "give me four versions". Each uses the next seed, so you can pick one. A model makes at most 8.
- **What to leave out**: "no music, no voices".
- **The same again with one change**: the seed is noted, so "the same, but with more echo" keeps the rest.

## Make sound effects in the background

Ask for sounds "in the background" (handy for many takes on a slow model) and the assistant carries on. They get a card with progress and **Cancel**, and are in the **Tasks** list (see the `chat-conversations` page). Then they play in the answer. If Haruspex closes first, the task fails; ask again.

## Save sound effects in a project

With a working folder set in Chat, or in the Code tab, ask to save it: "save it as sfx/door.wav". Several takes are saved as `door-1.wav`, `door-2.wav` and so on. An existing file is kept unless you ask to replace it. Sounds are 16-bit WAV files; the player's **Save as…** button (the arrow) saves one where you choose.

## Where sound effects are kept

Haruspex keeps its own copy of each take and deletes the job from llama-toolchest. A chat's or Code session's sounds stay until you delete it. They share the audio cache with songs: see the `music` page for **Clear unused audio**.

## What it doesn't do

- It makes sound effects only on llama-toolchest; it doesn't make music or speech (see the `music` and `speech` pages).
- It doesn't change a sound you already have.
- There is no test button in Settings: **Probe** checks the server and the model.
- Players use your system's default audio output, not the device in Settings → Audio.
- Each take is scaled so its loudest point is just under full volume.
