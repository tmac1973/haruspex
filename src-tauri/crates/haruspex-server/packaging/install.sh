#!/usr/bin/env bash
# Install haruspex-server from an unpacked release tarball, or upgrade it.
#
#   tar -xzf haruspex-server-<version>-x86_64-unknown-linux-gnu.tar.gz
#   cd haruspex-server-<version>-x86_64-unknown-linux-gnu
#   sudo ./install.sh --pair laptop
#
# It installs the libraries the sidecars take from the system (apt on Debian
# and Ubuntu, dnf on Fedora and RHEL), copies the tarball to /opt, makes the
# haruspex user, the data and workspaces folders, the systemd unit and, where
# AppArmor needs one, a profile, then starts the service. An upgrade stops the
# service, swaps the files and starts it again; the data folder is untouched.
#
# The installed copy is kept beside the program, so these work later:
#
#   sudo /opt/haruspex-server/install.sh --pair phone
#   sudo /opt/haruspex-server/install.sh --add-user ann
#   sudo /opt/haruspex-server/install.sh --uninstall [--purge]
#
# For the container image instead, use install-container.sh, a release asset
# of its own. See docs/server.md ("Install from a release").
set -euo pipefail

prefix=/opt/haruspex-server
workspaces=/srv/haruspex
data_dir=/var/lib/haruspex-server
config_dir=/etc/haruspex-server
unit=/etc/systemd/system/haruspex-server.service
apparmor=/etc/apparmor.d/haruspex-server
user=haruspex

deps=1
start=1
bind_all=0
pair=""
add_user=""
uninstall=0
purge=0

usage() {
    cat <<'EOF'
usage: sudo ./install.sh [options]

  --prefix DIR       where the program goes (default: /opt/haruspex-server)
  --workspaces DIR   where users' folders go (default: /srv/haruspex)
  --pair NAME        pair a browser as the administrator before starting:
                     prints a link to open, then waits for Ctrl-C
  --add-user NAME    add a user who signs in with a name and password (the
                     first is the administrator); asks for the password
  --bind-all         listen on every network, not just this computer (sets
                     bind-all in /etc/haruspex-server/config.toml)
  --no-deps          don't install the system libraries
  --no-start         don't enable or start the service
  --uninstall        stop and remove the service and the program; keeps the
                     data, the workspaces and the config file
  --purge            with --uninstall: remove the data folder, the config
                     file and the haruspex user too (not the workspaces)
  -h, --help         show this

To run the container image instead, use install-container.sh from the same
release; it needs nothing from this tarball.
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
    --prefix) prefix="${2:?--prefix needs a folder}"; shift 2 ;;
    --workspaces) workspaces="${2:?--workspaces needs a folder}"; shift 2 ;;
    --pair) pair="${2:?--pair needs a name}"; shift 2 ;;
    --add-user) add_user="${2:?--add-user needs a name}"; shift 2 ;;
    --bind-all) bind_all=1; shift ;;
    --no-deps) deps=0; shift ;;
    --no-start) start=0; shift ;;
    --uninstall) uninstall=1; shift ;;
    --purge) purge=1; shift ;;
    -h | --help) usage; exit 0 ;;
    *) echo "unknown option $1" >&2; usage >&2; exit 2 ;;
    esac
done

bold="" yellow="" red="" plain=""
if [ -t 2 ]; then
    bold=$'\033[1m' yellow=$'\033[1;33m' red=$'\033[1;31m' plain=$'\033[0m'
fi
say() { printf '%s==>%s %s\n' "$bold" "$plain" "$*"; }
warn() { printf '%swarning:%s %s\n' "$yellow" "$plain" "$*" >&2; }
die() { printf '%serror:%s %s\n' "$red" "$plain" "$*" >&2; exit 1; }

