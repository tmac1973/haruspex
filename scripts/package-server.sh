#!/usr/bin/env bash
# Pack haruspex-server into a tarball for a Linux release:
#
#   haruspex-server-<version>-<triple>/
#     haruspex-server            the program
#     haruspex-<tool>            each bundled sidecar, the target triple dropped
#     binaries/                  their libraries, espeak data and npm
#     resources/                 shell integration and the MCP catalog
#     build/                     the web client
#     haruspex-server.service    a systemd unit
#     apparmor-haruspex-server   an AppArmor profile for Ubuntu
#     install.sh                 installs or upgrades it to /opt (Debian, Ubuntu, Fedora)
#     README.md                  docs/server.md
#
# The program finds the rest beside itself: its folder is the default
# --resources, and build/ the default --web.
#
# Needs the sidecars in src-tauri/binaries/ (as for `npm run tauri build`) and
# the web client in build/ (`npm run build`). Builds the server in release.
#
# Usage: scripts/package-server.sh --version VERSION [--target TRIPLE] [--out DIR] [--no-build]
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
target="x86_64-unknown-linux-gnu"
version=""
out="$root/dist"
build=1
while [ $# -gt 0 ]; do
    case "$1" in
    --version) version="$2"; shift 2 ;;
    --target) target="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --no-build) build=0; shift ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
    esac
done
[ -n "$version" ] || { echo "--version is required" >&2; exit 2; }
case "$target" in
*-linux-*) ;;
*) echo "the server tarball is Linux only, not $target" >&2; exit 2 ;;
esac

tauri="$root/src-tauri"
if [ "$build" = 1 ]; then
    cargo build --release -p haruspex-server --manifest-path "$tauri/Cargo.toml"
fi
program="$tauri/target/release/haruspex-server"
[ -x "$program" ] || { echo "no $program" >&2; exit 1; }
[ -f "$root/build/index.html" ] || { echo "no web client in build/: run npm run build" >&2; exit 1; }

name="haruspex-server-${version}-${target}"
stage="$out/$name"
rm -rf "$stage"
mkdir -p "$stage"

cp "$program" "$stage/"

# Every sidecar the app bundles, under the name the app's packages give it.
stems="$(node -e '
    const conf = require(process.argv[1]);
    for (const bin of conf.bundle.externalBin) console.log(bin.split("/").pop());
' "$tauri/tauri.conf.json")"
for stem in $stems; do
    src="$tauri/binaries/${stem}-${target}"
    [ -f "$src" ] || { echo "missing sidecar $src" >&2; exit 1; }
    cp "$src" "$stage/$stem"
    chmod +x "$stage/$stem"
done

# The resources the sidecars and the server read, as the app bundles them.
copy_dir() {
    local from="$tauri/$1"
    [ -d "$from" ] || return 0
    mkdir -p "$stage/$(dirname "$1")"
    # -L: a worktree links its sidecars to the main checkout.
    cp -aL "$from" "$stage/$1"
}
for dir in binaries/libs binaries/sd-libs binaries/media binaries/espeak-ng-data \
    binaries/node-modules resources/shell-integration; do
    copy_dir "$dir"
done
cp "$tauri/resources/mcp-catalog.json" "$stage/resources/"
# CI leaves placeholders where a fetch was skipped.
find "$stage" -name .placeholder -delete

cp -a "$root/build" "$stage/build"

packaging="$tauri/crates/haruspex-server/packaging"
cp "$packaging/haruspex-server.service" "$packaging/apparmor-haruspex-server" "$stage/"
install -m 755 "$packaging/install.sh" "$stage/install.sh"
cp "$root/docs/server.md" "$stage/README.md"

tarball="$out/$name.tar.gz"
tar -C "$out" -czf "$tarball" "$name"
(cd "$out" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
rm -rf "$stage"
# The container's setup script and compose file go beside the tarball, as
# release assets of their own: they need none of what's in it.
install -m 755 "$packaging/install-container.sh" "$out/install-container.sh"
cp "$packaging/compose.yaml" "$out/compose.yaml"
echo "$tarball"
