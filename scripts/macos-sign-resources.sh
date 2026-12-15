#!/usr/bin/env bash
# Signs every Mach-O file under src-tauri/binaries/ that the app bundles as a
# resource (the dylibs in libs/, sd-libs/ and media/, MLT's modules and Qt's
# plugins) with a Developer ID, before `tauri build` copies them into the app.
#
# Tauri signs the app and its sidecars (externalBin) itself, but not files it
# bundles as resources, and Apple's notary service rejects an app with any
# Mach-O inside that a Developer ID did not sign with a secure timestamp.
#
# Usage: scripts/macos-sign-resources.sh "Developer ID Application: Name (TEAMID)" [dir]
# The identity must be in a keychain on the search list. dir defaults to
# src-tauri/binaries.
set -euo pipefail

identity="${1:?usage: $0 <signing identity> [dir]}"
dir="${2:-$(cd "$(dirname "$0")/.." && pwd)/src-tauri/binaries}"

# Sidecars in dir's top level are externalBin: Tauri signs those with the
# hardened runtime and the app's entitlements, so leave them to it.
count=0
while IFS= read -r -d '' f; do
    # Not `file | grep -q`: grep quits at the first match, file gets
    # SIGPIPE, and pipefail turns a match into a skip.
    [[ $(file -b "$f") == *Mach-O* ]] || continue
    codesign --force --timestamp --options runtime --sign "$identity" "$f"
    count=$((count + 1))
done < <(find "$dir" -mindepth 2 -type f -print0)

echo "Signed $count Mach-O files under $dir"
