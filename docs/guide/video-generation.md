---
title: Video generation
description: Video models on ComfyUI, llama-toolchest or OpenRouter, which model makes a clip, start and end pictures, making someone speak, sound, clip length, cost, and where clips are kept.
---

# Video generation

A ComfyUI or llama-toolchest server, or OpenRouter, can make short video clips. It is off until you add a video model in Settings → Video generation.

Editing footage is on the `video-editing` page; making a clip larger, on the `video-upscaling` page.

## Add a video model

Open Settings → Video generation and press **Add model**. Choose the **Backend**, enter the **Server address** (`http://host:8188` for ComfyUI, `http://host:3000` for llama-toolchest) and pick an **API key** from Settings → API keys if the server needs one. If your chat model comes from a toolchest, its address and key are filled in. Press **Probe**, then choose the **Model**; with only one, it is chosen for you.

Use ↑ and ↓ to set the order; clear a box to stop using a model but keep it. **Check all** finds models a server no longer has, to turn off or remove.

## Install a model into ComfyUI

A ComfyUI entry lists the four models Haruspex can run there, with their licence and size, and **Install** for any whose files are missing:

- **Wan 2.2 TI2V 5B**: from a prompt or a picture, 24 fps, up to 5 s. Apache 2.0.
- **Wan 2.2 I2V 14B**: from a picture, and to an end picture, 16 fps, up to 5 s. Apache 2.0.
- **Wan 2.2 S2V**: a person in a picture says some speech, 16 fps, up to 4.8 s. Apache 2.0.
- **LTX-2.3**: from a prompt or a picture, with its own sound. Its licence allows commercial use only below a revenue threshold, so you're asked before it downloads.

Install downloads into ComfyUI here, goes through ComfyUI-Manager elsewhere, or lists the files to copy by hand. ComfyUI 0.39 or later has every node these need.

On llama-toolchest, add models in llama-toolchest. A stopped instance starts when Haruspex first uses it.

## Use a video model on OpenRouter

Choose **OpenRouter** as the **Backend**, pick an **API key** (Settings → Inference's OpenRouter key is filled in) and a **Model**, such as Veo 3.1 or Wan 3.0; **Probe** shows its price. Set its **Resolution** (720p unless you choose) and **Most per clip ($)**: a clip that would cost more goes to the next model; 0 is no limit. Prompts and pictures go to OpenRouter; each clip is paid from the key's credit. OpenRouter can't cancel a clip once sent: **Cancel** stops the wait, but the clip is still paid for. Models make clips of set lengths (Veo: 4, 6 or 8 s); the nearest is used. A clip's result says what it cost, and Settings → Video generation keeps a total until you press **Reset**.

## Choose which model makes a clip

Haruspex uses the first model in the list that can make what you asked for: a picture to start from, one to end on, speech, or sound. A model that doesn't answer, or turns a clip down before sending it (over its cost limit), passes it to the next, with a note. Name a model to use only it: "make it with LTX-2.3".

## Make a clip

Ask in Chat or the Code tab: "a five-second clip of a fox running through snow". You can ask for portrait, a seed to repeat one, a clip with sound, or give a picture from the conversation (or an image file in the working folder) to start from. With an end picture too, the clip moves from one to the other.

To keep a character, product or style the same across clips, give up to three reference pictures; the clip need not start on them. On OpenRouter, Wan 3.0, Seedance 2 and Runway models take them; with a start picture too, some models ignore them.

A clip takes minutes, so it runs in the background. It gets a card with its progress and **Cancel**, and is in the **Tasks** list (see the `chat-conversations` page). When it's done, the assistant places it in the conversation, where it plays; **Save as…** under the player saves a copy. The result names the backend that made it; the card folds into the step once it's done (click the step to see it). With a working folder set, ask "save it as fox.webm" to save it there, then or later.

If Haruspex closes first, the clip is picked up when it reopens, if the server still has the job. With the window closed, clips still run in the background (see the `tray` page).

## Make someone speak

With a speaking model (Wan 2.2 S2V), a picture of a person and some speech make a clip of them saying it: "make this portrait say 'hello, welcome to the channel'". The speech can be made in the conversation first (see the `speech` page) or be a sound file in the working folder.

- The clip is as long as the speech, up to about 5 seconds. Longer speech is refused before anything is sent: split it at its pauses.

## Continue a clip

With the video tools on (see the `video-editing` page), ask "continue that clip: the fox walks into the trees". The assistant saves the clip's last frame and starts the next clip from it.

## Sound

LTX-2.3 and speaking clips have sound; Wan clips are silent. The assistant says whether a clip has sound.

## How long a clip can be

The model's own size and length are used unless you ask. The assistant knows each model's longest clip, also shown on its row in Settings → Video generation; a longer request is cut to fit, with a note. A video-sequence job plans its clips to that length. On llama-toolchest the limit is what each instance was measured for; measure it larger on its Server page for longer clips.

## Where clips are kept

Haruspex keeps its own copy of each clip beside your songs. A clip that belongs to a chat or a Code session stays until you delete that chat or session. Settings → Music generation → **Clear unused audio** clears unused clips too.

## What it doesn't do

- The bundled image engine makes no video.
- It doesn't run your own ComfyUI video workflows.
- It can't change a clip once made, or add sound to a silent one.
- Clips are WebM, or MP4 from OpenRouter.
- The Shell assistant and scheduled jobs don't make clips.
