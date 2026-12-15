---
title: Troubleshooting
description: Known issues and fixes: small-model limits, cut-off answers, commands run without asking, memory-limit kills, finding logs, and reporting a bug.
---

# Troubleshooting

If none of this helps, report a bug (see the last section).

## The model did only half of what I asked

Small local models (Qwen 3.5 4B and 9B) often do only the first part of a two-part request. Ask "research X and make a PDF report" and you may get a good answer in the chat but no file, or a claim of a file that does not exist.

**What to do:** ask again, as a separate message: "write that to a PDF". It almost always works: the content is already there. For big tasks, ask one step at a time. Larger models rarely have this problem.

## Coding features make mistakes or get stuck

The Code tab, the Shell's Full access, guided planning, autonomous coding, audit jobs and the Python sandbox need a bigger model. On the 4B and 9B models they often produce code that does not run. They become usable from 16 GB of VRAM, or with a bigger model on another server or OpenRouter. See the `models` page.

If a long task stops and is told to "wrap up", raise Settings → Code → Max steps per task, or Settings → Shell → Max steps per turn (both 40).

## The answer was cut off

Each reply has a length limit, separate from the context size. When a reply hits it, Haruspex says so and never leaves a file half-written. Raise it in Settings → Inference → Model defaults:

- **Max response tokens** for normal chat and shell replies.
- **Max response tokens (file writes)** for turns that write a whole file.

Or ask for less at once, or lower **Reasoning effort** there.

If it says the conversation filled the window, start a new chat or raise Settings → Inference → Context Size.

If it says the model's tool call "could not be run", the reply was not cut off and a higher limit will not help. Try again, or ask for smaller steps.

## It ran a command without asking me

The Shell assistant is read-only by default and runs nothing. With **Full access**, it runs commands in your real terminal. Commands it flags as risky (sudo, destructive deletes, piping a download into a shell and similar) stop and ask you first. Commands it thinks are safe run without asking. The check helps but is no guarantee.

If even risky commands ran without a prompt, check Settings → Code → Auto-approve commands. It is off by default; turn it off again to get the prompts back. Also check Settings → Shell → Start new shells with Full access if a tab had Full access when you did not expect it. See the `shell` page.

## A command was stopped for using too much memory

On Linux, each Shell tab's terminal, and each command the assistant runs on its own, may use at most half your RAM by default. Over that, the system stops the process so it cannot freeze your desktop. The shell itself keeps going, and the assistant is told why.

If the command really needs more, raise Settings → Shell → Memory limit (a percentage of RAM; 0 turns it off). Tabs opened after the change use the new limit. This needs Linux with a systemd user session.

## Pictures in answers are missing or wrong

Picture sources are good for places, animals, landmarks and general subjects, weak for new products and recent events. If no good picture exists, the answer comes without one. Small models may pick a loosely related one. Turn off Settings → Chat → Pictures in answers → Include images in answers to stop them being added unasked.

## Presentations with images are unreliable

Research plus a deck with images in one message often fails. Research first, then ask for the deck. See the `slides` page.

## Image generation problems

Image generation is off by default and tested most on Linux with an AMD GPU. While it runs it uses most of a 16 GB card, so other GPU work suffers. See the `images` page.

## Games or other programs are slow

Haruspex keeps the model in GPU memory. Close it to game, or use a smaller model or context.

## The app will not open on Windows

The Windows installer is not code-signed. Click **More info → Run anyway** at the SmartScreen warning.

The macOS app is signed and notarized by Apple, so it opens like any other app.

## "A newer version of Haruspex" used the database

Haruspex won't open a database a newer version has changed, so going back a release can't damage it. Install the newer version again. Each upgrade first copies the database to the `backups` folder beside it; the newest three are kept.

## Can't reach a server on my network (macOS)

Turn Haruspex on in System Settings → Privacy & Security → Local Network and reopen it. The first update from an older, unsigned version may need it toggled off and on once.

## The model server will not start

The status badge shows the Settings → Inference server's state: **Ready**, **Starting**, **Error** or **Stopped**. Click it for Settings → Inference, or on **Error** the logs. Its Server section has **Restart Server**, **Start Server**, **Stop Server** and **Run Setup Wizard** to pick a model.

If you set Settings → Inference → **Extra llama-server arguments**, clear them and restart.

## A cloud model says an API key is missing

Settings → API keys marks a key the secret store has lost. Type it in again there. Until you do, requests that use it are refused.

## Find the logs

Click the terminal icon in the toolbar (tooltip "Sidecar Logs"). It lists Haruspex's logs (App, Debug, Tools, search Stats), the servers (LLM, TTS, Whisper, Video whisper, Image, MCP) and Crashes. Each has **Copy all**; on Debug and Tools, **All chats** narrows it to one chat.

## Report a bug

When something fails, press **Report issue** beside the error. It saves the diagnostics to Downloads and opens a GitHub issue with the error and its log; drag the file onto the issue. Otherwise use Settings → Feedback → **Open feedback issue…** and **Save Full Diagnostics…**. Secrets are removed; read it before you submit.
