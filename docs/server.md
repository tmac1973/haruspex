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

It starts llama-server from Settings → Inference, as the app does. Stop it
with Ctrl-C or SIGTERM; it stops its sidecars and MCP servers first.

## What it doesn't do yet

- Run Python: the desktop's operating-system sandbox for it lives in the app.
- Terminals in the browser: the Shell tab's live terminal needs the app's
  terminal manager.
- Anything that needs the desktop window: the window's own Code engine
  (`/api/v1/op`), screen capture and keeping the computer awake.
- Show download progress: model downloads run, but nothing reports progress.
