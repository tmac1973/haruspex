#!/bin/bash
# Downloads Kyutai's Pocket TTS server into src-tauri/binaries/, as
# haruspex-pocket-tts for the target. It speaks conversations, and copies saved
# voices. One file from the release of kyutai-labs/pocket-tts that
# POCKET_TTS_VERSION names, unmodified; it needs nothing but the system's own
# libraries. Its model and voices are downloaded by the app (models.rs).
#
# The archives' SHA-256 are below. A failed download or a mismatch is fatal:
# tauri-build needs every externalBin.
#
# Idempotent: skips the download when the .version stamp names the pinned
# release and the binary is there.
#
# Usage: ./scripts/fetch-pocket-tts.sh [--target <triple>]

set -e

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
BINARIES_DIR="$PROJECT_ROOT/src-tauri/binaries"

RELEASE="$(tr -d '[:space:]' < "$PROJECT_ROOT/POCKET_TTS_VERSION")"
# Upstream names the files after the Rust program's version, not the release's.
# Change it, and the five hashes, together with POCKET_TTS_VERSION.
PROGRAM_VERSION="3.3.0"

TARGET_TRIPLE=""
while [[ $# -gt 0 ]]; do
    case $1 in
        --target) TARGET_TRIPLE="$2"; shift 2 ;;
        *) echo "Unknown arg: $1"; exit 1 ;;
    esac
done
if [ -z "$TARGET_TRIPLE" ]; then
    TARGET_TRIPLE="$(rustc --print host-tuple)"
fi

EXT=""
ARCHIVE="tar.gz"
case "$TARGET_TRIPLE" in
    x86_64-unknown-linux-gnu)  SHA256="9abff0aa138a804e44052952d8c3bdaae247fb267ca8f4b83fe178897d1a0559" ;;
    aarch64-unknown-linux-gnu) SHA256="2b9a727bffd86ea6d73370d675cbd91a7db118f11b7f5a60343c2d5da12b187a" ;;
    x86_64-apple-darwin)       SHA256="f04baa94d4fc47a689cc9f11ca2b0ba869dc002f9e78e15d387c6ecaeb1d654b" ;;
    aarch64-apple-darwin)      SHA256="ee9ca6c7c000ee72c5846e3a8ba01d08f56636d94a614d2259c3f12b8fd69afa" ;;
    x86_64-pc-windows-msvc)
        SHA256="98753041f2e65744b989776f87bccb93f1f574a08afe1890c5427ec94cd6309c"
        EXT=".exe"
        ARCHIVE="zip"
        ;;
    *)
        echo ">> WARN: no Pocket TTS for $TARGET_TRIPLE — skipping"
        exit 0
        ;;
esac

DEST="$BINARIES_DIR/haruspex-pocket-tts-$TARGET_TRIPLE$EXT"
STAMP="$BINARIES_DIR/haruspex-pocket-tts-$TARGET_TRIPLE.version"
if [ -x "$DEST" ] && [ "$(cat "$STAMP" 2>/dev/null)" = "$RELEASE" ]; then
    echo ">> Pocket TTS already installed ($RELEASE)."
    exit 0
fi

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

NAME="pocket-tts-$PROGRAM_VERSION-$TARGET_TRIPLE"
echo ">> Downloading Pocket TTS $RELEASE ($TARGET_TRIPLE)..."
mkdir -p "$BINARIES_DIR"
TMP_DIR=$(mktemp -d)
trap 'rm -rf "$TMP_DIR"' EXIT
curl -fsSL --retry 3 -o "$TMP_DIR/archive" \
    "https://github.com/kyutai-labs/pocket-tts/releases/download/$RELEASE/$NAME.$ARCHIVE"
GOT="$(sha256_of "$TMP_DIR/archive")"
if [ "$GOT" != "$SHA256" ]; then
    echo "ERROR: $NAME.$ARCHIVE has SHA-256 $GOT, expected $SHA256"
    exit 1
fi
case "$ARCHIVE" in
    tar.gz) tar -xzf "$TMP_DIR/archive" -C "$TMP_DIR" ;;
    zip)    unzip -q "$TMP_DIR/archive" -d "$TMP_DIR" ;;
esac
FOUND="$(find "$TMP_DIR" -type f -name "pocket-tts$EXT" | head -1)"
if [ -z "$FOUND" ]; then
    echo "ERROR: no pocket-tts$EXT inside $NAME.$ARCHIVE"
    exit 1
fi
# A placeholder may be there; a running copy can't be written over.
rm -f "$DEST"
cp "$FOUND" "$DEST"
chmod +x "$DEST"
echo "$RELEASE" > "$STAMP"
echo "   Installed: $DEST"
