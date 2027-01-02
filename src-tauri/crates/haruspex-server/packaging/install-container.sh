#!/usr/bin/env bash
# Set up haruspex-server's container image with Docker Compose or Podman
# Compose, or upgrade one this script set up before.
#
#   curl -fsSLO https://github.com/tmac1973/haruspex/releases/latest/download/install-container.sh
#   bash install-container.sh
#
# It asks a few questions (or takes them as options), then writes compose.yaml
# and .env into a folder of their own, makes the data and workspaces folders
# and gives them to the container's user, loads the AppArmor profile where the
# host needs one, pulls the image, pairs a browser or adds the first user, and
# starts the server. Run it again in the same folder to upgrade: it keeps the
# answers in .env.
#
# Run it as yourself. It uses sudo only to hand the folders to uid 10001 and
# to load the AppArmor profile; rootless Podman needs neither.
#
# See docs/server.md ("Install the container with a script").
set -euo pipefail

dir=""
engine=""
hostname_=""
data=""
work=""
port=""
tag=""
gpu=""
app_toolchest=""
pair=""
add_user=""
assume_yes=0
start=1
files_only=0

usage() {
    cat <<'EOF'
usage: bash install-container.sh [options]

  --dir DIR          where compose.yaml and .env go (default: ./haruspex-server)
  --engine NAME      docker or podman (default: whichever is installed)
  --hostname NAME    the name the certificate covers (default: this computer's)
  --data DIR         the data folder: database, models, settings (default: DIR/data)
  --work DIR         users' own folders, for Code and files (default: DIR/work)
  --port N           the port on this computer (default: 8788)
  --tag TAG          the image tag: latest, a version, or a minor such as 0.3
  --gpu KIND         dri (AMD, Intel), nvidia or none. Use none when the model
                     runs on an inference server of your own (default: asks)
  --app-toolchest A  the address of an App Toolchest on this same computer, such
                     as https://myserver.lan:8443, or none (default: asks when
                     it finds one here)
  --pair NAME        pair a browser as the administrator before starting
  --add-user NAME    add a user who signs in with a password instead
  --yes              ask nothing; take the options and the defaults
  --no-start         write the files and folders, but don't pull or start
  --files-only       write compose.yaml and .env only (for a look, or tests)
  -h, --help         show this
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
    --dir) dir="${2:?--dir needs a folder}"; shift 2 ;;
    --engine) engine="${2:?--engine needs docker or podman}"; shift 2 ;;
    --hostname) hostname_="${2:?--hostname needs a name}"; shift 2 ;;
    --data) data="${2:?--data needs a folder}"; shift 2 ;;
    --work) work="${2:?--work needs a folder}"; shift 2 ;;
    --port) port="${2:?--port needs a number}"; shift 2 ;;
    --tag) tag="${2:?--tag needs a tag}"; shift 2 ;;
    --gpu) gpu="${2:?--gpu needs dri, nvidia or none}"; shift 2 ;;
    --app-toolchest) app_toolchest="${2:?--app-toolchest needs an address, or none}"; shift 2 ;;
    --pair) pair="${2:?--pair needs a name}"; shift 2 ;;
    --add-user) add_user="${2:?--add-user needs a name}"; shift 2 ;;
    --yes) assume_yes=1; shift ;;
    --no-start) start=0; shift ;;
    --files-only) files_only=1; start=0; shift ;;
    -h | --help) usage; exit 0 ;;
    *) echo "unknown option $1" >&2; usage >&2; exit 2 ;;
    esac
done

bold="" yellow="" red="" plain=""
if [ -t 2 ]; then
    bold=$'\033[1m' yellow=$'\033[1;33m' red=$'\033[1;31m' plain=$'\033[0m'
fi
say() { printf '%s==>%s %s\n' "$bold" "$plain" "$*" >&2; }
warn() { printf '%swarning:%s %s\n' "$yellow" "$plain" "$*" >&2; }
die() { printf '%serror:%s %s\n' "$red" "$plain" "$*" >&2; exit 1; }

# Questions read the terminal, so `curl … | bash` can still ask them.
interactive=0
if [ "$assume_yes" = 0 ] && { : </dev/tty; } 2>/dev/null; then interactive=1; fi

