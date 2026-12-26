#!/usr/bin/env bash
# Run one test suite on the source tree in ~/.haruspex-test/src: the Mac agent's
# suite runner (Windows has run-suite.ps1).
#
#   unit      npm run check + test, cargo clippy + test (what CI runs)
#   e2e-app   the real-app tests (e2e/app): the e2e build, with its own
#             WebDriver since macOS has none for WKWebView, driven in your
#             desktop session
#   drive     the same build against a real model: the driver's self-test, then
#             its live pass (scripts/drive/live-pass.mjs), on your desktop.
#             Results in ~/.haruspex-test/drive-out
#   smoke     the e2e build, launched in your desktop session: it starts its
#             (stub) model server, and after a kill -9 a relaunch clears it
#   live      npm run e2e:live    } added by plan/misc_futures phase 14;
#                                 } until then it says so and fails

set -euo pipefail
suite=${1:-unit}
cd "$HOME/.haruspex-test/src"
export PATH="$HOME/.npm-global/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
# Outside the source tree, which is replaced on every run: keeps incremental
# builds across runs.
export CARGO_TARGET_DIR="$HOME/.haruspex-test/cache/target"

echo "== $suite on $(hostname) at $(date)"
# remote-test.sh records what it sent: the tree has no .git.
echo "== $(cat .remote-test-rev 2>/dev/null || echo 'unknown revision') · node $(node -v) · $(cargo --version)"

# npm ci only when the lockfile changed.
lock_hash=$(shasum -a 256 package-lock.json | cut -d' ' -f1)
stamp="$HOME/.haruspex-test/cache/npm-lock.sha256"
mkdir -p "$HOME/.haruspex-test/cache"
if [[ ! -d node_modules || "$(cat "$stamp" 2>/dev/null)" != "$lock_hash" ]]; then
    echo "== npm ci"
    npm ci
    echo "$lock_hash" >"$stamp"
fi

# tauri-build validates every externalBin path at compile time. Placeholders,
# as CI uses, unless real sidecars were fetched.
target=$(rustc --print host-tuple)
mkdir -p src-tauri/binaries/{node-modules,libs,sd-libs,media,espeak-ng-data/lang/placeholder}
for name in haruspex-{llama-server,whisper-server,koko,pocket-tts,ruff,node,uv,sd-server,ffmpeg,ffprobe,melt}; do
    bin="src-tauri/binaries/${name}-${target}"
    [[ -e "$bin" ]] || { echo '#!/bin/sh' >"$bin" && chmod +x "$bin"; }
done
for f in node-modules libs sd-libs media espeak-ng-data espeak-ng-data/lang espeak-ng-data/lang/placeholder; do
    touch "src-tauri/binaries/$f/.placeholder"
done

npm_script() {
    if node -e "process.exit(require('./package.json').scripts['$1'] ? 0 : 1)"; then
        npm run "$1"
    else
        echo "!! npm script '$1' does not exist yet (plan/misc_futures phase 14)"
        return 1
    fi
}

# For a suite that drives the app's window, on the desktop.
need_desktop() {
    # Behind the lock screen WebKit counts the page as hidden and stops its
    # animations and timers, so a toast never fades in and specs fail for
    # no reason of their own. Say so instead.
    # Read whole first: grep -q stopping early would fail ioreg, and pipefail the test.
    local session
    session=$(ioreg -n Root -d1)
    if [[ $session == *'"CGSSessionScreenIsLocked"=Yes'* ]]; then
        echo "!! the Mac's screen is locked: unlock its desktop, then run $suite again"
        exit 1
    fi
    # And keep the display from sleeping, and so locking, mid-run.
    caffeinate -d -w $$ &
}

# The e2e build carries its own WebDriver on macOS (e2e/app/build.mjs).
build_test_app() {
    export E2E_TARGET_DIR="$HOME/.haruspex-test/cache/target-e2e"
    npm run e2e:app:build
}

