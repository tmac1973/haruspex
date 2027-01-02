# Testing

Haruspex has four layers of tests. The first runs on every pull request; the
others are added by `plan/misc_futures/phase-14-automated-end-to-end-testing.md`.

| Layer              | What it drives                                                                 | Command                                    |
| ------------------ | ------------------------------------------------------------------------------ | ------------------------------------------ |
| Unit and component | modules and Svelte components, in jsdom; Rust in `cargo test`                  | `npm run test`, `cargo test --lib`         |
| UI flows           | the frontend in Chromium, with Tauri's IPC mocked and the model scripted       | `npm run e2e:ui`                           |
| Real app           | the built app through WebDriver, IPC and Rust real, model and sidecars stubbed | `npm run e2e:app:build`, `npm run e2e:app` |
| Live               | the real app against real services, on the test machines                       | _(phase 14, part 3)_                       |

## Command sandbox tests

The Rust tests for what the command sandbox confines (`command_sandbox.rs`,
`app_toolchest/access_tests.rs`) need a sandbox that works, and print
`skipped: …` and pass where it doesn't. Set `HARUSPEX_REQUIRE_SANDBOX_TESTS=1`
to make them fail instead. CI's `backend` job sets it, after loading an
AppArmor profile that lets the test binaries make user namespaces. One of them
also needs `uv` on `PATH`.

A new test that needs the sandbox skips through `skip_sandbox_test`, never
with a plain `return`, so CI notices when it stops running.

## The fake LLM

Model output changes from run to run, so every test that involves the model
talks to `e2e/fake-llm/server.mjs` instead. It is an OpenAI-compatible server
(`/v1/models`, `/v1/chat/completions`, streaming or not) that replays a
**scenario**: a JSON list of turns in `e2e/fake-llm/scenarios/`.

```json
[
	{
		"match": { "lastUser": "write the notes file" },
		"reply": { "tool_calls": [{ "name": "fs_write_text", "arguments": { "path": "notes.txt" } }] }
	},
	{ "match": { "toolResult": "notes\\.txt" }, "reply": { "content": "I wrote notes.txt." } }
]
```

- A request gets the reply of the **first** turn whose `match` fits its last
  message. `lastUser` is a case-insensitive regex tested against a user
  message, and `toolResult` one tested against a tool result. A turn with an
  empty `match` fits anything.
- No match is not an error: the reply is `(no scenario matched: <message>)`,
  so a broken test shows what the model was asked.
- `POST /__scenario {"name": "…"}` switches scenario and forgets earlier
  requests. `GET /__requests` returns every request received, so a test can
  check what the app sent.
- It never takes a port a Haruspex sidecar uses. The default is 18765.

Run it by hand with `npm run e2e:fake-llm -- --scenario chat-hello`, and
point a dev build at `http://127.0.0.1:18765` (Settings → Inference →
Remote).

**Recording a scenario** from a real model: run the fake in front of it, use
the app, and every exchange is saved as a turn.

```bash
node e2e/fake-llm/server.mjs --record my-flow --upstream http://compute:3000/v1
```

Edit the saved `match` patterns afterwards. They are the first 80 characters
of each message, escaped, which is usually more than a test should depend
on.

## UI flows (Playwright)

`npm run e2e:ui` starts the fake LLM and a dev server in the `e2e` Vite mode
on port 1430, then runs `e2e/ui/*.spec.ts` in Chromium.

This build has no `haruspex-core` behind it, so nothing here runs a model
turn: a flow that sends Chat, Code, Shell or a notebook a message is a
real-app spec (below).

- **The IPC mocks** are `src/lib/e2e/installMocks.ts`, installed by
  `src/hooks.client.ts` in the `e2e` mode only. CI builds the app for
  production and fails if the mocks' marker string is in the output.
- **A command with no mock fails the test with its name.** When a flow starts
  calling something new, add it to the table, with an answer of the type the
  Rust command returns. The jobs tables are an in-memory database
  (`src/lib/e2e/jobsDb.ts`), so a job created in a test can be run.