# ask VAR "question" default: sets VAR to the answer, or the default.
ask() {
    local answer=""
    if [ "$interactive" = 1 ]; then
        printf '%s [%s]: ' "$2" "$3" >/dev/tty
        IFS= read -r answer </dev/tty || true
    fi
    printf -v "$1" '%s' "${answer:-$3}"
}
# yes "question" default(y|n): true for yes.
yes_to() {
    local answer=""
    ask answer "$1 (y/n)" "$2"
    case "$answer" in [yY]*) return 0 ;; *) return 1 ;; esac
}

[ "$pair" = "" ] || [ "$add_user" = "" ] || die "--pair and --add-user don't go together"
[ "$files_only" = 1 ] || [ "$(uname -s)" = Linux ] || die "this sets up the server on Linux only"
case "$gpu" in "" | dri | nvidia | none) ;; *) die "--gpu is dri, nvidia or none" ;; esac
case "$engine" in "" | docker | podman) ;; *) die "--engine is docker or podman" ;; esac

as_root() { if [ "$(id -u)" = 0 ]; then "$@"; else sudo "$@"; fi; }

# ---- the folder, and answers from last time --------------------------------

[ -n "$dir" ] || ask dir "Folder for compose.yaml and .env" "$PWD/haruspex-server"
mkdir -p "$dir"
dir="$(cd "$dir" && pwd)"

# A .env from an earlier run gives the defaults, so a rerun is an upgrade.
env_get() { [ -f "$dir/.env" ] && sed -n "s/^$1=//p" "$dir/.env" | tail -n 1 || true; }
upgrade=0
[ -f "$dir/.env" ] && upgrade=1

# ---- the engine ------------------------------------------------------------

rootless=0
compose=()
if [ "$files_only" = 0 ] || [ -z "$engine" ]; then
    if [ -z "$engine" ]; then
        engine="$(env_get HARUSPEX_ENGINE)"
    fi
    if [ -z "$engine" ]; then
        if command -v podman >/dev/null; then
            engine=podman
        elif command -v docker >/dev/null; then
            # Fedora's podman-docker puts a `docker` that is Podman.
            if docker --version 2>/dev/null | grep -qi podman; then engine=podman; else engine=docker; fi
        else
            die "install Docker (with its compose plugin) or Podman (with podman-compose) first"
        fi
    fi
fi
if [ "$files_only" = 0 ]; then
    if [ "$engine" = podman ]; then
        command -v podman >/dev/null || die "podman isn't installed"
        if command -v podman-compose >/dev/null; then
            compose=(podman-compose)
        elif podman compose version >/dev/null 2>&1; then
            compose=(podman compose)
        else
            die "install podman-compose (or docker-compose, for \`podman compose\`)"
        fi
        [ "$(podman info --format '{{.Host.Security.Rootless}}' 2>/dev/null)" = true ] && rootless=1
    else
        command -v docker >/dev/null || die "docker isn't installed"
        if docker compose version >/dev/null 2>&1; then
            compose=(docker compose)
        elif command -v docker-compose >/dev/null; then
            compose=(docker-compose)
        else
            die "install Docker's compose plugin (docker-compose-plugin, or docker-compose-v2 on Ubuntu)"
        fi
        if docker info --format '{{.SecurityOptions}}' 2>/dev/null | grep -q rootless; then
            warn "rootless Docker maps uid 10001 to another uid on this computer;" \
                "give the data folders to that uid yourself"
            rootless=1
        fi
    fi
    say "Using ${compose[*]}"
fi

# ---- the questions ---------------------------------------------------------

[ -n "$hostname_" ] || hostname_="$(env_get HARUSPEX_HOSTNAME)"
[ -n "$hostname_" ] || ask hostname_ "This computer's name, for the certificate" "$(hostname)"
[ -n "$port" ] || port="$(env_get HARUSPEX_PORT)"
[ -n "$port" ] || ask port "Port" 8788
[ -n "$tag" ] || tag="$(env_get HARUSPEX_TAG)"
[ -n "$tag" ] || tag=latest
[ -n "$data" ] || data="$(env_get HARUSPEX_DATA)"
[ -n "$data" ] || ask data "Data folder (database, models, settings)" "$dir/data"
[ -n "$work" ] || work="$(env_get HARUSPEX_WORK)"
[ -n "$work" ] || ask work "Workspaces folder (users' own folders)" "$dir/work"
case "$port" in *[!0-9]* | "") die "the port has to be a number" ;; esac

