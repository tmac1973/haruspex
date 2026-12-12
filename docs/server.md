# haruspex-server

`haruspex-server` is Haruspex with no window. It builds the same core and
services as the desktop app (`src-tauri/crates/haruspex-server/`) and serves
the browser client over HTTPS, as Remote control does. It is not packaged yet.

## Build and run

```bash
npm run build                                   # the web client, into build/
cd src-tauri
cargo build --release -p haruspex-server
./target/release/haruspex-server --resources target/release --web ../build --pair laptop
```

`--pair NAME` adds a device and prints a link that pairs a browser with it.
The link works for 10 minutes. Each run with `--pair` adds another device.

| Option | Default |
|---|---|
| `--data-dir DIR` | `$HARUSPEX_DATA_DIR`, else `~/.local/share/haruspex-server` |
| `--resources DIR` | the folder the program is in; holds the `haruspex-*` sidecars and `binaries/libs/` |
| `--web DIR` | `RESOURCES/build` |
| `--port N` | Settings → Remote control's port, else 8788 |
| `--bind-all` | Settings → Remote control's choice, else this computer only |

The server follows the settings it keeps in its own database: who connects
without a token (Settings → Remote control → Access), Inference, Image
generation and the rest. Change them from a paired browser's Settings, with
a device that has the Settings permission.

It runs `run_python` in the same operating-system sandbox as the app (see
`docs/windows-python-sandbox.md` for Windows). Python and its packages live
under the cache folder (`python/`), and the sandbox hides the data folder.
The server starts itself as the sandbox's helper, so keep the binary where
it was started from while it runs.

A Code session's `run_command` runs on the server as in the app, with
Settings → Shell → Memory limit, and its background processes keep their logs
under the cache folder (`code-bg/`). A watched background command isn't
followed: no window is there to take its notice turn.

Turns get the same host tools as the app with its window closed: document
readers and downloads, pictures, clips, speech and music on the servers
Settings names, video editing and transcription, documents, spreadsheets and
decks on the bundled Node, PDF pages, `check_3d` in an installed Chromium,
calendars, contacts and cameras. The office builder and `check_3d`'s helpers
come from the web client's `helpers/` (`--web`); a dev build reads the
repository's `static/helpers/`.

A job's pictures, clips and music are made as the app makes them with its
window closed. The MCP servers turned on in Settings → MCP servers start
with the server, as they do with the app, and turns see their tools. Code
turns take a folder's lease, save files for Rewind and get worktrees for
jobs and writing subtasks, as in the app. Memory's embedder and notebooks'
scratch folder (`notebook_work/`) live in the data folder. A job's notice, which the app shows as a desktop notification,
goes to the log. The Shell tab's live terminal works from a browser, when
Settings → Remote control → Allow remote shell access is on; its output goes
out as core events. Research by email's inbox watchers start
with the server and follow the saved jobs and accounts, checked every
minute. The cameras' watchers follow Settings → Cameras the same way; their
events go to the database, with no window to show them. The PR watcher polls the pull requests
Code sessions are bound to and saves what it sees; Auto-fix, which a window
drives, doesn't run. The skills Haruspex ships are copied into the data folder's
`skills/` at start, as the app copies them.

It starts llama-server from Settings → Inference, as the app does. No page
talks to llama-server, so its CORS lets no page read a reply. Stop it
with Ctrl-C or SIGTERM; it stops its sidecars and MCP servers first.

## What it doesn't do yet

- Terminals in the browser: the Shell tab's live terminal needs the app's
  terminal manager.
- Anything that needs the desktop window: the window's own Code engine
  (`/api/v1/op`), screen capture and keeping the computer awake.
- Show download progress: model downloads run, but nothing reports progress.
