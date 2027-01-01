#!/usr/bin/env bash
# Build the haruspex-server container image from a release tarball
# (scripts/package-server.sh), with docker or podman:
#
#   scripts/server-image.sh dist/haruspex-server-0.3.0-x86_64-unknown-linux-gnu.tar.gz
#
# It stages the tarball beside the Dockerfile and entrypoint in a folder of
# their own, so the build context is small. --stage-only DIR stages into DIR
# and builds nothing (the release workflow builds with buildx from there).
#
# Usage: scripts/server-image.sh TARBALL [--tag NAME] [--base IMAGE] [--stage-only DIR]
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
packaging="$root/src-tauri/crates/haruspex-server/packaging"
tarball=""
tag=""
base=""
stage_only=""
while [ $# -gt 0 ]; do
    case "$1" in
    --tag) tag="$2"; shift 2 ;;
    --base) base="$2"; shift 2 ;;
    --stage-only) stage_only="$2"; shift 2 ;;
    -*) echo "unknown option $1" >&2; exit 2 ;;
    *) tarball="$1"; shift ;;
    esac
done
[ -f "$tarball" ] || { echo "usage: $0 TARBALL [--tag NAME] [--base IMAGE] [--stage-only DIR]" >&2; exit 2; }

name="$(basename "$tarball")"
case "$name" in
haruspex-server-*-x86_64-unknown-linux-gnu.tar.gz) ;;
*) echo "$name isn't an x86_64 Linux haruspex-server tarball" >&2; exit 2 ;;
esac
version="${name#haruspex-server-}"
version="${version%-x86_64-unknown-linux-gnu.tar.gz}"

if [ -n "$stage_only" ]; then
    stage="$stage_only"
    mkdir -p "$stage"
else
    stage="$(mktemp -d)"
    trap 'rm -rf "$stage"' EXIT
fi
cp "$packaging/Dockerfile" "$stage/"
install -m 755 "$packaging/entrypoint.sh" "$stage/entrypoint.sh"
cp -r "$packaging/chromium" "$stage/"
cp "$tarball" "$stage/"
if [ -n "$stage_only" ]; then
    echo "$stage"
    exit 0
fi

engine="$(command -v docker || command -v podman || true)"
[ -n "$engine" ] || { echo "needs docker or podman" >&2; exit 1; }
args=(build --build-arg "VERSION=$version" -t "${tag:-haruspex-server:$version}")
[ -n "$base" ] && args+=(--build-arg "BASE=$base")
"$engine" "${args[@]}" "$stage"