[ -n "$gpu" ] || gpu="$(env_get HARUSPEX_GPU)"
if [ -z "$gpu" ]; then
    if [ -e /dev/nvidia0 ]; then found=nvidia
    elif [ -d /dev/dri ]; then found=dri
    else found=none; fi
    if [ "$found" = none ]; then
        say "No GPU found: the model runs on the CPU, slowly, unless you use your own inference server"
        gpu=none
    elif yes_to "Run the model on this computer's GPU? Say no to use your own inference server" y; then
        gpu=$found
    else
        gpu=none
    fi
fi

# An App Toolchest on this computer is known by this computer's name, which
# means the container itself inside it: compose.yaml points it at the host.
toolchest_here() {
    # Where it is by its own account. Its certificate is looked at later, by a
    # person, in Haruspex; this only suggests an answer.
    command -v curl >/dev/null || return 0
    curl -ksL --max-time 3 http://localhost:8080/api/info 2>/dev/null |
        grep '"name" *: *"app-toolchest"' |
        sed -n 's|.*"mcp_url" *: *"\([^"]*\)/mcp".*|\1|p' || true
}
[ -n "$app_toolchest" ] || app_toolchest="$(env_get HARUSPEX_APP_TOOLCHEST)"
if [ -z "$app_toolchest" ] && [ "$files_only" = 0 ]; then
    found="$(toolchest_here)"
    case "$found" in
    "") ;;
    *://localhost* | *://127.*)
        warn "App Toolchest runs on this computer for itself only. To deploy to it from the" \
            "container, set up its network mode first, then run this again:" \
            "https://tmac1973.github.io/app-toolchest/network"
        ;;
    *) ask app_toolchest "App Toolchest on this computer (its address, or none)" "$found" ;;
    esac
fi
[ -n "$app_toolchest" ] || app_toolchest=none
toolchest_host=""
if [ "$app_toolchest" != none ]; then
    case "$app_toolchest" in *://*) ;; *) app_toolchest="https://$app_toolchest" ;; esac
    toolchest_host="${app_toolchest#*://}"
    toolchest_host="${toolchest_host%%/*}"
    app_toolchest="${app_toolchest%%://*}://$toolchest_host"
    toolchest_host="${toolchest_host%%:*}"
    case "$toolchest_host" in
    "" | *[!A-Za-z0-9.-]*) die "--app-toolchest needs an address such as https://myserver.lan:8443" ;;
    localhost | 127.*) die "localhost is the container itself in there; give App Toolchest's own name" ;;
    esac
fi
# Where the container finds the host: rewritten below when it doesn't.
gateway=host-gateway

# An App Toolchest with a port for each app may be known by an IP address, and
# a host entry means nothing for one. Elsewhere on the network that works by
# itself. This computer's own address doesn't under rootless Podman, which gives
# the container that very address: there it gets another.
#
# With a name for each app, the apps' names come from a DNS wildcard that leads
# to this computer's own address too, and a host entry can't be a wildcard.
on_this_computer() { ip -4 -o addr show 2>/dev/null | grep -F " inet $1/" >/dev/null; }
pasta=""
[ -z "$toolchest_host" ] || [ "$engine" != podman ] || pasta="$(podman info --format '{{.Host.Pasta.Executable}}' 2>/dev/null || true)"
use_own_network() {
    # IPv4 only, as the server is: pasta would take this computer's IPv6
    # connections to the port too, and https://localhost would fail.
    own_network="pasta:-4,-a,10.0.2.100,-n,24,-g,10.0.2.2"
    # Podman's stand-in for the host's address leads nowhere from an address
    # like this. Without it, host-gateway and host.containers.internal are the
    # host's real one. An older pasta has neither the stand-in nor the option.
    if [ -n "$pasta" ] && "$pasta" --help 2>&1 | grep -e --map-guest-addr >/dev/null; then
        own_network="$own_network,--map-guest-addr,none"
    fi
}
toolchest_name="$toolchest_host" own_network="" app_name=""
case "$toolchest_host" in
*[!0-9.]*)
    # Any name will do for the wildcard. An App Toolchest with a port for each
    # app has none, and one on another computer leads there.
    app_name="haruspex-check-preview.$toolchest_host"
    address="$(timeout 5 getent ahostsv4 "$app_name" 2>/dev/null | awk 'NR == 1 { print $1 }' || true)"
    case "$address" in
    "" | 127.*) app_name="" ;;
    *) on_this_computer "$address" || app_name="" ;;
    esac
    if [ -n "$app_name" ] && [ -n "$pasta" ] && [ "$(id -u)" != 0 ]; then
        use_own_network
    fi
    ;;
