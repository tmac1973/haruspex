<p align="center"><img src="src-tauri/icons/source/haruspex-icon.svg" alt="" width="128" height="128"></p>

# Haruspex

|                                                                                                                                                     |                                                                                                                                             |
| --------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| [![Chat: a researched answer with its searches and sources](docs/screenshots/chat.png)](docs/screenshots/chat.png)                                  | [![Code: a bug found, fixed and checked](docs/screenshots/code.png)](docs/screenshots/code.png)                                             |
| **Chat** searches the web, reads the pages and answers with sources and pictures.                                                                   | **Code** reads the project, edits it and runs it to check the fix.                                                                          |
| [![Shell: the assistant answering how to install NVIDIA drivers beside the terminal](docs/screenshots/shell.png)](docs/screenshots/shell.png)       | [![Jobs: a scheduled research job and its run](docs/screenshots/jobs.png)](docs/screenshots/jobs.png)                                       |
| **Shell** puts an assistant beside a real terminal. It reads your output and your system, and suggests commands you run with a click.               | **Jobs** save a chain of prompts and run them on demand or on a schedule.                                                                   |
| [![Home: cards for jobs, Code sessions, important email, meetings, GitHub, weather and news](docs/screenshots/home.png)](docs/screenshots/home.png) | [![Notebooks: a notebook with a text card, a costed table and a checklist](docs/screenshots/notebooks.png)](docs/screenshots/notebooks.png) |
| **Home** shows what is running, what needs you, and the mail, meetings and news you asked it to watch.                                              | **Notebooks** keep notes and research as text, tables and checklists that you and the agents can edit.                                      |

<sub>Gorilla photo in the Chat screenshot: Ad Meskens, CC BY-SA 3.0, via Wikimedia Commons.</sub>

Haruspex is a desktop AI researcher and coding tool that runs entirely local by default. It works on Linux, Windows and macOS. There is no account to create and no telemetry. Your conversations and the model's answers stay on your device. You do not need a separate inference server (ollama, LMStudio, Lemonade, vLLM, etc...) as Haruspex will default to automatically downloading an appropriate model for your system and will run it locally. If you prefer to manage your own llms you can turn this off and use a remote model instead.

