#!/bin/bash
# Haruspex Development Environment Setup
# Downloads and builds all sidecar binaries and models needed for dev.
#
# Usage: ./scripts/dev-setup.sh [--skip-models] [--skip-build] [--skip-runtimes]

set -e

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
BINARIES_DIR="$PROJECT_ROOT/src-tauri/binaries"
TARGET_DIR="$PROJECT_ROOT/src-tauri/target/debug"
TARGET_TRIPLE="$(rustc --print host-tuple)"
MODELS_DIR="$HOME/.local/share/com.haruspex.app/models"
TTS_CACHE="$HOME/.cache/k"

SKIP_MODELS=false
SKIP_BUILD=false
SKIP_RUNTIMES=false

for arg in "$@"; do
    case $arg in
        --skip-models) SKIP_MODELS=true ;;
        --skip-build) SKIP_BUILD=true ;;
        --skip-runtimes) SKIP_RUNTIMES=true ;;
    esac
done

echo "========================================"
echo "  Haruspex Dev Setup"
echo "  Target: $TARGET_TRIPLE"
echo "========================================"
echo

# ---- System dependency check ----
echo ">> Checking system dependencies..."
MISSING=""
for cmd in cargo npm cmake rustc; do
    if ! command -v $cmd &>/dev/null; then
        MISSING="$MISSING $cmd"
    fi
done
if [ -n "$MISSING" ]; then
    echo "ERROR: Missing required tools:$MISSING"
    exit 1
fi
echo "   All tools found."
echo

# ---- Old Pyodide files ----
# The Pyodide sandbox is gone, but older checkouts still hold its runtime and
# the plotly and BokehJS files it unpacked into static/ (~75 MB).
rm -rf "$PROJECT_ROOT/static/pyodide" "$PROJECT_ROOT/static/plotly" "$PROJECT_ROOT/static/bokeh"

# ---- npm install ----
echo ">> Installing npm dependencies..."
(cd "$PROJECT_ROOT" && npm ci --silent 2>/dev/null || npm install --silent)
echo "   Done."
echo

# ---- Build sidecars (llama-server, whisper-server, koko) ----
# Delegate to build-sidecars.sh, the single cross-platform build path. It owns
# the platform specifics the old inline build here got wrong on Windows (.exe
# naming, the bin/Release/ output dir, DLL bundling, $VULKAN_SDK detection) and
# also bundles espeak-ng-data. ALLOW_CPU_FALLBACK keeps dev lenient: a machine
# without a working Vulkan toolchain gets a CPU sidecar instead of the hard
# abort release builds use to enforce GPU.
if [ "$SKIP_BUILD" = false ]; then
    ALLOW_CPU_FALLBACK=1 "$SCRIPT_DIR/build-sidecars.sh" --target "$TARGET_TRIPLE"
    echo
fi

# ---- Fetch sd-server (stable-diffusion.cpp image sidecar) ----
# Behind --skip-build because it is ~100 MB (and on Linux a build of a few
# minutes) and only the opt-in local image backend ever launches it. Nothing starts it; dev-setup just puts it on disk.
# The script is idempotent and a no-op once the pinned version is present.
if [ "$SKIP_BUILD" = false ]; then
    "$SCRIPT_DIR/fetch-sdcpp.sh" --target "$TARGET_TRIPLE"
    echo
fi

# ---- Download PDFium library ----
# Needed by the main app for high-quality PDF text extraction. Runs
# unconditionally — PDFium isn't built, it's just downloaded, so it should
# not be coupled to --skip-build. fetch-pdfium.sh is idempotent.
"$SCRIPT_DIR/fetch-pdfium.sh" --target "$TARGET_TRIPLE"
echo

# ---- Download ruff (Python linter sidecar) ----
# Used after fs_write_text / fs_edit_text on .py files to surface syntax
# and pyflakes errors back to the model in the same tool result.
"$SCRIPT_DIR/fetch-ruff.sh" --target "$TARGET_TRIPLE"
echo

# ---- Download Pocket TTS (the voice of conversations) ----
# 8 MB, and tauri-build wants the binary on disk.
"$SCRIPT_DIR/fetch-pocket-tts.sh" --target "$TARGET_TRIPLE"
echo

# ---- Download Node/npm and uv (MCP server runtimes) ----
# Installing and launching npm- and PyPI-published MCP servers without asking
# the user to install anything; uv also runs the Python sandbox. Roughly 190 MB
# per platform, so it gets a skip flag. Skipping it disables MCP servers, and
# the Python sandbox falls back to the system python3.
if [ "$SKIP_RUNTIMES" = false ]; then
    "$SCRIPT_DIR/fetch-node.sh" --target "$TARGET_TRIPLE"
    echo
    "$SCRIPT_DIR/fetch-uv.sh" --target "$TARGET_TRIPLE"
    echo
fi

# ---- Download the media bundle: ffmpeg, ffprobe, melt (video tools, cameras) ----
# Our build from this repo's media-<tag> release. tauri-build wants every
# externalBin on disk, so when the download is skipped a placeholder stands in;
# it answers nothing to `-version`, so the app passes over it for the one on
# PATH. A later run replaces it, since the script checks its .version stamp.
"$SCRIPT_DIR/fetch-media.sh" --target "$TARGET_TRIPLE"
FF_EXT=""
case "$TARGET_TRIPLE" in *windows*) FF_EXT=".exe" ;; esac
for name in haruspex-ffmpeg haruspex-ffprobe haruspex-melt; do
    stub="$BINARIES_DIR/$name-$TARGET_TRIPLE$FF_EXT"
    if [ ! -e "$stub" ]; then
        echo '#!/bin/sh' > "$stub"
        chmod +x "$stub"
        echo "   Placeholder: $stub (it comes from PATH)"
    fi