?*)
    toolchest_name=""
    if [ "$engine" = podman ] && [ "$(id -u)" != 0 ] && on_this_computer "$toolchest_host"; then
        use_own_network
    fi
    ;;
esac

# The groups that own the GPU's device files, as this computer numbers them.
render_gid="" video_gid=""
if [ "$gpu" = dri ]; then
    for f in /dev/dri/renderD*; do [ -e "$f" ] && render_gid="$(stat -c %g "$f")" && break; done
    for f in /dev/dri/card*; do [ -e "$f" ] && video_gid="$(stat -c %g "$f")" && break; done
    if [ "$files_only" = 0 ] && [ "$rootless" = 0 ] && [ -z "$render_gid$video_gid" ]; then
        die "/dev/dri has no GPU devices; use --gpu none"
    fi
    render_gid="${render_gid:-$video_gid}"
    video_gid="${video_gid:-$render_gid}"
fi

# On an AppArmor host the container needs our profile (see docs/server.md).
apparmor=0
if [ "$(cat /sys/module/apparmor/parameters/enabled 2>/dev/null)" = Y ]; then apparmor=1; fi
# On an SELinux host a bind-mounted folder needs relabelling (:z), and the
# sandbox a type that may mount.
selinux=0
if [ "$(cat /sys/fs/selinux/enforce 2>/dev/null)" = 1 ]; then selinux=1; fi

# ---- compose.yaml ----------------------------------------------------------

# The same file as packaging/compose.yaml for Docker with an AMD or Intel GPU,
# trimmed to this host; scripts/install-container.test.mjs holds them together.
write_compose() {
    local z=""
    [ "$selinux" = 1 ] && z=":z"
    cat <<EOF
# haruspex-server, written by install-container.sh. Run it again to upgrade.
# See docs/server.md ("Run it with Compose").

services:
  haruspex:
    image: ghcr.io/tmac1973/haruspex-server:\${HARUSPEX_TAG:-latest}
    container_name: haruspex
    restart: unless-stopped
    # The certificate covers this name.
    hostname: \${HARUSPEX_HOSTNAME:?set HARUSPEX_HOSTNAME in .env to this computer's name}
EOF
    if [ -n "$toolchest_name" ]; then
        cat <<EOF
    # App Toolchest, which runs on the host.
    extra_hosts:
      - '$toolchest_name:$gateway'
EOF
    fi
    if [ -n "$own_network" ]; then
        cat <<EOF
    # An address of its own, so that the host's leads to App Toolchest and its apps.
    network_mode: '$own_network'
EOF
    fi
    cat <<EOF
    ports:
      - '\${HARUSPEX_PORT:-8788}:8788'
    volumes:
      # The data folder: database, settings, models, caches, certificate.
      - \${HARUSPEX_DATA:-./data}:/var/lib/haruspex-server$z
      # Each user's own folder, where Code sessions and the file tools work.
      - \${HARUSPEX_WORK:-./work}:/srv/haruspex$z
EOF
    case "$gpu" in
    dri)
        cat <<'EOF'
    devices:
      - /dev/dri:/dev/dri
    group_add:
EOF
        if [ "$engine" = podman ] && [ "$rootless" = 1 ]; then
            echo "      - keep-groups"
        else
            cat <<'EOF'
      - '${RENDER_GID:?set RENDER_GID in .env (getent group render)}'
      - '${VIDEO_GID:?set VIDEO_GID in .env (getent group video)}'
EOF
        fi
        ;;
    nvidia)
        if [ "$engine" = podman ]; then
            cat <<'EOF'
    devices:
      - nvidia.com/gpu=all
EOF
        else
            cat <<'EOF'
    deploy:
      resources:
        reservations:
          devices:
            - driver: nvidia
              count: all
              capabilities: [gpu]