case "$suite" in
    unit)
        echo "== npm run check"
        npm run check
        echo "== npm run test"
        npm run test
        echo "== cargo clippy"
        # --workspace: without it cargo tests the app alone, and leaves out the
        # crates, which hold most of the code that differs by system.
        cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings
        echo "== cargo test"
        cargo test --manifest-path src-tauri/Cargo.toml --workspace --no-fail-fast
        ;;
    e2e-app)
        need_desktop
        build_test_app
        # remote-test.sh's E2E_SPEC: one spec file instead of all of them.
        spec=$(cat .remote-test-spec 2>/dev/null || true)
        npm run e2e:app -- ${spec:+--spec "e2e/app/specs/$spec.e2e.mjs"}
        ;;
    drive)
        # remote-test.sh's DRIVE_BASE_URL and DRIVE_MODEL, which the driver reads.
        if [[ ! -s .remote-test-drive ]]; then
            echo "!! drive needs a model: DRIVE_BASE_URL=… DRIVE_MODEL=… remote-test.sh mac drive"
            exit 1
        fi
        { read -r DRIVE_BASE_URL && read -r DRIVE_MODEL; } <.remote-test-drive
        export DRIVE_BASE_URL DRIVE_MODEL
        need_desktop
        build_test_app
        # Outside the source tree, which the next run replaces.
        out="$HOME/.haruspex-test/drive-out"
        rm -rf "$out"
        echo "== the driver, against the fake model"
        node scripts/drive/selftest.mjs
        echo "== live pass: $DRIVE_MODEL at $DRIVE_BASE_URL"
        node scripts/drive.mjs live-pass --out "$out"
        ;;
    smoke)
        # No WebDriver for WKWebView, so no settings to seed: a fresh install
        # with a model file in its folder starts the model server by itself.
        # macOS can't make a child die with its parent (sidecar_process.rs);
        # the guarantee here is the launch sweep (orphans.rs): kill the app
        # outright, launch it again, and the old server goes.
        build_test_app
        id=com.haruspex.app.e2e
        # A bare binary's WebKit data goes under its executable's name, not
        # the bundle id, and e2e-app leaves its seeded settings (a remote fake
        # model, so no model server) there.
        rm -rf "$HOME/Library/Application Support/$id" "$HOME/Library/Caches/$id" \
            "$HOME/Library/WebKit/$id" "$HOME/Library/WebKit/haruspex"
        mkdir -p "$HOME/Library/Application Support/$id/models"
        echo 'not a real model' >"$HOME/Library/Application Support/$id/models/e2e-stub.gguf"
        E2E_STUB_PIDS=$(mktemp -d)
        export E2E_STUB_PIDS
        pidfile="$E2E_STUB_PIDS/haruspex-llama-server.pid"
        launch() {
            rm -f "$pidfile"
            "$E2E_TARGET_DIR/debug/haruspex" >>"$HOME/.haruspex-test/smoke-app.log" 2>&1 &
            app=$!
            for _ in $(seq 60); do [[ -s $pidfile ]] && break; sleep 1; done
            [[ -s $pidfile ]] || { echo "!! the app never started its model server"; kill -9 "$app"; exit 1; }
            server=$(cat "$pidfile")
            echo "== app $app started the model server $server"
        }
        : >"$HOME/.haruspex-test/smoke-app.log"
        launch
        screencapture -x "$HOME/.haruspex-test/smoke.png" 2>/dev/null || echo "(no screenshot: Screen Recording not allowed)"
        old=$server
        kill -9 "$app"
        sleep 2
        kill -0 "$old" 2>/dev/null && echo "== the model server $old outlived the app, as expected on macOS"
        launch
        for _ in $(seq 50); do kill -0 "$old" 2>/dev/null || break; sleep 0.2; done
        if kill -0 "$old" 2>/dev/null; then
            kill -9 "$old" "$server" "$app"
            echo "!! relaunching did not stop the orphaned model server $old"
            exit 1
        fi
        echo "== relaunching stopped the orphaned model server"
        kill -9 "$app"
        sleep 1
        kill -9 "$server" 2>/dev/null || true
        ;;
    live) npm_script e2e:live ;;
    *)
        echo "unknown suite: $suite (unit, e2e-app, drive, smoke, live)"
        exit 2
        ;;
esac
echo "== $suite passed"