done
# tauri.conf.json lists binaries/media/ as a resource.
mkdir -p "$BINARIES_DIR/media"
echo

# ---- Symlink libs for dev mode ----
echo ">> Symlinking shared libraries for dev mode..."
"$SCRIPT_DIR/link-sidecar-libs.sh"
echo "   Done."
echo

# ---- Download models ----
if [ "$SKIP_MODELS" = false ]; then
    # Cohere's Nano, which hears voice input
    NANO_DIR="$MODELS_DIR/speech/cohere-nano"
    # The commit services' models.rs pins (NANO_MODEL, NANO_MMPROJ).
    NANO_URL="https://huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF/resolve/b136349f147af4160b079e667e00601eda37a4a8"
    for file in cohere-transcribe-2.0-nano-Q8_0.gguf mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf; do
        if [ -f "$NANO_DIR/$file" ]; then
            echo ">> Speech model already exists: $file"
        else
            echo ">> Downloading the speech model ($file)..."
            mkdir -p "$NANO_DIR"
            curl -fL --progress-bar "$NANO_URL/$file" -o "$NANO_DIR/$file.part"
            mv "$NANO_DIR/$file.part" "$NANO_DIR/$file"
            echo "   Saved: $NANO_DIR/$file"
        fi
    done
    echo

    # Whisper model, for video, cameras and saved voices
    WHISPER_DIR="$MODELS_DIR/whisper"
    WHISPER_MODEL="$WHISPER_DIR/ggml-base.en.bin"
    if [ -f "$WHISPER_MODEL" ]; then
        echo ">> Whisper model already exists."
    else
        echo ">> Downloading Whisper model (ggml-base.en, ~148 MB)..."
        mkdir -p "$WHISPER_DIR"
        # The commit services' models.rs pins (WHISPER_BASE).
        curl -L --progress-bar \
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.en.bin" \
            -o "$WHISPER_MODEL"
        echo "   Saved: $WHISPER_MODEL"
    fi
    echo

    # Kokoro TTS model
    KOKO_MODEL="$TTS_CACHE/0.onnx"
    KOKO_VOICES="$TTS_CACHE/0.bin"
    if [ -f "$KOKO_MODEL" ] && [ -f "$KOKO_VOICES" ]; then
        echo ">> Kokoro TTS models already exist."
    else
        echo ">> Downloading Kokoro TTS models (~340 MB total)..."
        mkdir -p "$TTS_CACHE"
        if [ ! -f "$KOKO_MODEL" ]; then
            echo "   Downloading model (310 MB)..."
            curl -L --progress-bar \
                "https://github.com/8b-is/kokoro-tiny/raw/main/models/0.onnx" \
                -o "$KOKO_MODEL"
        fi
        if [ ! -f "$KOKO_VOICES" ]; then
            echo "   Downloading voices (27 MB)..."
            curl -L --progress-bar \
                "https://github.com/8b-is/kokoro-tiny/raw/main/models/0.bin" \
                -o "$KOKO_VOICES"
        fi
        echo "   Saved to: $TTS_CACHE/"
    fi
    echo

    # Embedding model for cross-chat memory (Settings -> Memory).
    #
    # The app downloads this itself on first enable, behind an explicit
    # consent step — it is never fetched without asking. Pre-seeding it here
    # only means a dev who turns memory on is not waiting on Hugging Face,
    # and that the #[ignore]d embedder test has something to run against.
    # Layout must match hf-hub's, since fastembed reads the cache directly.
    EMBED_REPO="models--Qdrant--bge-small-en-v1.5-onnx-Q"
    EMBED_DIR="$MODELS_DIR/embeddings/$EMBED_REPO/snapshots/main"
    if [ -f "$EMBED_DIR/model_optimized.onnx" ]; then
        echo ">> Embedding model already exists."
    else
        echo ">> Downloading embedding model (bge-small-en-v1.5 quantized, ~65 MB)..."
        mkdir -p "$EMBED_DIR"
        BASE="https://huggingface.co/Qdrant/bge-small-en-v1.5-onnx-Q/resolve/main"
        curl -L --progress-bar "$BASE/model_optimized.onnx" -o "$EMBED_DIR/model_optimized.onnx"
        for f in tokenizer.json config.json tokenizer_config.json special_tokens_map.json; do
            curl -L --progress-bar "$BASE/$f" -o "$EMBED_DIR/$f"
        done
        echo "   Saved: $EMBED_DIR"
    fi
    echo
fi

echo "========================================"
echo "  Setup complete!"
echo ""
echo "  To start dev server:"
echo "    GDK_BACKEND=x11 npm run tauri dev"
echo ""
echo "  Sidecar binaries:"
ls -lh "$BINARIES_DIR"/*-"$TARGET_TRIPLE"* 2>/dev/null | awk '{print "    " $NF " (" $5 ")"}'
echo ""
echo "  Models:"
[ -f "${NANO_DIR:-}/cohere-transcribe-2.0-nano-Q8_0.gguf" ] && echo "    Speech: $NANO_DIR/"
[ -f "$WHISPER_MODEL" ] && echo "    Whisper: $WHISPER_MODEL"
[ -f "$KOKO_MODEL" ] && echo "    Kokoro TTS: $TTS_CACHE/"
echo ""
echo "  Note: LLM model (Qwen 3.5 9B) is downloaded"
echo "  via the app's first-run wizard or settings page."
echo "========================================"
