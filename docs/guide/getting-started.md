---
title: Getting started
description: What Haruspex is, the first-run setup wizard, the Home, Chat, Jobs, Shell and Code tabs, and which guide page to read next.
---

# Getting started

Haruspex is a desktop AI app for research and coding that runs on your own computer. It works on Linux, Windows and macOS. There is no account to create and no telemetry.

## What Haruspex does

- **Runs the model locally by default.** Haruspex downloads a model that fits your graphics card and runs it itself. No separate server is needed.
- **Can use a bigger model elsewhere.** If your computer can't run the model you want, connect Haruspex to a server you already run (LM Studio, Ollama, vLLM, llama.cpp or any OpenAI-compatible server), or use hosted models through OpenRouter. See the `models` page.
- **Keeps your data on your device.** Conversations and answers are stored locally. Web searches go to the internet, and the optional cloud backend (OpenRouter) is off by default.
- **Researches the web** for current information, and can read and write files in a folder you choose.
- **Helps in a terminal**, and with Full access turned on, can edit files and run commands for you.

## First run: the setup wizard

The first time you open Haruspex, a wizard asks how you want to run the model:

1. **Download a model** (recommended). Haruspex checks your hardware (GPU, VRAM and RAM), shows the model it recommends, and lets you pick another from the list. You can also choose **Use existing GGUF file** to use a model you already have.

   With a graphics card of 8 to 24 GB and at least 32 GB of RAM, the wizard also offers **Larger model using system RAM**: Qwen 3.6 35B-A3B, which is smarter but slower. **Use this instead** picks it and turns on Settings → Inference → **Let models use system RAM**.

   On integrated graphics (a GPU that shares system memory), the wizard recommends Qwen 3.5 4B whatever memory it reports, as larger models are slow there. With 32 GB of RAM it also offers **Larger model**: Qwen 3.6 35B-A3B, about as fast. AMD's Strix Halo (Radeon 8060S) counts as a graphics card.

2. **Connect to an existing server** (advanced). Enter the address of an OpenAI-compatible server. Nothing is downloaded.

After a download, the wizard sends a short test question to the model. If it fails, **Retry** or **Skip**; the model may still work. Last it asks for **Lean** or **Full** (see the `lean-mode` page), then **Start chatting**.

Model files are several gigabytes. On a slow connection, **Choose a different model** switches to a smaller one mid-download.

To run the wizard again, use Settings → Inference → **Run Setup Wizard**. Your models and settings stay.

## The main tabs

| Tab       | What it is for                                                                                                                                                                                       |
| --------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Home**  | Cards at a glance: running jobs, and Code sessions that need you (see the `home` page).                                                                                                              |
| **Chat**  | Ask questions. The assistant can search the web, read and write files in a working folder, run Python, look at images, and use your email, calendar or other connected services if you turn them on. |
| **Jobs**  | Save a task and run it later, by hand or on a schedule: research, audit, guided planning, autonomous coding and asset generation.                                                                    |
| **Shell** | A real terminal with an assistant beside it. Read-only by default: it suggests commands for you to run.                                                                                              |
| **Code**  | A coding agent that works in one project folder: it edits files and runs commands, showing diffs and command output. On Windows, inside WSL.                                                         |

A dot on a tab means it is working. Lean mode shows Chat and Jobs only (see the `lean-mode` page).

The top of the window also has the server status (click it to open Settings → Inference), a light/dark toggle, the log viewer, the help list of keyboard shortcuts (**?** or F1), and Settings.

## Check what the model tells you

AI models make mistakes. They can state wrong facts with confidence, misread files, and suggest commands that are wrong or harmful. Small models make them more often than large cloud models.

The Shell assistant runs nothing by default. If you give it **Full access**, it runs commands in your real terminal: commands it flags as risky ask you first, but commands it thinks are safe run on their own. The Code tab works the same way in its project folder. Only use them on machines and projects you are willing to let the model change. Read every command before you run it, and keep backups.

## Ask Haruspex about itself

In Chat or the Shell assistant, ask things like "how do I add a calendar?" or "is memory on?". The assistant reads this guide, and how this copy of Haruspex is set up (the model, which features are on), before it answers, and says so when the guide doesn't cover something. Remote guests get the guide but not your setup.

## Where to go next

- `models` — choosing and downloading models, context size, your own server or OpenRouter.
- `lean-mode` — chat and research only, for small models.
- `chat` — web research, files, Python, voice, images and pictures in answers.
- `shell` — the terminal assistant, Read-only and Full access.
- `code` — the Code tab's coding sessions.
- `skills` — reusable instructions you run with `/name`, and repo `AGENTS.md` files.
- `jobs` — saved and scheduled tasks, and per-job models.
- `memory` — what Haruspex remembers between chats, and how to edit or turn it off.
- `images` — generating pictures and game art (off by default).
- `integrations` — email, calendar and contacts, screen capture.
- `mcp-servers` — tools from other apps, local or hosted.
- `search-and-network` — search providers and proxies.
- `guest-chat` — let people on your network chat with Haruspex from a browser.
- `remote-control` — use this Haruspex from your other devices.
- `remote-control-api` — drive Haruspex from a script.
- `settings` — a tour of every settings section.
- `shortcuts` — keyboard shortcuts.
- `troubleshooting` — known issues and fixes.
- `updates` — installing a new version.