- **Each test starts clean,** in remote mode pointed at the fake, with the
  startup notice dismissed (`e2e/ui/fixtures.ts`). Pass more settings with
  `test.use({ settings: { … } })`.
- **Nothing leaves the machine.** Requests to anything but localhost are
  aborted and listed in the test's annotations.
- **From a spec:** `window.__e2e.mock(cmd, value)` changes one command's
  answer, and `window.__e2e.calls` lists the calls made.
- **As a browser on Remote control:** `test.use({ runs: 'browser' })` leaves
  Tauri out and answers the same table over the web API. `window.__e2e.tell()`
  sends the page a core event.

**Screenshots** (`e2e/ui/visual.spec.ts`, tagged `@visual`) are compared only
inside the pinned Playwright image, because fonts and rendering differ between
machines:

```bash
npm run e2e:ui:visual                          # compare (podman or docker)
npm run e2e:ui:visual -- --update-snapshots    # after an intended change
```

Timings and token counts are masked. CI's `e2e-ui` job runs everything,
screenshots included, in the same image.

## The real app (WebdriverIO and tauri-driver)

`e2e/app/` drives the built app the way a user would, with everything real
except the model (the fake LLM) and the sidecar binaries (stubs):

```bash
npm run e2e:app:build   # debug build with the e2e identifier, stubs swapped in
npm run e2e:app         # start the driver and run e2e/app/specs/*.e2e.mjs
```

- **Isolated from your Haruspex.** The build uses the identifier
  `com.haruspex.app.e2e` (`src-tauri/target-e2e/tauri.e2e.conf.json`, which
  `e2e/app/build.mjs` writes from `tauri.conf.json`), so its data,
  settings and WebView storage live in their own folders. Those folders are
  wiped before every spec file. Its system keychain entries are filed under
  that identifier too, not your Haruspex's (on macOS they are deleted before
  every spec file, since each build is signed afresh and the Keychain would
  ask before letting it read the last build's). It is built into
  `src-tauri/target-e2e`, so swapping in stub sidecars never touches the
  `target/` your dev app runs from.
- **Stub sidecars.** `e2e/sidecar-stub/main.rs` (plain `rustc`, no
  dependencies) answers every request `200 {"status":"ok"}` on the port it is
  given, and records its pid in `$E2E_STUB_PIDS`. The build copies it over
  llama-server, whisper-server, koko and sd-server.
- **Seeding:** `seed(settings)` in `e2e/app/helpers.mjs` writes the settings
  blob (through `webview_store_set`, since the app reloads saved keys from
  that file) and restarts the app at `/`. `REMOTE` points it at the fake LLM.
  `LOCAL` is a fresh install, which with a stub `.gguf` in its models folder
  starts the stub llama-server.
- **Over HTTP:** `startApi()` in `e2e/app/api.mjs` turns Remote control on
  through the `ownerApi` drive hook and returns a client pinned to the app's
  certificate: `get`, `post`, `rpc`, `ok` (fails on anything but 200) and
  `events` (reads `/api/v1/events` until a condition holds), as the device's
  owner, nobody, or a cookie. `hook('guestChat', token, mode)` turns guest
  chat on with a test link. A scenario reply's `delayMs` makes the fake
  model hold it back, for a test that stops a turn mid-answer.
- **From a spec:** `useScenario(name)` and `llmRequests()` drive the fake
  LLM; `role(role, name)`, `shown(find)` and `textShown(text)` find what is
  on screen; `spyIpc(stubs)` logs the IPC calls the page makes from then on,
  answering `stubs` itself (a print window, an email send), and
  `ipcCalls(cmd)` reads them back. The fake answers `GET /search` as a
  SearXNG instance with a scenario's `search` list, so `web_search` stays on
  this machine.
