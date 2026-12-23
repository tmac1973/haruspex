#!/usr/bin/env bash
# Run a test suite on the Mac mini or the Windows machine, from here, against
# your working tree as it is now (uncommitted changes included).
#
#   scripts/ci-runner/remote-test.sh mac|windows|both [suite]
#
# suite: unit (default), e2e-app, drive, sandbox, smoke, live — see the README.
# E2E_SPEC=research runs only e2e/app/specs/research.e2e.mjs in e2e-app.
# `mac drive` needs DRIVE_BASE_URL and DRIVE_MODEL, the server (as this
# computer reaches it) and model to use.
#
# Hosts are SSH aliases, haruspex-mac and haruspex-win, from ~/.ssh/config
# (the setup scripts print the entry to add). Override with
# HARUSPEX_MAC_HOST / HARUSPEX_WIN_HOST.
#
# It packs the files git tracks or would track (so target/ and node_modules
# stay here), copies them over, starts the suite in your desktop
# session, streams the log, and exits with the suite's result. With `both`,
# the two run at once and the logs go to files, printed when each finishes.

set -euo pipefail

target=${1:-}
suite=${2:-unit}
MAC=${HARUSPEX_MAC_HOST:-haruspex-mac}
WIN=${HARUSPEX_WIN_HOST:-haruspex-win}
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)

usage() {
    sed -n '2,18p' "$0"
    exit 2
}

pack() {
    local out=$1
    (
        cd "$root"
        # Written first, so `ls-files -o` lists it with the untracked files.
        git describe --always --dirty >.remote-test-rev
        if [[ -n ${E2E_SPEC:-} ]]; then echo "$E2E_SPEC" >.remote-test-spec; fi
        if ((${#tunnel[@]})); then
            printf '%s\n' "http://127.0.0.1:$TUNNEL_PORT" "$DRIVE_MODEL" >.remote-test-drive
        fi
        git ls-files -co --exclude-standard -z |
            tar --null --ignore-failed-read -T - -czf "$out" 2>/dev/null
        rm -f .remote-test-rev .remote-test-spec .remote-test-drive
    )
}

run_on() {
    local os=$1 host=$2 tgz=$3
    echo "-- $os ($host): copying $(du -h "$tgz" | cut -f1)"
    scp -q "$tgz" "$host:.haruspex-test/src.tgz"
    # The agent's scripts, as this tree has them: setup copies them once, and
    # a machine left with old ones runs old suites (wintest once ran the
    # sandbox suite's filter on a crate its tests had left, and passed with 0).
    if [[ $os == mac ]]; then
        scp -q "$root"/scripts/ci-runner/agent/{ci-remote,run-suite}.sh "$host:.haruspex-test/"
    else
        scp -q "$root"/scripts/ci-runner/agent/{ci-remote,run-suite}.ps1 "$host:.haruspex-test/"
    fi
    # unit needs no desktop: it runs in the SSH session itself, so it works
    # with the machine locked or nobody signed in. UI suites go through the
    # agent in your desktop session.
    if [[ $os == mac ]]; then
        if [[ $suite == unit ]]; then
            ssh "$host" '~/.haruspex-test/ci-remote.sh direct' "$suite"
        elif [[ $suite == drive ]]; then
            # Before anything starts: does the Mac reach the server through here?
            ssh "${tunnel[@]}" "$host" "curl -fsS -m 15 -o /dev/null http://127.0.0.1:$TUNNEL_PORT/v1/models"
            ssh "$host" '~/.haruspex-test/ci-remote.sh start' "$suite"
            ssh "${tunnel[@]}" "$host" '~/.haruspex-test/ci-remote.sh wait'
        else
            ssh "$host" '~/.haruspex-test/ci-remote.sh start' "$suite"
            ssh "$host" '~/.haruspex-test/ci-remote.sh wait'
        fi
    else
        local ps="powershell -NoProfile -ExecutionPolicy Bypass -File .haruspex-test\\ci-remote.ps1"
        if [[ $suite == unit ]]; then
            ssh "$host" "$ps -Action direct -Suite $suite"
        else
            ssh "$host" "$ps -Action start -Suite $suite"
            ssh "$host" "$ps -Action wait"
        fi
    fi
}

[[ -n $target ]] || usage
[[ $suite =~ ^[a-z0-9-]+$ ]] || {
    echo "bad suite name: $suite" >&2
    exit 2
}
[[ ${E2E_SPEC:-} =~ ^[a-z0-9-]*$ ]] || {
    echo "bad E2E_SPEC: $E2E_SPEC (a spec's name, as in research)" >&2
    exit 2
}
# macOS keeps a desktop app off the local network until a person allows it, and
# asks again for each new node. Its own loopback needs no permission, so `mac
# drive` reaches the model server through the SSH connection from here.
TUNNEL_PORT=${DRIVE_TUNNEL_PORT:-18765}
tunnel=()
if [[ $suite == drive && $target != win* ]]; then
    if [[ -z ${DRIVE_BASE_URL:-} || -z ${DRIVE_MODEL:-} ]]; then
        echo "$target drive needs DRIVE_BASE_URL and DRIVE_MODEL" >&2
        exit 2
    fi
    [[ $DRIVE_BASE_URL =~ ^http://([a-zA-Z0-9.-]+)(:([0-9]+))?/*$ ]] || {
        echo "DRIVE_BASE_URL must be http://host[:port], not $DRIVE_BASE_URL" >&2
        exit 2
    }
    server="${BASH_REMATCH[1]}:${BASH_REMATCH[3]:-80}"
    tunnel=(-o ExitOnForwardFailure=yes -R "127.0.0.1:$TUNNEL_PORT:$server")
fi
tgz=$(mktemp --suffix=.tgz)
trap 'rm -f "$tgz"' EXIT
pack "$tgz"

case "$target" in
    mac) run_on mac "$MAC" "$tgz" ;;
    windows | win) run_on windows "$WIN" "$tgz" ;;
    both)
        logs=$(mktemp -d)
        run_on mac "$MAC" "$tgz" </dev/null >"$logs/mac.log" 2>&1 &
        mac_pid=$!
        run_on windows "$WIN" "$tgz" </dev/null >"$logs/windows.log" 2>&1 &
        win_pid=$!
        echo "running on both; logs in $logs"
        status=0
        for os in mac windows; do
            pid=$([[ $os == mac ]] && echo $mac_pid || echo $win_pid)
            if wait "$pid"; then result=passed; else result=FAILED; status=1; fi
            echo
            echo "======== $os: $result ========"
            tail -n 40 "$logs/$os.log"
        done
        exit $status
        ;;
    *) usage ;;
esac