[ "$(id -u)" = 0 ] || die "run it as root: sudo $0 $*"
[ "$(uname -s)" = Linux ] || die "haruspex-server runs on Linux only"
[ "$(uname -m)" = x86_64 ] || die "this tarball is for x86_64, not $(uname -m)"
command -v systemctl >/dev/null || die "it needs systemd"
case "$prefix" in /*) ;; *) die "--prefix has to be an absolute path" ;; esac
case "$workspaces" in /*) ;; *) die "--workspaces has to be an absolute path" ;; esac
prefix="${prefix%/}"
[ "$purge" = 0 ] || [ "$uninstall" = 1 ] || die "--purge goes with --uninstall"

src="$(cd "$(dirname "$0")" && pwd)"
service_active() { systemctl is-active --quiet haruspex-server 2>/dev/null; }

# ---- uninstall -------------------------------------------------------------

if [ "$uninstall" = 1 ]; then
    if [ -f "$unit" ]; then
        say "Stopping the service"
        systemctl disable --now haruspex-server 2>/dev/null || true
        rm -f "$unit"
        systemctl daemon-reload
    fi
    if [ -f "$apparmor" ]; then
        command -v apparmor_parser >/dev/null && apparmor_parser -R "$apparmor" 2>/dev/null || true
        rm -f "$apparmor"
    fi
    if [ -x "$prefix/haruspex-server" ]; then
        say "Removing $prefix"
        rm -rf "$prefix"
    fi
    if [ "$purge" = 1 ]; then
        say "Removing $data_dir, $config_dir and the $user user"
        rm -rf "$data_dir" "$config_dir"
        if id "$user" >/dev/null 2>&1; then
            userdel "$user" 2>/dev/null || warn "couldn't remove the $user user"
        fi
        getent group "$user" >/dev/null && groupdel "$user" 2>/dev/null || true
        echo "$workspaces is left as it was."
    else
        echo "Kept $data_dir, $workspaces and $config_dir. --purge removes the first and last."
    fi
    exit 0
fi

[ -x "$src/haruspex-server" ] && [ -f "$src/haruspex-server.service" ] ||
    die "run it from the unpacked tarball: $src has no haruspex-server"

# ---- system libraries ------------------------------------------------------

os_id="" os_like="" os_name="this system"
if [ -r /etc/os-release ]; then
    # shellcheck disable=SC1091
    . /etc/os-release
    os_id="${ID:-}"
    os_like="${ID_LIKE:-}"
    os_name="${PRETTY_NAME:-$os_id}"
fi

family=""
for id in $os_id $os_like; do
    case "$id" in
    debian | ubuntu) family=apt; break ;;
    fedora | rhel | centos) family=dnf; break ;;
    esac
done

# A glibc that's too old shows here, before anything is installed. The
# program itself needs only libc and libstdc++, which every system has.
if ! out="$("$src/haruspex-server" --help 2>&1 >/dev/null)"; then
    if grep -q GLIBC <<<"$out"; then
        die "$os_name's glibc ($(ldd --version 2>/dev/null | head -1 | awk '{print $NF}')) is too old for this build:
$out
It needs Ubuntu 24.04, Debian 13, Fedora 41 or newer."
    fi
    die "haruspex-server won't run here:
$out"
fi

# The Vulkan loader and Mesa's drivers for llama-server, whisper-server and
# sd-server on an AMD or Intel GPU; OpenMP for llama.cpp and whisper.cpp;
# Opus and the sound libraries for koko and ffmpeg; fontconfig and FreeType
# for melt's Qt; git for Code sessions. Keep in step with the Dockerfile.
install_deps() {
    case "$family" in
    apt)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq
        # libasound2 was renamed for the 64-bit time_t move (Ubuntu 24.04,
        # Debian 13).
        local asound=libasound2t64
        apt-cache show libasound2t64 >/dev/null 2>&1 || asound=libasound2
        apt-get install -y -qq -o Dpkg::Use-Pty=0 --no-install-recommends \
            ca-certificates git openssh-client libvulkan1 mesa-vulkan-drivers \
            libgomp1 libopus0 "$asound" libpulse0 libfontconfig1 libfreetype6 \
            passwd systemd
        ;;
    dnf)
        dnf install -y -q --setopt=install_weak_deps=False \
            ca-certificates git-core openssh-clients vulkan-loader mesa-vulkan-drivers \
            libgomp opus alsa-lib pulseaudio-libs fontconfig freetype \
            shadow-utils systemd
        ;;
    esac
}

if [ "$deps" = 1 ]; then
    if [ -n "$family" ]; then
        say "Installing system libraries on $os_name"
        install_deps
    else
        warn "$os_name isn't Debian, Ubuntu or Fedora: install these yourself (names vary):"
        echo "  Vulkan loader and Mesa Vulkan drivers, libgomp, Opus, ALSA, PulseAudio client," >&2
        echo "  fontconfig, FreeType, git, ca-certificates" >&2
    fi
fi

# ---- the user and folders --------------------------------------------------

# The unit's SupplementaryGroups= fails the start when a group is missing,
# as it can be on a machine with no GPU drivers.
for group in render video; do
    getent group "$group" >/dev/null || groupadd --system "$group"
done

nologin=/usr/sbin/nologin
[ -x "$nologin" ] || nologin=/sbin/nologin
if ! id "$user" >/dev/null 2>&1; then
    say "Making the $user user"
    getent group "$user" >/dev/null || groupadd --system "$user"
    useradd --system --gid "$user" --home-dir "$data_dir" --no-create-home \
        --shell "$nologin" "$user"
fi
install -d -o "$user" -g "$user" "$data_dir"
install -d -o "$user" -g "$user" "$workspaces"

# ---- the program -----------------------------------------------------------

upgrade=0
[ -x "$prefix/haruspex-server" ] && upgrade=1
was_active=0
if service_active; then
    was_active=1
fi

if [ "$src" != "$prefix" ]; then
    if [ "$was_active" = 1 ]; then
        say "Stopping the service"
        systemctl stop haruspex-server
    fi
    if [ "$upgrade" = 1 ]; then
        say "Upgrading $prefix"
    else
        say "Copying to $prefix"
    fi
    # Copy beside it, then swap, so a failed copy leaves the old one whole.
    rm -rf "$prefix.new" "$prefix.old"
    mkdir -p "$(dirname "$prefix")"
    cp -R --no-preserve=ownership "$src" "$prefix.new"
    chown -R root:root "$prefix.new"
    chmod -R u+rwX,go+rX,go-w "$prefix.new"
    [ -d "$prefix" ] && mv "$prefix" "$prefix.old"
    mv "$prefix.new" "$prefix"
    rm -rf "$prefix.old"
fi
# Files from a home folder or /tmp keep their SELinux label through cp, and
# systemd won't run a program labelled as a user's file.
if command -v restorecon >/dev/null 2>&1; then
    restorecon -R "$prefix" 2>/dev/null || true
fi

# ---- systemd, AppArmor and the config file ---------------------------------

say "Installing the systemd unit"
sed -e "s|/opt/haruspex-server|$prefix|g" \
    -e "s|^Environment=HARUSPEX_DATA_DIR=.*|Environment=HARUSPEX_DATA_DIR=$data_dir|" \
    "$prefix/haruspex-server.service" >"$unit"
systemctl daemon-reload

# Ubuntu 23.10 and later refuse an unconfined program's user namespaces,
# which run_python and run_command's sandbox needs. The profile needs
# AppArmor 4 (its abi/4.0), which Debian 12 and older don't have; there the
# namespaces aren't restricted anyway.
if grep -qs Y /sys/module/apparmor/parameters/enabled && [ -e /etc/apparmor.d/abi/4.0 ] &&
    command -v apparmor_parser >/dev/null; then
    say "Loading the AppArmor profile"
    sed "s|/opt/haruspex-server/haruspex-server|$prefix/haruspex-server|" \
        "$prefix/apparmor-haruspex-server" >"$apparmor"
    apparmor_parser -r "$apparmor" || warn "AppArmor refused $apparmor: run_python and run_command may run unsandboxed"
fi

if [ "$workspaces" != /srv/haruspex ] || [ "$bind_all" = 1 ]; then
    config="$config_dir/config.toml"
    install -d -m 755 "$config_dir"
    [ -f "$config" ] || : >"$config"
    set_key() {
        if grep -Eq "^[[:space:]]*$1[[:space:]]*=" "$config"; then
            grep -Eq "^[[:space:]]*$1[[:space:]]*=[[:space:]]*$2[[:space:]]*$" "$config" ||
                warn "$config already sets $1: left as it is"
        else
            echo "$1 = $2" >>"$config"
        fi
    }
    [ "$workspaces" = /srv/haruspex ] || set_key workspaces "\"$workspaces\""
    [ "$bind_all" = 0 ] || set_key bind-all true
fi

# ---- pair or add a user, then start ----------------------------------------

# Run the program as the service's user, on this terminal. Both need the
# service stopped: pairing serves on its port, and add-user writes the
# database.
as_service() {
    if service_active; then
        systemctl stop haruspex-server
        was_active=1
    fi
    runuser -u "$user" -- env HOME="$data_dir" HARUSPEX_DATA_DIR="$data_dir" \
        "$prefix/haruspex-server" "$@"
}

if [ -n "$add_user" ]; then
    say "Adding the user \"$add_user\""
    # The server makes the first user an admin; later ones are promoted in
    # Settings → Users.
    as_service add-user "$add_user" || die "add-user failed"
fi

if [ -n "$pair" ]; then
    say "Pairing \"$pair\": open the link below, then press Ctrl-C"
    # Ctrl-C stops the server; with a trap, bash carries on to start the
    # service instead of exiting with it.
    trap ':' INT
    as_service --pair "$pair" --admin || true
    trap - INT
fi

if [ "$start" = 1 ]; then
    say "Starting the service"
    systemctl enable --quiet haruspex-server
    systemctl restart haruspex-server
    sleep 2
    service_active || warn "the service didn't stay up: journalctl -u haruspex-server"
elif [ "$was_active" = 1 ]; then
    warn "the service was running and is stopped now (--no-start)"
fi

echo
if [ "$src" = "$prefix" ]; then
    :
elif [ "$upgrade" = 1 ]; then
    echo "haruspex-server is upgraded in $prefix."
else
    echo "haruspex-server is installed in $prefix."
fi
echo "Data: $data_dir  Workspaces: $workspaces  Logs: journalctl -u haruspex-server"
if [ "$upgrade" = 0 ] && [ -z "$pair" ] && [ -z "$add_user" ]; then
    echo
    echo "Next, pair your first browser as the administrator:"
    echo "  sudo $prefix/install.sh --pair laptop"
    echo "or, for a server several people sign in to, add yourself as its first user:"
    echo "  sudo $prefix/install.sh --add-user NAME"
fi
if [ "$bind_all" = 0 ] && ! grep -Eqs '^[[:space:]]*bind-all[[:space:]]*=[[:space:]]*true' "$config_dir/config.toml"; then
    echo
    echo "It listens on this computer only. To reach it from others:"
    echo "  sudo $prefix/install.sh --bind-all"
fi
