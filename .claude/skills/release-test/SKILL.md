---
name: release-test
description: Test latest main before a release — every automated suite on Linux, the Windows PC and the Mac mini, then live passes that drive the real app against a real model — and record the results in a GitHub issue. Use when Tim asks to test main before releasing, or for a "release test" / "live test" pass.
---

# Release test

A pass over latest `main` before a release. You run it; Tim reads the issue
it leaves. Work in a git worktree, never in the checkout `tauri dev` runs from.

Ask Tim which model to drive with if he hasn't said (an OpenAI-compatible
server, usually on `compute:3000`; `curl http://compute:3000/v1/models` shows
what is loaded). The test machines are `haruspex-win` and `haruspex-mac`
(`scripts/ci-runner/README.md`); check both answer `ssh <host> echo ok`.

## 0. Set up

- Bring the worktree to `origin/main`. Note the last tag
  (`git tag --sort=-creatordate | head -1`) and list what changed since:
  `git log --format=%s <tag>..origin/main | grep -E '^(feat|fix)'`.
- Read the open issues (`gh issue list`), especially the hand-test one, and
  the last runs on main: `gh run list --branch main --limit 12`. A failing
  `Platforms` run is the first thing to look into.
- Open an issue, `Release test: <version>`, with a checklist of the stages
  below; tick boxes and add comments as you go. Close it when the release is
  published and stage 4 is done; if an older one is still open, ask Tim.