EOF
        fi
        cat <<'EOF'
    environment:
      NVIDIA_DRIVER_CAPABILITIES: graphics,compute,utility
EOF
        ;;
    esac
    echo "    # The sandbox for run_python and run_command."
    echo "    security_opt:"
    if [ "$engine" = podman ]; then
        echo "      - unmask=ALL"
    else
        echo "      - seccomp=unconfined"
        echo "      - systempaths=unconfined"
    fi
    [ "$apparmor" = 1 ] && echo "      - apparmor=haruspex-container"
    # SELinux keeps ordinary containers from mounting anything themselves.
    [ "$selinux" = 1 ] && echo "      - label=type:container_engine_t"
    cat <<'EOF'
    # Settings → Shell → Memory limit does nothing in a container.
    # mem_limit: 32g
    # Arguments for haruspex-server, such as --trusted-proxy.
    # command: ['--trusted-proxy', '10.0.0.1']
EOF
}

write_env() {
    cat <<EOF
# Written by install-container.sh; it reads these back when run again.
HARUSPEX_ENGINE=$engine
HARUSPEX_HOSTNAME=$hostname_
HARUSPEX_PORT=$port
HARUSPEX_TAG=$tag
HARUSPEX_DATA=$data
HARUSPEX_WORK=$work
HARUSPEX_GPU=$gpu
HARUSPEX_APP_TOOLCHEST=$app_toolchest
EOF
    if [ "$gpu" = dri ]; then
        echo "RENDER_GID=$render_gid"
        echo "VIDEO_GID=$video_gid"
    fi
}

if [ "$upgrade" = 1 ] && [ -f "$dir/compose.yaml" ] && ! grep -q 'written by install-container.sh' "$dir/compose.yaml"; then
    cp "$dir/compose.yaml" "$dir/compose.yaml.bak"
    warn "kept your own compose.yaml as compose.yaml.bak"
fi
write_compose >"$dir/compose.yaml"
write_env >"$dir/.env"
say "Wrote $dir/compose.yaml and $dir/.env"
[ "$files_only" = 0 ] || exit 0

# ---- the folders -----------------------------------------------------------