- **The specs:**
  - a chat round trip, and a tool call shown as its step;
  - a Code session on a real git folder: an edit and a command shown as
    cards, Open in Shell, and forks (a worktree, and read-only);
  - a notebook's chat adding a table, and a Chat table saved to a notebook;
  - printing and emailing an answer, the email preview in the dark theme,
    and contact suggestions;
  - a link in the email reader opening in the browser while the message
    stays (Linux only; a stand-in `xdg-open` notes the address);
  - a detached Shell window asking its own command approvals;
  - what a turn sent over Remote control asks, shown in the window and
    answered there, or taken down when the browser answers;
  - a tool call writing a real file, through a research job's working
    directory (Chat's needs a native folder dialog, which WebDriver can't
    drive);
  - Settings → Image generation → Generate a test image, against the fake ComfyUI in
    `e2e/fakes/comfyui.mjs`;
  - phase 13's guarantee: kill the app outright, and the model server goes
    within 2 s;
  - an audit job with two runs, against a model that finds nothing: each
    sample step records its model calls, read back through the app's own
    database commands.
  - the settings come back from the database, and the other saved keys from
    `webview-store.json`, into a webview whose `localStorage` is empty, as
    they must in a build with another origin; and an editor window that opens
    leaves the main window's settings as they are.
  - the unified server on 8788, over HTTPS only (`specs/api-*.e2e.mjs`):
    who gets in (a device's token, a cookie and its CSRF header, another
    site), the page's routes, settings refusals, a chat turn streamed over
    `/api/v1/events` and saved, notebooks, Home and jobs, the closed shell,
    this computer's own commands through the host (saved voices, Memory, a
    key refused for a server it isn't saved for), uploads; and guest chat:
    the link and its cookie, a guest's limits, a named and titled turn with
    memory off, New chat, a rotated link, and guest chat off; and turns
    (`api-turns`): a chat turn stopped while the model still answers, a long
    conversation compacted, a Code session reading a file, stopped mid-turn
    and deleted, and a research job's two steps run in core.
- **Leftover apps (Linux and macOS).** An app that outlives its spec holds the
  single-instance lock, and no later session can start. The setup gives each
  app 5 s to exit, then kills what still runs from `target-e2e` and prints
  `[e2e] killed a leftover …`.
- **What you need:**
  - **Linux:** `tauri-driver` (`cargo install tauri-driver --locked`) and
    `WebKitWebDriver`, which comes with webkit2gtk (on Ubuntu, the
    `webkit2gtk-driver` package). With no display, run under `xvfb-run -a`.
  - **Windows:** `tauri-driver` too, and an `msedgedriver` that matches the
    installed WebView2. `cargo install --git
https://github.com/chippers/msedgedriver-tool` fetches one; point
    `MSEDGEDRIVER` at it.
  - **macOS:** nothing extra. Apple ships no WebDriver for WKWebView, so
    on macOS `e2e:app:build` adds the `e2e-webdriver` Cargo feature: the app
    carries its own WebDriver (`tauri-plugin-wdio-webdriver`) on
    127.0.0.1:4444. Each spec file launches the app itself and attaches to
    its `main` window. The feature refuses to build without debug
    assertions, so it can't reach a release.
- **On the test machines:** `scripts/ci-runner/remote-test.sh windows|mac
e2e-app` runs it on the Windows PC or the Mac mini, in your desktop
  session.
- **Where it runs:**
  - **Linux:** CI's `e2e-app` job, on every PR.
  - **Windows:** the self-hosted test PC. On GitHub's hosted Windows
    runner, WebView2 never opens the debugging port msedgedriver waits for,
    although the same build passes on a desktop machine.
  - **macOS:** the Mac mini.
- **Failures** leave a screenshot in `e2e/app/output/`, which CI uploads.

**A new spec must be seen failing once.** Break what it asserts — rename the
scripted answer, say — and check the failure says plainly what is wrong.

## Before a release

A release gets a pass by Claude over all of the above, on Linux, the Windows
PC and the Mac mini, plus live passes that drive the real app against a real
model. The steps are the `release-test` skill
(`.claude/skills/release-test/SKILL.md`); each pass leaves its results in a
`Release test: <version>` issue.