- In the worktree: `npm ci`; sidecars from the main checkout with
  `cp -asf <main checkout>/src-tauri/binaries/. src-tauri/binaries/`. The
  `-f` matters: without it the placeholders `ci-placeholder-sidecars.sh` left
  (10-byte files) stay, and look like broken sidecars later. It also turns the
  tracked `.gitkeep` there into a link: `git checkout -- src-tauri/binaries`.
  `npx playwright install chromium chromium-headless-shell` if a run says the
  browser is missing. If port 1430 is taken (another worktree's preview),
  change `APP_PORT` in `playwright.config.ts` for the run and put it back.
- The test machines' node must satisfy every dev dependency's `engines`
  (`npm ci` stops on EBADENGINE): `brew upgrade node@22` on the Mac,
  `winget install --id OpenJS.NodeJS.LTS --version <v>` on Windows.
- **Room on the test machines.** A workspace build takes tens of GB. Look
  first (`df -h ~` on the Mac, `Get-PSDrive C` on Windows). When it is short,
  delete old build folders only: `~/.haruspex-test/cache/target*` on both, and
  `src-tauri/target` in the checkouts on Windows. Check no suite is running
  (`~/.haruspex-test/busy`). The next build is then a cold one.
- **An installed Haruspex on a test machine** holds port 8765 with its own
  model server, and the e2e app rightly won't kill a server that isn't its
  own: Mac `smoke` says "the app never started its model server" and Windows
  `sidecar.e2e` says "never had a model server of its own". Check first
  (`ps -ax | grep Haruspex.app` on the Mac; `Get-CimInstance Win32_Process`
  for `*Haruspex*` on Windows) and ask Tim before quitting it. On the Mac
  `osascript -e 'quit app "Haruspex"'` works over SSH. On Windows a plain
  `taskkill` can't reach the desktop session, so it takes
  `taskkill /PID <app> /F`, which also stops its sidecars.
- **The Mac's screen must be unlocked** for `mac e2e-app` and `mac drive`:
  behind the lock screen WebKit stops the page's timers, so the suite refuses
  to start. Ask Tim to unlock it; never type a password.
- **A private session.** `private-session.sh` in this folder runs a command on
  a display, D-Bus session, network and home folders of its own, so Tim's
  running Haruspex and desktop aren't touched. Use it for everything that runs
  on the fake model. It needs `kwin_wayland` and `Xwayland`, not `Xvfb`.
- **A display for the live passes.** They need the network, so they can't use
  that script. With `Xvfb` installed there is nothing to do. Without it, start
  a virtual KWin and put an `Xvfb` stand-in on `PATH` that runs a rootful
  Xwayland inside it:

  ```bash
  env -u DISPLAY WAYLAND_DISPLAY= kwin_wayland --virtual --no-lockscreen \
      --socket wl-hx-live --width 1400 --height 900 --exit-with-session "sleep infinity" &
  # $SCRATCH/bin/Xvfb:
  exec env WAYLAND_DISPLAY=wl-hx-live Xwayland "$1" -nolisten tcp -geometry 1400x900
  ```

## 1. Automated suites

Start the remote ones first, in the background; they take 10–25 minutes, and
about twice that after the build folders were cleared. `P` is
`.claude/skills/release-test/private-session.sh`.

| Where   | Command                                                                           | Covers                                                                                                                                                                            |
| ------- | --------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Linux   | `npm run check`, `lint`, `format:check`, `test`                                   | the frontend, as CI does                                                                                                                                                          |
| Linux   | the Rust commands and small checks below                                          | the app and its three crates, as CI does                                                                                                                                          |
| Linux   | `CI=1 npx playwright test`                                                        | UI flows (screenshots run only in CI's container)                                                                                                                                 |
| Linux   | `npm run e2e:app:build`, then `$P npm run e2e:app`                                | the real app, sidecars stubbed                                                                                                                                                    |
| Linux   | `$P node scripts/drive/selftest.mjs`                                              | the driver, against the fake model                                                                                                                                                |
| Linux   | `$P npm run drive -- peers-check`                                                 | two apps, one following the other as another computer; CI doesn't run it                                                                                                          |
| Windows | `scripts/ci-runner/remote-test.sh windows unit`, then `windows e2e-app`           | the same, in WebView2                                                                                                                                                             |
| Windows | `scripts/ci-runner/remote-test.sh windows sandbox`                                | the Python sandbox's AppContainer; needs Tim signed in, and no other suite runs these tests                                                                                       |
| Mac     | `scripts/ci-runner/remote-test.sh mac unit`, then `mac smoke`, then `mac e2e-app` | unit; the app launches and starts its model server, and after a `kill -9` a relaunch clears the orphan; the real-app tests in WKWebView (the e2e build carries its own WebDriver) |

The Rust commands run from `src-tauri/`. Without `--workspace` cargo tests the
app alone, which leaves out most of the tests:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
```

`shell_code_integration` fails while an empty `/tmp/.git` exists (Codex makes
one). Give the tests a `/tmp` of their own:
`bwrap --dev-bind / / --tmpfs /tmp --die-with-parent cargo test …`.

The small checks run from the repo root:

```bash
node scripts/check-ipc.mjs && node scripts/check-constants.mjs
node scripts/check-sidecar-coverage.mjs && node scripts/check-rust-cycles.mjs
node scripts/build-guide.mjs $SCRATCH/guide && node scripts/build-showcase.mjs $SCRATCH/showcase
scripts/export-ipc-types.sh && git diff --exit-code -- src/lib/ipc
```

A test count far below the last pass's is a failure too: a suite that finds
nothing passes. The `Platforms` workflow doesn't use `--workspace`, so the
test machines are the only place the crates' tests run on Windows and macOS.

`remote-test.sh` sends the working tree as it is, uncommitted changes
included, so a fix can be tested on all three before it is pushed. It sends
`scripts/ci-runner/agent/*` too, so a changed suite needs no copying by hand.
`E2E_SPEC=<name> scripts/ci-runner/remote-test.sh <host> e2e-app` reruns one
spec (`e2e/app/specs/<name>.e2e.mjs`): a spec that fails in the full run but
passes alone is a race worth an issue, not a pass. On the Mac, `sidecar.e2e`
skips by design (a macOS child can't die with its parent); `mac smoke` covers
it. CI's own Windows and macOS jobs run no wdio specs, so these machines are
the only place they run.

## 2. Live passes

`scripts/drive.mjs` (docs/testing.md, "Driving the app with a real model")
runs the e2e build against the real model.

### The scripted pass: Linux and the Mac

Run this first, on both. It takes about a minute, and prints a line per check:

```bash
npm run drive -- live-pass --base-url http://compute:3000 --model <id> --out $SCRATCH/drive/pass
DRIVE_BASE_URL=http://compute:3000 DRIVE_MODEL=<id> scripts/ci-runner/remote-test.sh mac drive
```

It covers a Code session (the fixture's bug, a system command, `kill -9
999999` denied and allowed, a steer, Stop, a detached window through the
engine), Chat from the guide, an MCP prompt and a two-step research job. `FAIL`
is the app's; `warn` may be the model's, so read the transcript, `chat-*.json`
and `job-run.json`.

The Mac's run builds the app, runs the driver's self-test, then the pass, on
its desktop. Read what it leaves:
`scp -r 'haruspex-mac:.haruspex-test/drive-out/*' $SCRATCH/mac-drive/`.

- macOS keeps an app off the local network until a person allows it, so the
  model server comes to the Mac's loopback through SSH, and the suite says at
  once when it can't. A run should put no "find devices on local networks"
  prompt on the desktop. If one shows, leave it for Tim.
- Its WebDriver sends synthetic events, so a real pointer and `:hover` aren't
  tested there.

### Step by step: Linux

Then what the scripted pass leaves out, and each area the release touched.
Start one app for the session (only one driver runs per machine):

```bash
node scripts/drive.mjs start --api --base-url http://compute:3000 --model <id> \
    --out $SCRATCH/drive/live --idle-timeout 120
```

What has worked (the scripted pass already does Code tab to Chat, MCP and the
two-step job: repeat those by hand only where the release touched them):

- **Code tab:** `new-session`, then `send <id> "Fix the bug…" --wait`; a
  follow-up prompt; check the fixture's `node index.js` passes.
- **Approvals:** ask for exactly `kill -9 999999` (no such PID; harmless, and
  it matches the risk patterns). `approval`, `approve deny`, then once more
  with `approve allow`. Never ask the model for `rm` or anything destructive.
- **Steer:** `send` a turn that runs `sleep 20 …`, then `steer` mid-turn.
- **Stop:** a turn told to run `sleep 45` **in the foreground**; `cancel`, and
  check with `pgrep` the process went. Left to itself the model may run long
  commands in the background; then check the "background command finished"
  turn arrives when it ends.
- **Windows and the engine:** `detach <id>`, `send … --via engine --wait`,
  `consistent <id>`.
- **Chat:** `chat-send new "<question about a setting>" --wait`; the model
  should answer from the guide (`haruspex_docs`).
- **Web client:** `web-url`, open it in Playwright's Chromium with
  `ignoreHTTPSErrors`, save `storageState`, send from a session, answer a
  prompt there. Collect `pageerror` and console errors.
- **MCP:** `fake-mcp`, ask Chat to call `mcp__fake__unannotated_thing`, allow
  it (from the web page, or `answer mcp '{"choice":"allow_once"}'`).
- **Skills:** a session in a throwaway git repo, `send <id> "/init "` (the
  trailing space: a bare `/init` + Enter only completes the menu), answer the
  `agentsMd` prompt with `answer skill '{"action":"save","text":…}'`.
- **Worktree session:** Code → **New session** on that repo; the **Work in a
  new worktree** box appears a moment after the dialog opens.
- **Jobs:** through the API with `op`: `jobs.create` a two-step research job
  (`{"type":"jobs.create","job":{"name":"…","job_type":"research"},"steps":["…","…"]}`),
  `jobs.run` it, poll `runs.get` until it isn't `queued` or `running`, check the
  second step's `prompt_rendered` carries the first one's output, then
  `jobs.delete` it. `job` takes only `name`, `description`, `working_dir`,
  `job_type` and the `model_remote_*` fields; a type's settings go in a
  top-level `config` object (`{"type":"jobs.create","job":{…},"config":{"keep":2}}`),
  and `jobs.update` takes the same `config`.
  A guided-planning job's questions show in `approval` with their `runId`;
  answer them with `answer question …`. One `screenshot` of the Jobs tab for
  the nesting and the run view.
- **Back up and restore:** a `backup` job with `working_dir` set to an empty
  scratch folder and `config` `{"keep":2}`; run it three times and check two
  archives are left. Then Settings → General → **Backups** → **Restore…** →
  **Restore and restart**. The app restarts, which ends the driver's WebDriver
  session (API calls still work): do it last, check over `op` that a run made
  after the backup is gone, then `stop` the driver and the restarted app.
- **Windows:** copy `remote-drive.ps1` from this folder to the repo root as
  `.remote-drive.ps1`, set the model in it, run
  `scripts/ci-runner/remote-test.sh windows drive`, then
  `scp -r 'haruspex-win:.haruspex-test/drive-out/*' …` (quoted, or zsh stops
  at the `*`) and read the transcripts.
  Delete `.remote-drive.ps1` afterwards; it is not committed. It covers a
  Windows folder (PowerShell) and a folder in the WSL distro.

Read every transcript and `debug.log`, not just the summary line. Judge the
**app**, not the model: a model that refuses a test codeword, or answers from
memory instead of calling a tool, is not a bug. A prompt that never appears,
a turn that never ends, a wrong path, a stale UI, or an error in the log is.

What the driver returns: `send --wait` gives `no-turn` (with the pane's
note) for a slash command that starts no turn, and `prompt` or `approval`
when a turn waits on someone, as `chat-send --wait` does for its prompts.
`click`, `fill` and `select` act on the one match on screen; when several
show (each message's **Fork from here**), pick with `--nth N` or `--nth last`.
A modal (an approval, the fork dialog) covers everything else: answer or
cancel it before clicking on.
`click` takes CSS or `button=Text`; there is no `text=` form, and `--nth`
counts from 1. For anything else (a list row, a checkbox by its label),
`window-exec main "(() => { … })()"`: WebDriver's script runs as a function
body, so a bare `const` at the top is refused.

### haruspex-server

The server has users, a web client and backups of its own, and no suite
drives it live. `server-check.mjs` in this folder does, on a scratch data
folder and port 8790 (Tim's app has 8788):

```bash
npm run build && (cd src-tauri && cargo build -p haruspex-server)
node .claude/skills/release-test/server-check.mjs --base-url http://compute:3000 --model <id>
```

It checks sign-in, a chat turn, that one user can't see another's chats, the
refusals for someone who isn't an admin, the audit log, and a backup and
restore. A model the server lists may still not load; the script says so.

Then the page by hand: add `--keep`, open the address it prints in
Playwright's Chromium with `ignoreHTTPSErrors` (the browser pane refuses the
certificate), sign in as each user, and send a Chat and a Code prompt. Stop
the pid it prints and delete its folder afterwards. Don't save an API key
there: a server run on Tim's desktop puts it in the real keychain, under
`com.haruspex.server`.

## 3. Packaging

`npm run tauri build` on Linux with the real sidecars, with the Release
workflow's environment, or linuxdeploy can't find the sidecars' libraries and
the AppImage fails:

```bash
NO_STRIP=1 LD_LIBRARY_PATH="$PWD/src-tauri/binaries/libs:$PWD/src-tauri/binaries:$PWD/src-tauri/binaries/sd-libs:$PWD/src-tauri/binaries/media/lib" \
    npm run tauri build -- --bundles appimage,deb,rpm
```

Check the deb, rpm and AppImage are made and list `/usr/bin/haruspex-*`
(`dpkg -c`, `rpm -qlp`, or `bsdtar -tf` where those are missing), with
`haruspex-melt` among them and `usr/lib/Haruspex/binaries/media/` beside.

Then the media bundle, with no Shotcut, Kdenlive or ffmpeg installed (a clean
VM, or `dnf remove kdenlive mlt ffmpeg-free` on Fedora): install the rpm,
open Settings → Video editing, check all three tools say **bundled**, and
render `scripts/fixtures/qtblend-smoke.mlt` with the installed melt through
`video_render` or `scripts/media-smoke.sh` pointed at `/usr`. On mactest and
wintest, after the Release workflow, the same from the installed app.

The server's tarball and image, from the same sidecars (`docs/server.md`):

```bash
npm run build && scripts/package-server.sh --version <version> --out $SCRATCH/dist
scripts/server-image.sh $SCRATCH/dist/haruspex-server-<version>-x86_64-unknown-linux-gnu.tar.gz --tag hx-release-test
```

Sidecars built on a newer distro need a newer glibc than the image has, and
`server-image.sh` refuses them. Take the release's sidecars then: copy
`/opt/haruspex-server` out of the last published image (`podman create`, then
`podman cp`), put its `haruspex-*` tools and `binaries/` in the tarball in
place of this computer's, keep the new `haruspex-server`, and build again.

Start both and open the page. `install.sh` changes the system, so it needs a
VM or Tim.

## 4. After the Release workflow

The Windows and macOS installers exist only once the Release workflow has
built them, as a draft release. Before it is published, on wintest and
mactest (ask Tim before replacing an installed Haruspex):

- Install the real package. Windows: the installer and the installed
  `haruspex.exe` are signed (`Get-AuthenticodeSignature`). Mac: it opens with
  no Gatekeeper refusal (`spctl -a -vv /Applications/Haruspex.app`).
- Settings → Video editing says **bundled** for all three tools.
- A Code session's `check_3d` returns pictures.
- Settings → Remote control: the pairing link opens the web client from
  another computer, and a reload of `/` still shows the app.
- The hand-test issue's Mac and Windows boxes that the release touches.

After it is published:

- Update from the previous version with the notice in the window (Windows,
  Mac, AppImage).
- `aur`, `server-image` and `pages` run on `released`, so not for a
  pre-release until it is promoted. Check that they passed.

Editing the draft through the API detaches its tag unless the request also
sends `tag_name`: send it each time, and check the tag before publishing.

## 5. Report

- Fix what you can in a PR (CI-only failures, harness bugs). Ask before
  committing or pushing.
- A comment on the release-test issue: a table of stages with pass/fail,
  evidence and test counts; the bugs found (filed as issues, or fixed in the
  PR); and what still needs Tim — at least: screen capture, voice, image
  generation on his ComfyUI, mail and calendar, local inference on a real
  GPU (Metal on the Mac: its suites use a stub model server), what macOS
  itself asks or shows (microphone and screen-recording prompts, the Dock,
  start at login), and anything left in the hand-test issue. The Mac's UI is
  not on this list: `mac e2e-app` and `mac drive` cover it.
