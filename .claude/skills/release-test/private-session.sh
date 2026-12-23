#!/usr/bin/env bash
# Run a command on a display, D-Bus session, network and home folders of its
# own, for the suites that start the real app against the fake model:
#
#   private-session.sh npm run e2e:app
#   private-session.sh node scripts/drive/selftest.mjs
#   private-session.sh npm run drive -- peers-check
#
# For a Wayland desktop with no Xvfb, where the user's own Haruspex may be
# running: it holds 8765 and 8788, and shares the D-Bus session. Nothing
# outside answers from in there, so it can't reach a real model.
set -euo pipefail
[ $# -gt 0 ] || { sed -n '2,13p' "$0"; exit 2; }

if [ -z "${HX_PRIVATE_DIR:-}" ]; then
    HX_PRIVATE_DIR=$(mktemp -d)
    export HX_PRIVATE_DIR
    trap 'rm -rf "$HX_PRIVATE_DIR"' EXIT
    unshare --user --map-current-user --keep-caps --net "$0" "$@" && rc=0 || rc=$?
    exit "$rc"
fi

d=$HX_PRIVATE_DIR
if [ -z "${HX_PRIVATE_INNER:-}" ]; then
    ip link set lo up
    # An address that isn't loopback, for the checks that connect as another
    # computer would. It leads nowhere.
    ip addr add 10.99.0.1/32 dev lo
    ip route add default dev lo src 10.99.0.1
    mkdir -p "$d"/{run,config,data,cache,bin}
    chmod 700 "$d/run"
    export XDG_RUNTIME_DIR=$d/run XDG_CONFIG_HOME=$d/config XDG_DATA_HOME=$d/data XDG_CACHE_HOME=$d/cache
    # Playwright's browsers and the cargo tools stay where they are.
    export PLAYWRIGHT_BROWSERS_PATH=${PLAYWRIGHT_BROWSERS_PATH:-$HOME/.cache/ms-playwright}
    unset WAYLAND_DISPLAY DISPLAY XAUTHORITY DBUS_SESSION_BUS_ADDRESS
    # The driver starts "Xvfb :N …": an Xwayland window in the virtual KWin does.
    printf '#!/bin/sh\nexec Xwayland "$1" -nolisten tcp -geometry 1400x900\n' >"$d/bin/Xvfb"
    chmod +x "$d/bin/Xvfb"
    export PATH=$d/bin:$PATH HX_PRIVATE_INNER=1
    # KWin ends with the command, but not with its exit code: that goes in a file.
    printf '%s\0' "$0" "$@" >"$d/argv"
    printf '#!/usr/bin/env bash\nmapfile -d "" a <"$HX_PRIVATE_DIR/argv"\nexec "${a[@]}"\n' >"$d/bin/hx-inner"
    chmod +x "$d/bin/hx-inner"
    dbus-run-session -- kwin_wayland --virtual --width 1400 --height 900 --xwayland \
        --no-lockscreen --exit-with-session "$d/bin/hx-inner" 3>&2 2>"$d/kwin.log" || true
    [ -s "$d/rc" ] || { echo "the session never ran the command:"; tail -n 20 "$d/kwin.log"; exit 99; }
    exit "$(cat "$d/rc")"
fi

# Inside: an X display for the app itself, as xvfb-run gives it.
n=97
while [ -e /tmp/.X11-unix/X$n ]; do n=$((n + 1)); done
Xwayland :$n -nolisten tcp -geometry 1400x900 -ac 2>"$d/xwayland.log" &
x=$!
for _ in $(seq 50); do [ -S /tmp/.X11-unix/X$n ] && break; sleep 0.1; done
export DISPLAY=:$n GDK_BACKEND=x11
# The command's own errors go to the caller, not to KWin's log.
"$@" 2>&3 3>&- && rc=0 || rc=$?
echo "$rc" >"$d/rc"
kill "$x" 2>/dev/null || true