## The Code tab inside WSL (Windows)

On Windows the Code tab works inside a WSL2 distro (`command_run/wsl.rs` in haruspex-services, and
`plan/archive/code-tab/phase-10-windows-wsl.md`). GitHub's hosted Windows runners have
no distro, so the tests that need one are `#[ignore]`d and run by hand on a
Windows machine with one (git installed inside it):

```bash
cargo test --lib -- --ignored wsl distro
```

They cover resolving a folder in the distro, commands and their Stop and
timeout (the whole Linux process group), background processes and the
launch sweep, files through the `\\wsl.localhost` share with symlinks in and
out of the project, search, git and worktrees in the distro, and the
editor's polling. They leave nothing behind in the distro.

Run them from a cold distro too (`wsl --shutdown` first): that is where the
worst bug hid. **Never kill a `wsl.exe`** the app started: terminating one
while its distro boots, with another starting beside it, left the WSL service
failing every call (`Wsl/Service/E_UNEXPECTED`) until `wsl --shutdown`. Stop
the Linux process group instead (`wsl::GroupState`).

## haruspex-server with App Toolchest

`node scripts/app-toolchest-e2e.mjs` runs both servers for real, with an
admin, two people and the fake LLM, and drives the web client in Chromium. It
isn't part of CI. Run it after changing how projects deploy, who may, or the
connection itself.