case "$data" in /*) ;; *) data="$dir/${data#./}" ;; esac
case "$work" in /*) ;; *) work="$dir/${work#./}" ;; esac
mkdir -p "$data" "$work" 2>/dev/null || as_root mkdir -p "$data" "$work"
if [ "$engine" = podman ] && [ "$rootless" = 1 ]; then
    # Inside rootless Podman's user namespace, so uid 10001 is the container's.
    podman unshare chown -R 10001:10001 "$data" "$work"
elif [ "$rootless" = 0 ]; then
    if [ "$(stat -c %u "$data")" != 10001 ] || [ "$(stat -c %u "$work")" != 10001 ]; then
        say "Giving $data and $work to uid 10001, the container's user (sudo)"
        as_root chown -R 10001:10001 "$data" "$work"
    fi
fi

# ---- AppArmor --------------------------------------------------------------

if [ "$apparmor" = 1 ] && [ ! -f /etc/apparmor.d/haruspex-container ]; then
    say "Loading the haruspex-container AppArmor profile (sudo)"
    # The same as packaging/apparmor-haruspex-container.
    as_root tee /etc/apparmor.d/haruspex-container >/dev/null <<'EOF'
# haruspex-server's container: lets the sandbox for run_python and
# run_command make its namespaces and mounts. See docs/server.md.

abi <abi/4.0>,
include <tunables/global>

profile haruspex-container flags=(unconfined) {
  userns,

  include if exists <local/haruspex-container>
}
EOF
    as_root apparmor_parser -r /etc/apparmor.d/haruspex-container
fi

[ "$start" = 1 ] || { say "Start it with: cd $dir && ${compose[*]} up -d"; exit 0; }

# ---- pull, pair, start -----------------------------------------------------

cd "$dir"
say "Pulling the image"
"${compose[@]}" pull
if [ "$upgrade" = 1 ]; then
    "${compose[@]}" down >/dev/null 2>&1 || true
fi

if [ -z "$pair$add_user" ] && [ "$upgrade" = 0 ] && [ "$interactive" = 1 ]; then
    if yes_to "Will several people sign in with names and passwords?" n; then
        ask add_user "The first user's name (the administrator)" admin
    else
        ask pair "A name for the browser you'll pair as the administrator" browser
    fi
fi

run_once() {
    # Ctrl-C ends the command in the container, not this script.
    trap ':' INT
    "${compose[@]}" run --rm "$@" || true
    trap - INT
}
if [ -n "$pair" ]; then
    say "Pairing $pair: open the link it prints, then press Ctrl-C"
    # The server inside only knows its own port.
    [ "$port" = 8788 ] || say "The link says :8788; open it with :$port instead"
    run_once --service-ports haruspex --pair "$pair" --admin
elif [ -n "$add_user" ]; then
    say "Adding $add_user"
    if [ "$upgrade" = 1 ]; then
        run_once haruspex add-user "$add_user"
    else
        run_once haruspex add-user "$add_user" --admin
    fi
fi

say "Starting the server"
"${compose[@]}" up -d

# Whether something answers at App Toolchest's port under a name, its own or an
# app's, from inside the container, which has no curl. Who it is gets looked at
# in Settings.
reaches() {
    local i port="${app_toolchest##*:}"
    case "$port" in
    //*) case "$app_toolchest" in https:*) port=443 ;; *) port=80 ;; esac ;;
    esac
    for i in 1 2 3 4 5; do
        "$engine" exec haruspex timeout 3 bash -c ': <>"/dev/tcp/$1/$2"' _ "$1" "$port" 2>/dev/null && return 0
        [ "$i" = 5 ] || sleep 1
    done
    return 1
}
if [ -n "$toolchest_host" ]; then
    if ! reaches "$toolchest_host" && [ "$engine" = podman ]; then
        # Podman's own name for the host has the address that works there.
        address="$(podman exec haruspex getent ahostsv4 host.containers.internal 2>/dev/null |
            awk 'NR == 1 { print $1 }' || true)"
        if [ -n "$address" ]; then
            gateway="$address"
            write_compose >"$dir/compose.yaml"
            "${compose[@]}" down >/dev/null 2>&1 || true
            "${compose[@]}" up -d
        fi
    fi
    if reaches "$toolchest_host"; then
        say "The container reaches App Toolchest. Connect it in Settings → Code → App Toolchest: $app_toolchest"
        if [ -n "$app_name" ] && ! reaches "$app_name"; then
            warn "but it can't reach the apps' own names, such as $app_name, so agents can't open" \
                "their previews; see docs/server.md (\"App Toolchest on the same computer\")."
        fi
    else
        warn "the container can't reach App Toolchest at $app_toolchest. Check that it runs and that" \
            "this computer's firewall lets containers in; see docs/server.md" \
            "(\"App Toolchest on the same computer\")."
        case "$toolchest_host" in
        *.local) warn "A container can't look up .local names on other computers: if App Toolchest" \
            "runs on another one, use its IP address or a name your router knows." ;;
        esac
    fi
fi
# Commands and the git of people who aren't admins run in the sandbox.
if ! why="$("$engine" exec haruspex /opt/haruspex-server/haruspex-server \
    --haruspex-command-sandbox -- true 2>&1)"; then
    warn "the sandbox doesn't work in the container, so commands and other people's projects won't:" \
        "$why. See docs/server.md (\"The sandbox\")."
fi

# Docker restarts containers after a reboot by itself. Podman has a unit for it.
if [ "$engine" = podman ] && command -v systemctl >/dev/null; then
    if [ "$rootless" = 1 ]; then
        systemctl --user is-enabled --quiet podman-restart.service 2>/dev/null &&
            [ "$(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null)" = yes ] ||
            warn "the server won't start again after a reboot until you run:" \
                "systemctl --user enable podman-restart.service && sudo loginctl enable-linger $(id -un)"
    else
        systemctl is-enabled --quiet podman-restart.service 2>/dev/null ||
            warn "the server won't start again after a reboot until you run:" \
                "sudo systemctl enable podman-restart.service"
    fi
fi
say "Haruspex is at https://$hostname_:$port"
if [ -z "$pair$add_user" ] && [ "$upgrade" = 0 ]; then
    echo "Nothing is paired yet. Run this again with --pair NAME or --add-user NAME."
fi
echo "Logs: cd $dir && ${compose[*]} logs -f"
echo "Upgrade: run this script again with --dir $dir"
