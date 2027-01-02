---
title: Settings reference (tools)
description: What the Settings sections for cameras, the Shell and Code tabs, images, music, sound effects, 3D models, video, guest chat, remote control, feedback and licences hold, and their defaults.
---

# Settings reference (tools)

The rest of Settings is on the `settings` page. Click the gear in the header to open Settings; **← Back** closes.

## Cameras

- **Add camera**: Network or USB. **Pan/tilt**: None, ONVIF or UVC (Linux). **Permission**: Ask (default) or Allow.
- **Ambient log**: off. **Keep entries for**: 7 days.
- **Trusted servers**: none.

See the `cameras` and `camera-log` pages.

## Shell

The Shell tab's terminal and its assistant.

- **Shell binary**: blank, for `$SHELL`.
- **Recent shell commands attached to each chat message**: 3.
- **Include your shell history file in prompts**: on.
- **Max output bytes per captured command**: 8192.
- **Max steps per turn**: off by default (runs until finished, pausing only if stuck); when on, pauses at the limit (5–500, default 40) to continue or wrap up. Turned on once by first-run setup for models up to 12B.
- **Start new shells with Full access**: off.
- **Command execution** (Full access): Auto.
- **Memory limit**: 50 % of RAM.

See the `shell` page.

## Code

The coding agent in the Code tab and the Shell's Full access.

- **Projects folder**: none. Where **New project** in the New session dialog makes its folders.
- **App Toolchest**: not connected. Your own server for the web apps you build. See the `app-toolchest` page.
- **run_command timeout**: 30 seconds.
- **Max steps per task**: off by default (runs until finished, pausing only if stuck); when on, pauses at the limit (5–500, default 40) to continue or wrap up. Turned on once by first-run setup for models up to 12B.
- **Auto-fix tries**: 3 Auto-fix turns per problem on a session's PR. See the `code-prs` page.
- **Subtasks**: Read only, Read and write, or Off. See the `code-subtasks` page.
- **Subtask steps**: 25 per subtask, 5 to 200. Shown unless Subtasks is Off.
- **Background log size**: 5 MB per process.
- **Additional system prompt**: empty.
- **Auto-approve commands**: off.
- **Files outside the folder**: off: a session's file tools only reach its folder. A session can choose for itself with **Files** in its header.
- **Helpers**: all on but Search and 3D (see `helpers`).

See the `code` page.

## Image generation

- **Backend**: None (default), ComfyUI, Bundled engine (where it can run), Lemonade, llama-toolchest or OpenRouter.

See the `images` page.

## Music generation

- **Music models**: none by default. Each is on llama-toolchest or ace-server; a song goes to the first that can make it.
- **Default length**: 30 seconds.

See the `music` page.

## Sound effects

- **Sound models**: none by default. Each is a sound-effect instance on llama-toolchest; a sound goes to the first whose server answers.

See the `sound-effects` page.

## 3D generation

- **3D models** and **Rigging models**: none by default. Each is on llama-toolchest; the first whose server answers is used, in the Code tab.

See the `3d-generation` page.

## Video generation

- **Backend**: None (default), llama-toolchest, ComfyUI or OpenRouter.
- **Most per clip ($)**, for an OpenRouter model: $2.
- What OpenRouter pictures and clips have cost since the last **Reset**, in Settings → Image generation and Settings → Video generation. It counts those made with the window closed or from a browser too.

See the `video-generation` page.

## Video editing

- **Let the assistant edit videos**: off. **ffmpeg and ffprobe**, **melt**: Automatic (the bundled ones).
- **Editor**: Shotcut. **Format**: 1080p, 60 fps. **Encoder**: x264. **Intro**, **Outro**: none.

See the `video-editing`, `video-cut` and `video-render` pages.

## Guest chat

- **Let people on your network chat with this Haruspex**: off. Uses HTTPS.
- **Who can connect**: **People with the link**.
- **Port**: Remote control's (8788), opened to your network while guest chat is on.
- Once on: a link and QR code, and guests you can disconnect.

See the `guest-chat` page.

## Remote control

Use this Haruspex from your other devices. Off; port 8788.

See the `remote-control` page.

## Users

On haruspex-server, for admins: who signs in, and who administers it.

See the `server-users` page.

## Feedback

- **Open feedback issue…**: a filled-in GitHub issue, API keys removed; check it first.
- **Save Full Diagnostics…**: saves logs to attach to the issue. From a browser, it downloads them.
- **Let the model report problems with Haruspex's tools**: off. See the `model-feedback` page.

See the `troubleshooting` page.

## Licences

Every open-source program and package Haruspex ships, with its licence text: the programs it runs beside itself (llama.cpp, whisper.cpp, FFmpeg and the rest), and the npm and Rust packages built into it. Open an entry to read its text. Type `npm` or `Rust` in the filter to list one kind.