It needs Linux with rootless Podman (`podman.socket`), Caddy, Bubblewrap and
git, and a checkout of
[App Toolchest](https://github.com/tmac1973/app-toolchest) beside this
repository, or at `--app-toolchest DIR`, after `pnpm install && pnpm build`.
One run takes about a minute and a half, plus the build; `--no-build` uses the
last one.

- **Beside your own installs.** It has its own ports, data folders and app
  names, and starts nothing through systemd. App Toolchest runs in network
  mode as `toolchest.test`, a name only the script's programs can look up:
  haruspex-server gets its own `/etc/hosts` from Bubblewrap.
- **The admin** connects by the fingerprint, signs in, and allows one person
  to deploy while that person's page is open.
- **The first person** makes an app. Their agent, without a shell, changes a
  file and pushes it, and they publish it. Then they meet the limit.
- **The second person** tries every way into that app: the commands with the
  other's session, opening it, taking its name, the agent's tools, and git.
- **What an admin does afterwards.** The app is given away, someone loses the
  permission while App Toolchest is off and haruspex-server restarts, and a
  user is removed. The sites have to stay up, and old git tokens have to die.
- **At the end** it looks for git tokens in the projects, the logs, the
  databases and everything the model was sent.

When it fails, the servers' logs and a picture of each person's page are in
`e2e/toolchest-output/`. `--headed` shows the browser, and `--keep` leaves the
data as well.

## Driving the app with a real model

`scripts/drive.mjs` runs the same e2e build through tauri-driver, but against
a real OpenAI-compatible server (or the fake LLM), to reproduce and explore
what an agent does in the Code tab. It is a tool for a developer (or an agent)
to run by hand, not a test.

```bash
npm run e2e:app:build    # once, and after any frontend or Rust change
```

**The scripted pass** (Linux and macOS) checks the app itself, in about a
minute: a Code session (a fix, command approvals, steering, Stop, a window of
its own), Chat from the guide, an MCP prompt and a two-step job.

```bash
npm run drive -- live-pass --base-url http://compute:3000 --model ID [--out DIR]
```

It prints `ok`, `warn` (something the model also decides: read the transcript)
or `FAIL` per check, exits 1 on a `FAIL`, and adds `results.json` to the usual
results. `scripts/ci-runner/remote-test.sh mac drive` runs it on the Mac mini.

**One pass of your own prompts:** start, open one session, send each prompt once the last turn
ends, save the results, stop.

```bash
npm run drive -- run --base-url http://compute:3000 \
	--prompt "Fix the bug in the project and run it to check." \
	[--prompt "a follow-up"] [--model ID] [--api-key-env NAME] [--folder PATH] \
	[--timeout 600] [--verbose-payloads] [--no-auto-approve] [--show]
```

**Step by step:** `start` leaves the app running in a background process, and
each other command is one short call to it, which prints JSON.

```bash
npm run drive -- start --base-url http://compute:3000    # or --fake code-tab
npm run drive -- new-session [--folder PATH]             # prints the session id
npm run drive -- send <id> "Fix the bug" --wait          # returns when the turn ends or needs someone
npm run drive -- approval                                # the command waiting for approval
npm run drive -- approve allow|allow-session|deny        # presses the modal's button
npm run drive -- wait <id>                               # carry on waiting
npm run drive -- steer <id> "also add a test"            # while a turn runs
npm run drive -- cancel <id>                             # presses Stop
npm run drive -- state [<id>] [--transcript]
npm run drive -- logs --since 0                          # agent debug log; "next" is the next --since
npm run drive -- screenshot | minimise | restore | status
npm run drive -- click "button=Jobs"                     # anything else in the main window:
npm run drive -- fill 'input[placeholder="Name"]' "text" # click, fill a field, pick an option
npm run drive -- select 'select.type-select' Research
npm run drive -- settings '{"imageModels":[]}' # merge a patch into the settings
npm run drive -- stop                                    # saves the results, stops everything
```

**Through the engine** (`src/lib/engine/`, the surface the owner API will
expose): `send`, `steer`, `cancel` and `approve` take `--via engine` to send
the operation through Rust instead of pressing the UI. It's the only way to
reach a session in a detached window.

```bash
npm run drive -- detach <id>                             # the tab's ⤢: the session moves to its own window
npm run drive -- send <id> "..." --via engine --wait
npm run drive -- approve deny --via engine               # prompts.answer, in whichever window shows it
npm run drive -- events [--since N]                      # engine events from every window
npm run drive -- consistent <id>                         # do the events rebuild what session.get says?
```

**Through the owner API:** `start --api` turns Settings → Remote control on
(this computer only, a free port), adds a device, and sends every engine
operation over HTTPS (`POST /api/v1/op`) from then on: `--via engine`,
`approve --via engine`, `state`, `status`. `api-events [--seconds N]` reads
`GET /api/v1/events` for N seconds. `web-url` prints a one-time link that opens the web
client (`src/web/`) as a new device, for checking it by hand or with a browser.
The API's certificate is Haruspex's own: the driver trusts exactly it
(`scripts/drive/https.mjs`) and saves it as `owner-api.pem` in the output
folder (`status` gives the path as `apiCa`) for other scripts, such as
`curl --cacert`. A browser opened on `web-url` shows the certificate warning
once.

**Prompts and access, as the web page meets them:** `fake-mcp` adds the
Rust tests' MCP fixture (`src-tauri/tests/fixtures/mcp-era-server.js`) as
server `fake`, whose `unannotated_thing` asks before it runs; the
`remote-prompts` scenario calls it (`note hello`) and writes a skill
(`save a greeting skill`), and a session in a git repo with an `AGENTS.md`
asks about the repo first. `answer <kind> <json>` answers the first prompt of
that kind through the engine, e.g. `answer mcp '{"choice":"allow_once"}'` or
`answer skill '{"action":"save","text":"…"}'`. `access lan` (and `trusted`,
`tokens`) also returns `lan`, this computer's network address, for
connecting as another computer on the network would. The self-test covers
all of these; the web page's own cards can be clicked in Playwright's
Chromium with `ignoreHTTPSErrors`.

**Two apps (Linux):** `--instance NAME` on `start` and every command runs a
second app beside the first, with its own XDG data, config and cache
directories (under the system temp dir), D-Bus session (`dbus-run-session`),
control socket and driver; without
it, the usual single app. `npm run drive -- peers-check` uses two in one
process (`scripts/drive/peers-check.mjs`, the `peers` scenario): A with
Remote control on, and B following it as one of its other computers
(plan/archive/instance-sync/). B starts a session on A, answers its command prompt in
B's own dialog (marked **On <A>**), carries on a chat there, sees A go
offline and come back, and stops trusting A when A's certificate changes.
It checks nothing listens on the sidecar ports, so the two never collide.
mDNS isn't part of it: loopback multicast varies between machines.

`consistent` must hold for an idle session. While a turn streams, the replay
trails by a few tens of milliseconds, so `differs` listing only
`streamingContent` or `roundText` then is lag, not a bug.

- **Isolated as the specs are:** it wipes the e2e identifier's data first,
  never starts a local model server, and uses WebDriver ports of its own.
  So only one driver runs per machine, and not alongside `npm run e2e:app`.
- **The backend** is what Settings → Inference → Test connection would save:
  the app's own probe of `--base-url`, with `--model` or the first model
  `/v1/models` lists.
- **`--fake SCENARIO`** points the app at `e2e/fake-llm` instead, and
  `scenario NAME` switches scenario; `requests` shows what the app sent.
  **`--record NAME`** puts the fake in front of `--base-url` and saves each
  exchange to `e2e/fake-llm/scenarios/NAME.json`.
- **The folder** defaults to a fresh temp copy of `e2e/fixtures/average-bug`
  (`index.js` fails until the loop in `stats.js` is fixed). The copy is kept,
  so you can look at what the model changed.
- **On macOS** the window opens on your desktop, since there is no private
  display, and the app carries its own WebDriver (`e2e/app/macos.mjs`, above):
  no `tauri-driver`, and synthetic events instead of a real pointer. A model
  server on your network needs the Local Network permission, for the program
  you start the driver from.
- **Headless by default** elsewhere, on a private X server (Xvfb, or TigerVNC's Xvnc with
  no network port). `--show` opens the window on your desktop. The display is
  private but the D-Bus session isn't: on KDE, a `capture_screen` the test
  allows goes through KWin's screenshot interface and captures your real
  screen, and the picture goes to the model. Answer the prompt with **Don't**,
  or turn screen capture off, unless that is what you are testing.
- **Settings → Code → auto-approve** is on for `run`, so risky commands don't
  wait for a click nobody will make, and off for `start`, so approvals can be
  driven. `--auto-approve` / `--no-auto-approve` choose.
- **`send --wait` and `wait` return early** with `"state": "approval"` or
  `"waiting-shell"` when the turn needs a person, with `"checkpoint"` (and the
  bar's text as `note`) when a step limit paused it in the main window (answer
  with `click "button=Wrap up now"` or its continue button), and with `"timeout"` (exit
  code 3) after `--timeout` seconds; the turn keeps running. A message that
  starts no turn (a slash command such as `/skills`) returns `"no-turn"` with
  the note it showed. `chat-send --wait` returns `"prompt"` for an MCP, skill
  or repo-trust prompt as well as the chat's own.
- **`click`, `fill` and `select`** act on the one match on screen, and say so
  when several show: `--nth N` picks one (`--nth last` the last).
- **Everything a user presses is pressed in the UI:** messages are typed into
  the session's input box, approvals and Stop are clicked.
- **The control channel** is a Unix socket, `$XDG_RUNTIME_DIR/haruspex-drive.sock`,
  never a TCP port. A started driver stops itself after `--idle-timeout`
  minutes (default 60) with no commands and no turn running.
- **Results** go to `e2e/drive-output/<timestamp>/` (gitignored):
  `transcript-<id>.md` (messages, reasoning, tool calls and results, diffs)
  and `session-<id>.json` for each session, `debug.log` (the agent debug log,
  `src/lib/debugLog.ts`), `screenshot.png`, `tauri-driver.log` (`app.log` on
  macOS), and for
  `start`, `driver.log`.
- `node scripts/drive/selftest.mjs` drives the driver against the fake model;
  CI runs it after the real-app specs.

The page side is `src/lib/e2e/driveHooks.ts`, on `window.__haruspexDrive`.
Only a build with `VITE_HARUSPEX_E2E=1`, which `e2e/app/build.mjs` sets,
carries it; CI checks the production build has none of it.

### Judging 3D output

`scripts/drive/judge3d.mjs` renders GLBs an agent made side by side, one row
each, from the front, three-quarter, side and back, in one lit scene
(Playwright's Chromium and the repo's `three`). Use it to compare runs, such
as the same prompt with and without the 3D helper (Settings → Code → Helpers).

```bash
node scripts/drive/judge3d.mjs comparison.png run-a/assets/potion.glb run-b/assets/potion.glb
```

For animation, `scripts/drive/motion-sheet.mjs` draws one clip's motion sheet
and prints the clip checks, with the app's own code, exactly as `check_3d`
shows them. `--build` runs an agent's build module with the bundled kit
(`npm run build:three-kit` first), for a run that didn't rebuild its GLB.

```bash
node scripts/drive/motion-sheet.mjs --build run-a/assets/imp.js run-a/final.glb
node scripts/drive/motion-sheet.mjs run-a/attack.png run-a/final.glb Attack
```

## Evaluating a model

`scripts/model-eval.mjs` puts a running Haruspex through a fixed set of Chat and
Code prompts, each in a new chat or session, through the Remote control API, and
checks each run from what it left: the answer, the tools that ran and the files
written. It was written for the deferred-tools evaluation
(`plan/archive/deferred-tools/phase-05-results.md`) and is how to compare models, or
Settings → General → Load tools when needed on and off, on the same tasks.

The app under test is any build with Settings → Remote control on (on this
computer, `https://localhost:8788` needs nothing more), set to the model to
evaluate. The script changes only the settings its options name (Load tools
when needed, the Search helper, Code max steps), and puts them back.

```bash
npm run model-eval -- setup                     # the test folder and project (ffmpeg, git)
npm run model-eval -- prompts                   # each prompt, its tool group and what it needs
npm run model-eval -- run --label qwen9b --setting on [--prompts video-implicit,docs-pdf] [--runs 10]
npm run model-eval -- conversation --label qwen9b --setting off
npm run model-eval -- summary                   # pass rates, requests, first prompt size, per label
```

- **What a run needs:** the GitHub prompt needs a GitHub MCP server, music a
  music backend, the picture an image model; the video prompts need Settings →
  Video editing. A prompt whose feature is off fails, so leave it out with
  `--prompts`.
- **Prompts that ask:** read-only MCP tools are allowed, everything else is
  denied. A question from the model (`ask_user_question`) ends the run as a miss.
- **Records** go to `results.jsonl` in `--dir` (default the system temp folder),
  one line per run: the answer, steps, tools run, files, requests, prompt sizes
  and errors. `summary` reads them; `--label` keeps models apart. Requests,
  prompt sizes and tools come from the `[core] model call` and `[core] tool
start:` lines the window logs for each core turn (`awaitCoreTurn`);
  `scripts/model-eval/log.mjs` parses them, and a run warns when it finds none.
- **One at a time:** the script reads the app's debug log by position, so don't
  run two at once against the same app, or chat in it while it runs.
- **The conversation** is 12 turns in one chat across every tool group, for how
  a small context window holds up; it has no pass checks, so read its answers.
- **The search group** (`--prompts search`, not part of `all`) is the Search
  helper's ten "where is X" tasks (`plan/archive/search-code/phase-06-live-rerun.md`),
  run in Code sessions on a clone of Haruspex that `setup` makes at the commit
  the answers come from. A run passes when a path after the answer's `FILES:`
  is one of the task's files. `--search off|keyword|rerank` sets the helper
  (rerank: `--rerank-url`, `--rerank-model`), `--code-steps` the Code max
  steps, and `summary` gives right files, requests, total prompt tokens and
  how often `search_code` ran:

  ```bash
  npm run model-eval -- run --label p06 --prompts search --runs 1 --search keyword --code-steps 20
  ```

- Chats and sessions it makes stay in the app (memory off) until
  `npm run model-eval -- cleanup` deletes the ones `--out` names.