The **[user guide](https://haruspex.spronglehump.com/guide/)** explains every feature and setting. Haruspex reads the same guide to answer questions about itself.

## Goals

- **Privacy** — Your conversations and the model run on your machine. Searches do hit the web, but HTTP proxies and SearXNG are supported so you can hide where they come from.
- **Open Source / Open Weight** — Open weight models mean no monthly bill and no vendor lock-in.
- **Consumer Hardware** — We target normal consumer graphics, from integrated graphics up to 32 GB discrete GPUs. The app looks at your hardware on first run and suggests a model that fits.

  With 8–12 GB you get Qwen 3.5 9B, and below that Spark-X2.6 4B. These small models are remarkably capable for their size and they do research well, though they aren't great at coding tasks.

  The coding features — the Code tab, Full access in the Shell tab, guided planning, autonomous coding, audit jobs, and the Python sandbox in the Chat tab — work much better with a bigger model. From 24 GB of VRAM you get **Qwen4 35B-A3B**, and a 16 GB card gets it too when the computer has 32 GB of RAM to hold part of it. You can also point those features at a bigger model on another machine, or at OpenRouter (though you lose the privacy of running locally).

- **Human Enablement, Not Human Replacement** — Many projects are building fully autonomous agents that replace people. This is not one of them. Haruspex is meant to help you learn, create, and fix things, with you still in the chair.

## Features

### Chat

- **Web research** — Ask a question, and it searches the web, reads the results and answers. Turn on **deep research** for a slower, more thorough answer that uses more sources.
- **Files (you opt in)** — Pick a working directory in the chat tab and the model can read and write files there, and only there. It handles text, PDF, Word, Excel, PowerPoint, OpenDocument and images. Great for creating reports from your research. ([details](https://haruspex.spronglehump.com/guide/chat/))
- **Python sandbox** — The model can write and run Python on your computer, in a sandbox that uv sets up. It comes with numpy, pandas, matplotlib and other common packages, and can reach the network only if you allow it. Use it to make charts, do maths, or build documents. It is on by default and asks once per chat before running code; Settings → Chat → Python Sandbox can make it ask every time, or turn it off. Works best with a larger model.
- **Pictures in answers** — With **Include images in answers** on (Settings → Chat → Pictures in answers), answers about visual things — a place, an animal, an object, a person — come with one to three relevant pictures. They come from Openverse, Wikimedia Commons and Wikipedia, and each one shows who made it and under what licence. Haruspex downloads them itself, so the site never sees your computer, and it keeps them on this device. Small models often look for a picture and then forget to put it in the answer, so when that happens the pictures it found appear under the answer instead of beside the paragraph — you still get them.
- **Vision** — Show it an image or a scanned PDF and it can describe or read it.
- **Voice** — Speak your question with push-to-talk, have answers read aloud, or hold a spoken conversation: talk normally, hear the answer, and talk over it.
- **Memory** — Haruspex quietly reads your finished conversations, keeps the stable facts (your preferences, your corrections, ongoing project details) and brings the relevant ones into later chats. You can also just say "remember that…". What it remembers is stored only on this device. The pass that picks out facts runs on the same model as Chat, so with a remote server or OpenRouter your conversation goes there for that, as it does when you chat. You can mark a single chat as incognito, and you can read, edit or delete anything it remembered. ([details](https://haruspex.spronglehump.com/guide/memory/))
- **Open in shell** — If an answer ends with "run this command", press the `>_` button to open the whole conversation in a new Shell tab, where the commands become buttons you can run.
- **Email (off by default)** — Connect an IMAP account (Gmail, Fastmail, iCloud, Yahoo or custom) so the model can summarise and search your recent messages. Turn on **Allow sending** and it can also draft replies and new mail — but every draft opens for you to edit, and only your click on Send sends it. You can also email yourself a question and get a researched reply in the same thread. ([details](https://haruspex.spronglehump.com/guide/email/))
- **Calendar and contacts (off by default, read-only)** — Connect a CalDAV/CardDAV account (Nextcloud, Fastmail, iCloud, Radicale, Baikal, Synology) or paste a calendar link (Outlook, iCloud) and ask what is on this week or how to reach someone. ([details](https://haruspex.spronglehump.com/guide/integrations/))
- **MCP integrations (off by default)** — Connect other services through MCP servers. Haruspex installs and runs them itself, so you never need a terminal. Google Workspace (Drive, Docs, Sheets, Slides, Calendar, Tasks, Contacts and Gmail) is one card with one sign-in. ([details](https://haruspex.spronglehump.com/guide/mcp-servers/))
- **Screen capture (off by default)** — Ask about what is on your screen. There is also a camera button in the chat box for attaching a screenshot yourself. ([details](https://haruspex.spronglehump.com/guide/integrations/))
- **Conversations are saved** — Chat history lives in a local SQLite database and survives restarts.

### Code

- **Coding sessions in a project folder** — The assistant reads the project, edits it, runs the build and tests, and shows each change as a diff. Commands that need a terminal open one beside the session. ([details](https://haruspex.spronglehump.com/guide/code/))
- **Worktrees and pull requests** — A session can work in its own worktree, so several can share a project. Its pull request shows in the header with its checks, and Auto-fix can deal with failures and review comments. Large tasks are split among subtasks. ([details](https://haruspex.spronglehump.com/guide/code-sessions/))
- **GitHub requests (off by default)** — Comment `/haruspex investigate` or `/haruspex fix` on an issue, and Haruspex posts what it found or opens a draft pull request. ([details](https://haruspex.spronglehump.com/guide/github-requests/))

This is a coding feature, so it needs a larger model to be useful.

### Home and Notebooks

- **Home** — Cards for running jobs, Code sessions that need you, important email, news, meetings and the weather. ([details](https://haruspex.spronglehump.com/guide/home/))
- **Notebooks** — Notes and research kept as text, tables and checklists. You and the agents can both edit them, and a job can keep one up to date. ([details](https://haruspex.spronglehump.com/guide/notebooks/))

### Shell

- **A real terminal** _(Linux, macOS and Windows — PowerShell and WSL2 on Windows)_ with an assistant beside it. Open several shell tabs at once.
- **Send output to the assistant** — One click (or `F4`) sends recent commands and their output to the assistant to explain.
- **Read-only by default** — The assistant can read config files and logs anywhere on your system and suggest fixes, but it never runs anything. Suggested commands appear as cards you click to paste at your prompt. Risky patterns (`sudo`, `rm -rf`, `dd of=`, `curl | sh`, `Remove-Item -Recurse -Force`) get a red chip.
- **Full access (off by default)** — Click the lock in the assistant's header to let it edit files and **run commands in your live terminal**. **Open in Code** carries on in the Code tab, in the same folder. Commands it considers risky stop and ask you first; commands it considers safe run on their own. ⚠️ Please read the [AI safety disclaimer](#ai-safety-disclaimer) first. This is a coding feature — expect much better results with a larger model.
- **Repo instructions** — In a git repo with an `AGENTS.md` (or `CLAUDE.md`), the assistant reads it into every turn, so it knows how the project builds, tests and lints. The first time, it asks whether you trust the repo; a badge in the sidebar shows when the file is in use, and lets you stop using it. ([details](https://haruspex.spronglehump.com/guide/skills/))
- **Memory limit** _(Linux)_ — Each Shell tab's terminal, and every command the assistant runs on its own, can use at most half your RAM by default (Settings → Shell → Memory limit). A runaway build or test is stopped before it takes the app or your desktop down, the shell around it keeps going, and the assistant is told why so it looks for the bug instead of re-running it.

### Skills and repo instructions

- **Skills** — Folders of instructions for a task, in the open [Agent Skills](https://agentskills.io) format other AI tools use. A skill written for another tool usually works unchanged. ([details](https://haruspex.spronglehump.com/guide/skills/))
- **Run one by name** — Type `/` in Chat or Shell for a list of your skills, then `/name what you want`. Works on any model. `/new` starts over and `/skills` lists what you have.
- **Let the model pick** — With Settings → Skills → "When the model uses skills" on, the model sees your skills and loads one when a request matches. Automatic turns this on for remote models only, since small local models handle it poorly.
- **Save a procedure as a skill** — Ask "save what we just did as a skill called deploy-check". The model drafts it, and nothing is written until you have read it, edited it if you like, and approved it.
- **`/init`** — In the Code tab or a Shell with Full access, drafts a short `AGENTS.md` for a repo from its manifests, CI and README, for you to review before it is saved.
- **Planning skills** — Pick one when you create a guided planning job (2D game, 3D game, web app, CLI tool, API service), and the interview asks the questions that matter for that kind of project — the window and camera for a game, sign-in and storage for a web app — and the plan is checked against its requirements.

### Jobs and schedules

Save a prompt once and run it again later, by hand or on a schedule, without sitting there. Jobs cover research, email and news digests, keeping a notebook up to date, audits, guided planning, autonomous coding, game art, 3D models and video sequences. Each job can use its own model, so you can send a heavy job to a big remote model while your local model keeps serving the Chat and Shell tabs. ([details](https://haruspex.spronglehump.com/guide/job-types/))

Audit, guided planning and autonomous coding are coding-focused. They need a larger model to be useful.

### Pictures, music, speech and video

- **Pictures in Chat** — Ask Chat to draw something and the picture appears in the answer, and stays with the conversation. ([details](https://haruspex.spronglehump.com/guide/images/))
- **Art for the project you are coding** — In the Code tab or a Shell with Full access, ask for "a 32 px coin sprite in assets/" and the assistant writes a finished sprite, icon or tiling texture into your project, made the same way the asset job makes them. It can match the colours of an asset you already have.
- **Game art from a description** — The asset generation job draws a project's sprites, icons and tiling textures in one consistent style, checks each one, and writes them into the project. Guided planning can hand off to it and then to autonomous coding, so you can go from an idea to a game with its own art in one unattended run. ([details](https://haruspex.spronglehump.com/guide/images/))
- **Runs on your machine** — A bundled engine that needs nothing installed, or a [ComfyUI](https://github.com/comfyanonymous/ComfyUI), [Lemonade](https://lemonade-server.ai) or llama-toolchest server you run. OpenRouter's paid image models are there too, if you accept that the prompts leave your device. Nothing starts until you pick one in Settings → Image generation.
- **Editing pictures** — Change a picture or part of it, extend it, combine several, or upscale it. ([details](https://haruspex.spronglehump.com/guide/image-editing/))
- **Music and sound effects** — Make songs and sound effects in Chat or the Code tab, with models on a llama-toolchest or ace-server you run. ([details](https://haruspex.spronglehump.com/guide/music/))
- **Speech** — Answers can be read aloud, and the assistant can speak text into an audio file for a voiceover or a game, in a voice you saved. ([details](https://haruspex.spronglehump.com/guide/speech/))
- **Video** — Ask about your clips, have the assistant cut a Shotcut or Kdenlive project from them, and render it in the background, with FFmpeg and MLT bundled. Video models on ComfyUI, llama-toolchest or OpenRouter can make new clips. ([details](https://haruspex.spronglehump.com/guide/video-editing/))

### Cameras (off by default)

Add a network camera (found over ONVIF or by its RTSP address) or a USB webcam, and ask what it sees, keep a log, or get an alert. ([details](https://haruspex.spronglehump.com/guide/cameras/))

### Use it from other devices

- **Remote control (off by default)** — Use your chats and Code sessions from the browser on your other computers, or drive Haruspex from a script. ([details](https://haruspex.spronglehump.com/guide/remote-control/))
- **Guest chat (off by default)** — Let other people's phones and laptops on your home network chat with your Haruspex through a link or a QR code, using your GPU. ([details](https://haruspex.spronglehump.com/guide/guest-chat/))
- **haruspex-server** — Haruspex with no window, for a Linux server or a container, used from a browser. It can have several users, each with their own sign-in. See [Running Haruspex on a server](#running-haruspex-on-a-server).

### Where the model runs

- **Local (default)** — A bundled `llama-server` runs the model on your GPU. Vulkan on Linux and Windows, Metal on macOS.
- **Your own server** — Point Haruspex at any OpenAI-compatible server you already run (llama.cpp, LM Studio, Ollama, vLLM and others). ([details](https://haruspex.spronglehump.com/guide/models/))
- **OpenRouter (cloud, off by default)** — ⚠️ **This one is not local and may not be private.** Your prompts leave your device and go to OpenRouter's servers, under whatever privacy policy OpenRouter and the model provider have. We include it anyway because some people want access to large frontier models — especially for the coding features —. Add your key in Settings → API keys, choose it in Settings → Inference, and pick from hundreds of models. It stays off until you turn it on, and the app labels it clearly while it is on. Local inference is still the recommended setup for privacy.

### Other

- **First-run wizard** — Checks your hardware and downloads a model that fits.
- **Updates** — The Windows, macOS and AppImage builds update themselves from the window. The `.deb` and `.rpm` link to the release page. ([details](https://haruspex.spronglehump.com/guide/updates/))
- **Log viewer** — Copy the logs of each background process from the toolbar, so bug reports are easy.
- **Dark mode** — Follows your system, or set it yourself.

## AI safety disclaimer

> [!WARNING]
> **Haruspex is an AI assistant, and AI models hallucinate. Check before you act.**
>
> The model can be confidently wrong. It can invent facts, misread a file or some command output, and — this matters most in the **Shell tab** — suggest commands that are wrong, dangerous or destructive (deleting data, changing system settings, exposing secrets). The small local models this project targets make these mistakes more often than large cloud models do.
>
> Haruspex is built around **human enablement, not human replacement**. By default the Shell assistant is **read-only** and runs nothing: every command it suggests lands at your prompt for you to read and run yourself, with risky patterns (`sudo`, `rm -rf`, `dd of=`, `curl | sh`, …) flagged. But if you give it **Full access**, the assistant **runs commands itself in your live terminal**. Commands it flags as risky stop and ask you first, but anything it considers safe runs on its own — and you can even turn that prompt off in Settings. Full access is off by default and you turn it on per session. Only turn it on for machines and projects you are willing to let the model touch. These flags and prompts help, but they are not a guarantee. **You are the last line of defence.**
>
> Before running anything the model suggests:
>
> - Read the command and understand it. If you do not understand it, do not run it.
> - Take extra care with commands that delete files, change system settings, pipe a download into a shell, or touch passwords and keys.
> - Keep backups of anything you cannot afford to lose.
>
> Haruspex is provided "as is", without warranty of any kind. You use it — and any command or output it produces — **at your own risk**. The authors and contributors are not liable for any damage, data loss or other harm that comes from using it. See the [License](#license) for the full disclaimer.

## Installing

Download the latest release for your platform from the [Releases](https://github.com/tmac1973/haruspex/releases) page.

> **Note on code signing:** the macOS app is signed and notarized by Apple. The Windows installers and everything they install are signed with Azure Artifact Signing, under the name Timothy MacDonald.

### Debian / Ubuntu

```bash
# The .deb package handles most dependencies automatically
sudo apt install libwebkit2gtk-4.1-0 libayatana-appindicator3-1
```

### Fedora

```bash
# The .rpm package handles most dependencies automatically
sudo dnf install webkit2gtk4.1 libayatana-appindicator-gtk3
```

### Arch / CachyOS

```bash
# Use the .AppImage — no package manager dependencies needed
chmod +x Haruspex_*.AppImage
./Haruspex_*.AppImage
```

### Windows

Run the `.msi` or `.exe` installer. The MSVC runtime is included — nothing else to install.

The installer is signed by Timothy MacDonald. SmartScreen can still show "Windows protected your PC" for a new release until it has been downloaded enough times. Check that **Publisher** says Timothy MacDonald, then click **More info → Run anyway**.

### macOS

Open the `.dmg` and drag Haruspex to Applications. The app is signed and notarized, so Gatekeeper opens it without a warning.

### Running Haruspex on a server

`haruspex-server` is Haruspex with no window. It runs on a Linux machine with a GPU and serves the same app to your browsers over HTTPS, for one person or several, each with their own sign-in. Each release ships it two ways.

**As a container image**, [`ghcr.io/tmac1973/haruspex-server`](https://github.com/tmac1973/haruspex/pkgs/container/haruspex-server), tagged with the version, the minor version (`0.3`) and `latest`:

```bash
docker run -d --name haruspex --restart unless-stopped \
  --hostname "$(hostname)" -p 8788:8788 \
  -v haruspex-data:/var/lib/haruspex-server \
  -v haruspex-work:/srv/haruspex \
  --device /dev/dri \
  --group-add "$(getent group render | cut -d: -f3)" \
  --group-add "$(getent group video | cut -d: -f3)" \
  --security-opt seccomp=unconfined \
  --security-opt systempaths=unconfined \
  ghcr.io/tmac1973/haruspex-server:latest
```

The security options let the Python and command sandbox work inside the container; without them the server still runs, but those two tools don't. NVIDIA GPUs, Podman, and hosts with AppArmor or SELinux need a few changes.

**As a tarball** with a systemd unit, `haruspex-server-<version>-x86_64-unknown-linux-gnu.tar.gz` on the [Releases](https://github.com/tmac1973/haruspex/releases) page, for Ubuntu 24.04, Debian 13, Fedora 41 or newer:

```bash
tar -xzf haruspex-server-*.tar.gz
cd haruspex-server-*-x86_64-unknown-linux-gnu
sudo ./install.sh --pair laptop
```

[`docs/server.md`](./docs/server.md) covers pairing the first browser, adding users, the GPU, backups and upgrades for both. To let those users put web apps of their own online, see [App Toolchest for the people on your server](./docs/app-toolchest-server.md).

### Building the packages yourself

Instead of downloading a release, you can build the installers from source. Install the [build prerequisites](#build-prerequisites) for your platform first, then:

```bash
git clone https://github.com/tmac1973/haruspex.git
cd haruspex

# Builds the sidecars and downloads the binaries and resources the app bundles.
# --skip-models leaves out the model downloads; the app offers them on first run.
./scripts/dev-setup.sh --skip-models

# Builds the installers into src-tauri/target/release/bundle/
make app
```

On Linux that gives you the AppImage, `.deb` and `.rpm`; on Windows the NSIS `.exe` and `.msi`; on macOS the `.app` and `.dmg`. Install them as described above.

## Hardware requirements

Haruspex runs the model on your GPU. How much VRAM you have decides which model you get and how well the coding features work.

| Your GPU          | Model you get                                                     | What to expect                                                            |
| ----------------- | ----------------------------------------------------------------- | ------------------------------------------------------------------------- |
| Under 8 GB / iGPU | Spark-X2.6 4B, or Qwen 3.5 4B if you want to show it images       | Chat, research and documents work. Slower. Coding features will struggle. |
| 8 GB              | Qwen 3.5 9B                                                       | Good research and document work. Coding features will struggle.           |
| 12 GB             | Qwen 3.5 9B (Q6)                                                  | Same abilities, better quality answers.                                   |
| 16 GB             | Qwen4 35B-A3B with 32 GB of RAM, otherwise Ternary Bonsai 2.5 27B | Coding features become usable.                                            |
| 24 GB             | Qwen4 35B-A3B                                                     | Everything, including the coding features.                                |
| 32 GB and up      | Qwen4 35B-A3B, at a higher-quality quant                          | The best local quality Haruspex offers.                                   |

The first-run wizard picks one of these for you. You can change it later in Settings → Inference → Models, and re-run the wizard from Settings → Inference.

**A 35B on a 16 GB card?** Qwen4 35B-A3B is a mixture-of-experts model: it activates only a few billion of its parameters per token. With 32 GB of system RAM, the wizard keeps its experts there and turns on Settings → Inference → Let models use system RAM, so the card holds the rest and the conversation. With less RAM you get Ternary Bonsai 2.5 27B, which fits in VRAM on its own.

**From 24 GB up you have a choice.** Qwen 3.6 35B-A3B (a smaller download) and the dense Qwen 3.8 27B, which some people prefer, are listed beside the default in Settings → Inference → Models, with their sizes.

**Short on VRAM?** Settings → Inference has an option to keep the vision projector in system RAM. The projector only does work on messages that actually contain an image, so moving it out of VRAM buys a longer conversation — up to twice as much on the 8 GB tier, where it is the largest. Messages with images take a few seconds longer to process; nothing else changes.

**Integrated graphics** (Intel HD/UHD/Iris, AMD Vega/Radeon Graphics) will work, but much more slowly. Recent AMD APUs do better than older Intel iGPUs, and both are well behind a discrete card.

**Apple Silicon** Macs use unified memory and Metal, so even a base M1 with 8 GB should work, though more recent "Pro" Apple CPUs will be much faster.

**If you want the coding features but have a less capable local GPU:** point Haruspex at a bigger model on another machine ([remote inference](https://haruspex.spronglehump.com/guide/models/)), or use [OpenRouter](#where-the-model-runs) and accept that those prompts leave your device.

> [!WARNING]
> **Haruspex uses your GPU.** While it is running, games and other GPU-heavy programs will be impacted, especially if you don't have enough VRAM to hold both the llm and your other programs resources. Close Haruspex before you play.

## User guide

Everything about using Haruspex is in the **[user guide](https://haruspex.spronglehump.com/guide/)**, which is also built into the app: ask the assistant how something works, or press **F1** for the shortcuts and a link to the guide.

A few places to start:

- [Getting started](https://haruspex.spronglehump.com/guide/) — first run, the tabs, where to go next
- [Models](https://haruspex.spronglehump.com/guide/models/) — choosing a model for your hardware, your own server, OpenRouter
- [Chat](https://haruspex.spronglehump.com/guide/chat/) — web research, files, the Python sandbox, pictures, voice
- [Code](https://haruspex.spronglehump.com/guide/code/) — coding sessions, worktrees, pull requests, subtasks
- [Shell tab](https://haruspex.spronglehump.com/guide/shell/) — the terminal, the assistant, Read-only and Full access, command approval, the memory limit
- [Home](https://haruspex.spronglehump.com/guide/home/) and [Notebooks](https://haruspex.spronglehump.com/guide/notebooks/)
- [Jobs](https://haruspex.spronglehump.com/guide/jobs/) and [what each kind does](https://haruspex.spronglehump.com/guide/job-types/)
- [Skills](https://haruspex.spronglehump.com/guide/skills/) — skills, `/name`, `AGENTS.md`, repo trust, `/init`
- [Memory](https://haruspex.spronglehump.com/guide/memory/) — what is remembered, approval, duplicates, privacy
- [Image generation](https://haruspex.spronglehump.com/guide/images/), [music](https://haruspex.spronglehump.com/guide/music/), [speech](https://haruspex.spronglehump.com/guide/speech/) and [video](https://haruspex.spronglehump.com/guide/video-editing/)
- [Integrations](https://haruspex.spronglehump.com/guide/integrations/) — calendar and contacts, screen capture; [email](https://haruspex.spronglehump.com/guide/email/), [MCP servers](https://haruspex.spronglehump.com/guide/mcp-servers/), [Google Workspace](https://haruspex.spronglehump.com/guide/google-workspace/) and [cameras](https://haruspex.spronglehump.com/guide/cameras/) have their own pages
- [Search and network](https://haruspex.spronglehump.com/guide/search-and-network/) — search providers, proxies, sandbox network access
- [Remote control](https://haruspex.spronglehump.com/guide/remote-control/) and [Guest chat](https://haruspex.spronglehump.com/guide/guest-chat/) — using this Haruspex from other devices
- [Settings](https://haruspex.spronglehump.com/guide/settings/) — every Settings section
- [Keyboard shortcuts](https://haruspex.spronglehump.com/guide/shortcuts/)
- [Troubleshooting](https://haruspex.spronglehump.com/guide/troubleshooting/) — known issues, small-model limits, logs, reporting a bug

The guide's source is [`docs/guide/`](./docs/guide/). Notes for developers and server admins are in [`docs/`](./docs/): running [`haruspex-server`](./docs/server.md), [App Toolchest beside it](./docs/app-toolchest-server.md), image generation (including the asset spec format and ComfyUI setup), GitHub sign-in, testing, and Windows signing and the Windows Python sandbox.

## Development

### Build prerequisites

Each block below installs **everything** you need to build Haruspex on that platform — system libraries, the Vulkan shader tools, Rust (stable) and Node.js (22+). Copy and run the whole block.

#### Debian / Ubuntu

```bash
# System libraries + Vulkan shader toolchain
sudo apt update && sudo apt install -y build-essential cmake pkg-config curl \
  libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev libasound2-dev libxcb1-dev \
  libvulkan-dev glslc spirv-headers libsonic-dev libpcaudio-dev libssl-dev libfuse2 patchelf

# Node.js 22.23.4 or newer (distro packages are usually too old)
curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash - && sudo apt install -y nodejs

# Rust (stable, via rustup)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
```

#### Fedora

```bash
# System libraries + Vulkan shader toolchain + Node.js
sudo dnf install -y @development-tools cmake pkg-config \
  webkit2gtk4.1-devel libappindicator-gtk3-devel librsvg2-devel alsa-lib-devel libxcb-devel \
  vulkan-headers spirv-headers glslc sonic-devel pcaudiolib-devel openssl-devel patchelf nodejs npm

# Rust (stable, via rustup)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
```

#### Arch / CachyOS

```bash
# Everything in one command. spirv-headers is required by llama.cpp's Vulkan
# backend and is NOT pulled in by shaderc, so it must be listed explicitly.
sudo pacman -S --needed base-devel cmake pkg-config \
  webkit2gtk-4.1 libayatana-appindicator librsvg alsa-lib libxcb \
  vulkan-headers shaderc spirv-headers fuse2 libsonic pcaudiolib patchelf rust nodejs npm
```

#### Windows

On a fresh Windows 11 install, run the included PowerShell setup script from a normal PowerShell window. It installs Git, Node.js LTS, the Rust MSVC toolchain, VS 2022 Build Tools, CMake, the Vulkan SDK and the WebView2 runtime with `winget`, and skips anything you already have:

```powershell
Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass
.\scripts\windows-setup.ps1
```

When it finishes, **open a new terminal** so the PATH changes take effect. Sidecar builds run from Git Bash with `./scripts/dev-setup.sh`.

If you would rather install the prerequisites yourself: [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (C++ workload), [CMake](https://cmake.org/download/), [Vulkan SDK](https://vulkan.lunarg.com/), [Git for Windows](https://git-scm.com/download/win).

#### macOS

```bash
# Command Line Tools, then system libraries + Rust + Node via Homebrew
xcode-select --install
brew install cmake pkg-config opus rust node
```

> Prefer to manage Rust yourself? Skip `rust` above and use [rustup](https://rustup.rs/).

### Dev setup

```bash
git clone https://github.com/tmac1973/haruspex.git
cd haruspex

# Required on the first run. This checks your system for the build tools,
# builds the sidecars, downloads the other binaries the app bundles (sd-server,
# FFmpeg and MLT, ruff, Pocket TTS, PDFium, Node and uv) and downloads the
# default models.
./scripts/dev-setup.sh

# Run the app. It builds or fetches anything missing or out of date first,
# but it doesn't download models or check your system.
make dev
```

### Test machines

A Mac and a Windows PC can be set up as test machines, with suites run on them
from Linux over SSH. Setup is two scripts per machine; see
[`scripts/ci-runner/README.md`](./scripts/ci-runner/README.md).

### CI

Every pull request runs the Linux lint, type-check and test jobs. The Windows and macOS jobs are slow, so they run after every merge to `main`, from **Actions → Platforms → Run workflow**, or on a pull request labelled `windows-ci` or `macos-ci` — adding the label starts that job straight away.

### Make targets

Run `make help` to see all targets:

| Target               | Description                                                         |
| -------------------- | ------------------------------------------------------------------- |
| `make dev`           | Run the app in dev mode (checks sidecars; run `dev-setup.sh` first) |
| `make check`         | Run all checks (lint, format, typecheck, tests, Rust and CI guards) |
| `make fmt`           | Auto-format all code (Prettier + cargo fmt)                         |
| `make sidecars`      | Build sidecar binaries (llama-server, whisper-server, koko)         |
| `make app`           | Build the Tauri app packages (checks sidecars)                      |
| `make release-local` | Build everything: sidecars + app packages                           |
| `make clean`         | Remove built sidecars, forcing a rebuild                            |
| `make clean-all`     | Remove sidecars + Rust/frontend build artifacts                     |
| `make reset-data`    | Remove all app data (models, db) for a fresh start                  |

### Data directory

| Platform | Path                                              |
| -------- | ------------------------------------------------- |
| Linux    | `~/.local/share/com.haruspex.app/`                |
| macOS    | `~/Library/Application Support/com.haruspex.app/` |
| Windows  | `%APPDATA%\com.haruspex.app\`                     |

Use `make reset-data` to wipe this directory and start fresh (Linux only).

## Tech stack

| Component                  | Technology                                                                                                                                                                                                                                                                                                                                                                                               |
| -------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| App framework              | [Tauri 2.x](https://v2.tauri.app/) (Rust backend, system webview)                                                                                                                                                                                                                                                                                                                                        |
| Frontend                   | [SvelteKit 5](https://svelte.dev/) (TypeScript, static SPA, Svelte 5 runes)                                                                                                                                                                                                                                                                                                                              |
| LLM inference              | [llama.cpp](https://github.com/ggml-org/llama.cpp) (Vulkan/Metal, with image support via mmproj)                                                                                                                                                                                                                                                                                                         |
| Speech-to-text             | [Cohere Transcribe 2.0 Nano](https://huggingface.co/CohereLabs/cohere-transcribe-2.0-nano) on llama.cpp (CPU); [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (Vulkan/Metal) for video, cameras and other languages                                                                                                                                                                              |
| Text-to-speech             | [Kokoros](https://github.com/lucasjinreal/Kokoros) (CPU)                                                                                                                                                                                                                                                                                                                                                 |
| Models (small)             | [Spark-X2.6 4B](https://huggingface.co/XHToken/Spark-X2.6-4B-GGUF), [Qwen 3.5 4B](https://huggingface.co/unsloth/Qwen3.5-4B-GGUF) and [Qwen 3.5 9B](https://huggingface.co/unsloth/Qwen3.5-9B-GGUF)                                                                                                                                                                                                      |
| Models (16 GB and up)      | [Qwen4 35B-A3B](https://huggingface.co/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF) and [Ternary Bonsai 2.5 27B](https://huggingface.co/prism-ml/Ternary-Bonsai-2.5-27B-GGUF); [Qwen 3.6 35B-A3B](https://huggingface.co/unsloth/Qwen3.6-35B-A3B-GGUF), [Qwen 3.8 27B](https://huggingface.co/unsloth/Qwen3.8-27B-GGUF) and [Gemma 4 12B](https://huggingface.co/unsloth/gemma-4-12b-it-GGUF) as alternatives |
| Image generation           | [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp) (bundled, Vulkan/Metal), or a [ComfyUI](https://github.com/comfyanonymous/ComfyUI), Lemonade or llama-toolchest server you run, or OpenRouter; Ming-Image 0.2 Design and Qwen-Image 2.1 Turbo, plus FLUX.2 klein 4B and Qwen-Image-Edit-2511 on ComfyUI                                                                           |
| Python sandbox             | Python in a [uv](https://github.com/astral-sh/uv)-managed environment, in the operating system's sandbox                                                                                                                                                                                                                                                                                                 |
| PDF text extraction        | [PDFium](https://github.com/bblanchon/pdfium-binaries) with custom layout reconstruction                                                                                                                                                                                                                                                                                                                 |
| PDF rendering (for vision) | [PDF.js](https://mozilla.github.io/pdf.js/) running in the Tauri webview                                                                                                                                                                                                                                                                                                                                 |
| PDF creation               | [pdfmake](https://github.com/bpampuch/pdfmake), with Roboto embedded. The document builders run in the window, or in the bundled Node when no window is open (the tray, jobs, other devices)                                                                                                                                                                                                             |
| Word and LibreOffice files | Built from the same parsed markdown as PDFs ([marked](https://github.com/markedjs/marked)), zipped with [JSZip](https://stuk.github.io/jszip/); a custom zip+XML reader for docx text                                                                                                                                                                                                                    |
| xlsx                       | [calamine](https://crates.io/crates/calamine) for reads, [rust_xlsxwriter](https://crates.io/crates/rust_xlsxwriter) for writes                                                                                                                                                                                                                                                                          |
| Slides                     | [PptxGenJS](https://github.com/gitbrent/PptxGenJS) for pptx; hand-written zip+XML for odp                                                                                                                                                                                                                                                                                                                |
| ods                        | Hand-written zip+XML following the OASIS OpenDocument spec                                                                                                                                                                                                                                                                                                                                               |
| MCP client                 | [rmcp](https://crates.io/crates/rmcp) (stdio and streamable HTTP), with [node](https://nodejs.org/) and [uv](https://github.com/astral-sh/uv) bundled to run servers                                                                                                                                                                                                                                     |
| Email                      | [async-imap](https://crates.io/crates/async-imap) and [mail-parser](https://crates.io/crates/mail-parser) for reading, [lettre](https://crates.io/crates/lettre) for sending, [keyring-core](https://crates.io/crates/keyring-core) for the system keychain                                                                                                                                              |
| Calendar / contacts        | CalDAV and CardDAV over [quick-xml](https://crates.io/crates/quick-xml), with [rrule](https://crates.io/crates/rrule) for recurrence                                                                                                                                                                                                                                                                     |
| Video tools                | [FFmpeg](https://ffmpeg.org/) and [MLT](https://www.mltframework.org/)'s `melt`, bundled, for clips, cameras and rendering Shotcut and Kdenlive projects                                                                                                                                                                                                                                                 |
| Music and sound effects    | ACE-Step and ACE Music on a llama-toolchest or ace-server you run                                                                                                                                                                                                                                                                                                                                        |
| Server                     | `haruspex-server`: the same Rust core and services with no window, serving the SvelteKit app to browsers                                                                                                                                                                                                                                                                                                 |
| Screen capture             | XDG desktop portal on Linux ([ashpd](https://crates.io/crates/ashpd)), [xcap](https://crates.io/crates/xcap) on macOS and Windows                                                                                                                                                                                                                                                                        |
| Database                   | SQLite (via rusqlite)                                                                                                                                                                                                                                                                                                                                                                                    |
| Web search                 | Rotation of free engines, Brave Search API, SearXNG, or a local Chrome/Chromium                                                                                                                                                                                                                                                                                                                          |

## Building a release

Releases are automated with [release-please](https://github.com/googleapis/release-please):

1. Commits on `main` must use [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `chore:`, `feat!:` for breaking changes).
2. release-please keeps a pull request open, titled "chore(main): release X.Y.Z", that bumps the versions, updates `CHANGELOG.md` and collects the notes from each new commit.
3. Merge that PR to cut a release. The `Release` workflow run for that merge creates a draft GitHub release with the changelog filled in, tags it `vX.Y.Z`, and in the same run builds every platform. It attaches the installers (Linux AppImage/deb/rpm, Windows NSIS/MSI, macOS DMG), the updater bundles and their signatures, `latest.json` for the in-app updater, and the `haruspex-server` tarball.
4. Review the draft and click **Publish**.

Publishing a full release (not a pre-release) starts three more workflows. `Server image` builds `ghcr.io/tmac1973/haruspex-server` from the release's tarball and adds a pull command to the release notes. `Pages` moves the website's `/guide/` to the release. `AUR` pushes the `haruspex-bin` package to the AUR when the `AUR_SSH_KEY` secret is set. A pre-release starts none of them until it is promoted to a full release.

To build locally: `make release-local`.

### Releasing a fix for an older line

`release/0.2.x` holds 0.2 as it stood before the 0.3 refactor. A fix for it goes in a pull request with that branch as its base; CI runs on those pull requests and on every merge to a `release/` branch, as it does for `main`. release-please only runs on `main`, so a release from the branch is done by hand:

1. On the branch, bump the version in `package.json`, `package-lock.json` (both entries at the top), `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`, `src-tauri/tauri.conf.json` and `.release-please-manifest.json`, and add a section to `CHANGELOG.md`. Merge that as `chore(release): 0.2.N`.
2. Tag the merge commit and push the tag: `git tag v0.2.N <sha>` then `git push origin v0.2.N`.
3. In Actions → Release → Run workflow, pick `release/0.2.x` under "Use workflow from" and give it the tag. That builds every platform from the branch's own workflow and attaches the installers to a new draft release.
4. Fill in the draft's notes from the changelog, and clear **Set as latest release** before you publish. The website's download button follows "latest", so a 0.2 release left marked as latest would send 0.3 users back.

The AUR job skips a release older than the newest published one, the server image moves `latest` only for the newest release, and the website's guide is built from the release marked latest, so none of them moves backwards.

## Credits

The Haruspex logo is the project's own artwork and shares the project's licence. Releases before 0.3.0 used an icon made from a photograph of the **Piacenza Bronze Liver** by **Lokilech** ([Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Piacenza_Bronzeleber.jpg), CC BY-SA 3.0). See [`NOTICE.md`](./NOTICE.md).

## License

Copyright © 2025–2026 Tim MacDonald.

Haruspex is free software: you can redistribute it and modify it under the terms of the **GNU General Public License version 3**, or (at your option) any later version, as published by the Free Software Foundation. The full text is in [`LICENSE`](./LICENSE).

In plain terms: you can use it, read it, change it and share it. If you share a changed version, that version has to be free software too, under the same licence, with its source available and the original credit kept.

Haruspex is distributed in the hope that it will be useful, but **WITHOUT ANY WARRANTY** — without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See sections 15 and 16 of the GNU General Public License for details.

The application icon is licensed separately under CC BY-SA 3.0. See [`NOTICE.md`](./NOTICE.md).

> Versions up to and including v0.1.61 were released under the MIT licence. That does not change retroactively — the licence applies from this commit onward.
