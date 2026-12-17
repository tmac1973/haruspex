#!/bin/bash
# Build all sidecar binaries for Haruspex
# Usage: ./scripts/build-sidecars.sh [--target <triple>]
#
# Builds: llama-server (llama.cpp), whisper-server (whisper.cpp), koko (Kokoros)

set -e

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
BINARIES_DIR="$PROJECT_ROOT/src-tauri/binaries"

# Parse args
TARGET=""
while [[ $# -gt 0 ]]; do
    case $1 in
        --target) TARGET="$2"; shift 2 ;;
        *) echo "Unknown arg: $1"; exit 1 ;;
    esac
done

if [ -z "$TARGET" ]; then
    TARGET="$(rustc --print host-tuple)"
fi

# Fix MSVC link.exe PATH conflict on Windows
source "$SCRIPT_DIR/msvc-path-fix.sh"

# The pins are mandatory: building whatever master happens to be produces a
# sidecar whose flags nobody has checked against `ServerConfig::build_args`.
LLAMA_VERSION=$(cat "$PROJECT_ROOT/LLAMA_CPP_VERSION")
WHISPER_VERSION=$(cat "$PROJECT_ROOT/WHISPER_CPP_VERSION")

# Shallow-clone a pinned tag, or stop. There is deliberately no fallback to
# the default branch: a typo'd or deleted tag must fail the build, not ship
# master under the pinned version's stamp.
clone_pinned() {
    local repo="$1" tag="$2" dest="$3"
    if ! git clone --depth 1 --branch "$tag" "$repo" "$dest" 2>&1; then
        echo "ERROR: could not clone $repo at pinned tag '$tag'"
        exit 1
    fi
}

# Version stamps: a small file written next to each pinned sidecar recording
# the version it was built at. The skip check below compares the stamp to the
# pinned version, so bumping LLAMA_CPP_VERSION / WHISPER_CPP_VERSION forces
# exactly one rebuild while an unchanged pin stays a fast no-op. (koko is not
# pinned — it always tracks the cloned default branch and only rebuilds when
# its binary is missing.)
LLAMA_STAMP="$BINARIES_DIR/haruspex-llama-server-${TARGET}.version"
WHISPER_STAMP="$BINARIES_DIR/haruspex-whisper-server-${TARGET}.version"

# True when the binary exists AND its recorded version matches the pin.
sidecar_current() {
    local bin="$1" stamp="$2" want="$3"
    [ -f "$bin" ] && [ "$(cat "$stamp" 2>/dev/null)" = "$want" ]
}
case "$TARGET" in
    *-windows-msvc) BUILD_DIR="$PROJECT_ROOT/.sidecar-build" ;;
    *)              BUILD_DIR="/tmp/haruspex-sidecar-build" ;;
esac
# Build under the physical path. On macOS /tmp is a symlink to /private/tmp,
# and llama.cpp's UI-asset step mixes REALPATH with paths relative to the
# symlinked build dir, so it looks for its own assets one `..` short.
mkdir -p "$BUILD_DIR"
BUILD_DIR=$(cd "$BUILD_DIR" && pwd -P)
NPROC=$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo "${NUMBER_OF_PROCESSORS:-4}")

# Bundle any Homebrew/local dylibs a macOS binary depends on, recursively,
# and rewrite their install names to @rpath/... so the bundled app can find
# them without the user having Homebrew installed. GitHub's macOS runners
# have a wide Homebrew install that cmake happily auto-detects; this is how
# llama-server once shipped needing /opt/homebrew/opt/openssl@3, before it was
# built with OpenSSL off.
#
# Every install_name_tool call invalidates the Mach-O's code signature, so
# each modified file must be re-signed ad-hoc or the kernel kills the
# process at page-in time with SIGKILL ("cs_invalid_page").
bundle_external_dylibs_macos() {
    local binary="$1"
    local libs_dir="$BINARIES_DIR/libs"
    mkdir -p "$libs_dir"

    # Use files for the work queue because the otool pipeline below runs in
    # a subshell — shell arrays wouldn't survive.
    local todo seen touched
    todo=$(mktemp)
    seen=$(mktemp)
    touched=$(mktemp)
    echo "$binary" > "$todo"
    # Also process dylibs already copied from the llama.cpp/whisper.cpp build
    # output — they can pull in homebrew deps of their own.
    find "$libs_dir" -maxdepth 1 -name "*.dylib" -type f >> "$todo" 2>/dev/null || true

    while [ -s "$todo" ]; do
        local current
        current=$(sed -n '1p' "$todo")
        sed -i '' '1d' "$todo"

        grep -qxF "$current" "$seen" && continue
        echo "$current" >> "$seen"

        # A dylib's first otool -L line is its own install name — skip it.
        local selfid
        selfid=$(otool -D "$current" 2>/dev/null | awk 'NR==2{print;exit}')

        while read -r dep; do
            [ -z "$dep" ] && continue
            [ "$dep" = "$selfid" ] && continue
            case "$dep" in
                /opt/homebrew/*|/usr/local/*) ;;
                *) continue ;;
            esac

            local name
            name=$(basename "$dep")

            if [ ! -f "$libs_dir/$name" ]; then
                if cp -L "$dep" "$libs_dir/$name" 2>/dev/null; then
                    chmod u+w "$libs_dir/$name"
                    install_name_tool -id "@rpath/$name" "$libs_dir/$name" 2>/dev/null || true
                    # @loader_path lets a dylib find sibling dylibs (e.g.
                    # libssl finding libcrypto) without relying on the main
                    # binary's rpath alone.
                    install_name_tool -add_rpath "@loader_path" "$libs_dir/$name" 2>/dev/null || true
                    echo "   Bundled: $name (from $dep)"
                    echo "$libs_dir/$name" >> "$todo"
                    echo "$libs_dir/$name" >> "$touched"
                fi
            fi

            if install_name_tool -change "$dep" "@rpath/$name" "$current" 2>/dev/null; then
                echo "$current" >> "$touched"
            fi
        done < <(otool -L "$current" 2>/dev/null | awk 'NR>1{print $1}')
    done

    # Bake rpaths into the main binary so dyld finds bundled dylibs even when
    # DYLD_LIBRARY_PATH isn't set (more robust than relying on the env var,
    # which hardened-runtime / SIP can strip).
    for rp in "@executable_path/../Resources/binaries/libs" "@loader_path"; do
        if ! otool -l "$binary" 2>/dev/null | grep -qF "path $rp "; then
            if install_name_tool -add_rpath "$rp" "$binary" 2>/dev/null; then
                echo "$binary" >> "$touched"
            fi
        fi
    done

    # Re-sign every file we mutated. install_name_tool rewrites Mach-O load
    # commands in place, which invalidates the ad-hoc signature; without this
    # the kernel rejects the dylib at page-in and kills the sidecar.
    if [ -s "$touched" ]; then
        sort -u "$touched" | while read -r f; do
            [ -f "$f" ] || continue
            codesign --force --sign - "$f" 2>/dev/null || \
                echo "   WARN: failed to re-sign $f"
        done
    fi

    rm -f "$todo" "$seen" "$touched"
}

# Refuse to ship a sidecar that was configured for GPU but silently fell back to
# CPU. The Vulkan configure/build can fail on too-old shader toolchains and the
# fallback path below quietly produces a CPU-only binary — exactly how a
# CPU-only AppImage shipped before (the only libggml-vulkan present was
# whisper.cpp's older, ABI-mismatched copy, which ggml then refused to load).
# Set ALLOW_CPU_FALLBACK=1 for intentional CPU-only builds.
require_gpu_backend() {
    local what="$1" build_dir="$2" gpu_flags="$3"
    [ -n "$ALLOW_CPU_FALLBACK" ] && return 0
    case "$gpu_flags" in
        *GGML_VULKAN*) ;;        # enforce — Vulkan must have produced a backend
        *) return 0 ;;           # Metal / none: nothing to verify here
    esac
    if ! find "$build_dir" -name "*ggml-vulkan.*" -type f | grep -q .; then
        echo "ERROR: $what was configured for GPU ($gpu_flags) but no libggml-vulkan"
        echo "       backend was produced — the build silently fell back to CPU."
        echo "       Refusing to ship a CPU-only sidecar. Fix the build toolchain"
        echo "       (e.g. a newer glslc / Vulkan SDK), or set ALLOW_CPU_FALLBACK=1."
        exit 1
    fi
}

# Refuse to ship a sidecar that links OpenSSL. We don't bundle it and Windows
# doesn't ship one, so llama-server failed to start there with libssl-3-x64.dll
# missing (#771). Import names are plain strings in ELF, Mach-O and PE files
# alike, so grep finds them without objdump or dumpbin.
require_no_openssl() {
    local what="$1" build_dir="$2"
    local linked
    linked=$(find "$build_dir" -type f \( -name "*.so*" -o -name "*.dylib" -o -name "*.dll" \
        -o -name "*.exe" -o -name "llama-server" \) \
        -exec grep -l -a -E 'lib(ssl|crypto)(-[0-9]|\.so|\.[0-9.]*dylib)' {} + 2>/dev/null || true)
    if [ -n "$linked" ]; then
        echo "ERROR: $what links OpenSSL, which we don't bundle:"
        echo "$linked" | sed 's/^/       /'
        echo "       Configure it with OpenSSL off (e.g. -DLLAMA_OPENSSL=OFF)."
        exit 1
    fi
}

echo "========================================"
echo "  Building Haruspex Sidecars"
echo "  Target: $TARGET"
echo "  Jobs: $NPROC"
echo "========================================"
echo

mkdir -p "$BINARIES_DIR"

# Detect GPU build flags per platform
CMAKE_GPU_FLAGS=""
case "$TARGET" in
    *-linux-gnu)
        if pkg-config --exists vulkan 2>/dev/null || [ -f /usr/include/vulkan/vulkan.h ]; then
            CMAKE_GPU_FLAGS="-DGGML_VULKAN=ON"
            echo "GPU: Vulkan"
        else
            echo "GPU: None (Vulkan headers not found)"
        fi
        ;;
    *-windows-msvc)
        if [ -n "$VULKAN_SDK" ] && [ -d "$VULKAN_SDK/Include/vulkan" ]; then
            CMAKE_GPU_FLAGS="-DGGML_VULKAN=ON"
            echo "GPU: Vulkan (SDK: $VULKAN_SDK)"
        else
            echo "GPU: None (VULKAN_SDK not set or Vulkan headers not found)"
        fi
        ;;
    *-apple-darwin)
        CMAKE_GPU_FLAGS="-DGGML_METAL=ON"
        echo "GPU: Metal"
        ;;
esac

echo

# Determine binary extension
EXT=""
case "$TARGET" in
    *-windows-msvc) EXT=".exe" ;;
esac

# ---- llama-server ----
LLAMA_BIN="$BINARIES_DIR/haruspex-llama-server-${TARGET}${EXT}"
if sidecar_current "$LLAMA_BIN" "$LLAMA_STAMP" "$LLAMA_VERSION"; then
    echo ">> llama-server already built ($LLAMA_VERSION), skipping."
else
    echo ">> Building llama-server (llama.cpp $LLAMA_VERSION)..."
    LLAMA_SRC="${BUILD_DIR}/llama.cpp"
    # Wipe any cached checkout so a version bump re-clones at the new pinned
    # branch — a shallow --branch clone can't be re-pointed to another tag.
    rm -rf "$LLAMA_SRC"
    clone_pinned https://github.com/ggml-org/llama.cpp.git "$LLAMA_VERSION" "$LLAMA_SRC"

    rm -rf "$BUILD_DIR/llama"
    mkdir -p "$BUILD_DIR/llama"
    cd "$BUILD_DIR/llama"

    # GGML_NATIVE=OFF disables -march=native so the binary is portable across
    # CPUs — otherwise CI runners with AVX-512 produce binaries that SIGILL on
    # older (e.g. Zen 3) user hardware.
    # LLAMA_OPENSSL=OFF: llama-server only needs TLS to download models itself
    # (-hf, --model-url) or to serve HTTPS, and Haruspex does neither. Left on,
    # cmake links whatever OpenSSL the runner has, which we then don't ship.
    # LLAMA_USE_PREBUILT_UI=OFF: llama-server's own web UI is never shown, and
    # fetching it breaks the build. A shallow clone asks the Hugging Face bucket
    # for "b1", falls back to "latest", and "latest" no longer matches what this
    # pinned llama.cpp checks for. Without it the server embeds no UI.
    echo "   Configuring with flags: $CMAKE_GPU_FLAGS"
    if ! cmake "$LLAMA_SRC" -DCMAKE_BUILD_TYPE=Release -DLLAMA_CURL=OFF -DLLAMA_OPENSSL=OFF -DLLAMA_USE_PREBUILT_UI=OFF -DGGML_NATIVE=OFF $CMAKE_GPU_FLAGS 2>&1; then
        echo "   WARN: cmake configure failed with GPU flags ($CMAKE_GPU_FLAGS), retrying CPU-only..."
        rm -rf "$BUILD_DIR/llama"
        mkdir -p "$BUILD_DIR/llama"
        cd "$BUILD_DIR/llama"
        cmake "$LLAMA_SRC" -DCMAKE_BUILD_TYPE=Release -DLLAMA_CURL=OFF -DLLAMA_OPENSSL=OFF -DLLAMA_USE_PREBUILT_UI=OFF -DGGML_NATIVE=OFF 2>&1
    fi

    echo "   Building..."
    cmake --build . --config Release -j"$NPROC" --target llama-server 2>&1

    # Binary location varies by platform (bin/ on Linux/Mac, bin/Release/ on Windows)
    LLAMA_OUT=$(find . -name "llama-server${EXT}" -type f | head -1)
    if [ -z "$LLAMA_OUT" ]; then
        echo "ERROR: llama-server binary not found after build"
        exit 1
    fi
    cp "$LLAMA_OUT" "$LLAMA_BIN"
    chmod +x "$LLAMA_BIN"

    # llama.cpp owns the ggml core + Vulkan backend the whole app runs on, so a
    # silent CPU fallback here is fatal: abort before bundling anything.
    require_gpu_backend "llama-server" "$BUILD_DIR/llama" "$CMAKE_GPU_FLAGS"
    require_no_openssl "llama-server" "$BUILD_DIR/llama"

    # Drop previously-bundled llama-owned shared libs before copying the new
    # ones, so a version bump doesn't leave orphaned, soname-shadowed copies
    # (e.g. libggml-base.so.0.9.8 lingering next to 0.14.0). These families are
    # produced by llama.cpp; whisper's libwhisper*, koko's deps, and libpdfium
    # are owned elsewhere and left untouched. whisper.cpp shares this ggml set
    # at runtime (llama's copy is authoritative — the soname is ggml's major,
    # .so.1 since llama.cpp v1.0.0; see the whisper block).
    mkdir -p "$BINARIES_DIR/libs"
    rm -f "$BINARIES_DIR"/libs/libggml*.so* \
          "$BINARIES_DIR"/libs/libllama*.so* \
          "$BINARIES_DIR"/libs/libmtmd*.so*

    # Copy shared libraries to libs/ subdirectory
    # Use -L to dereference symlinks so we get real files (symlinks don't survive packaging)
    find -L . \( -name "*.so*" -o -name "*.dylib" -o -name "*.dll" \) -type f | while read lib; do
        cp -L "$lib" "$BINARIES_DIR/libs/"
    done

    # Create soname copies on Linux (real files, not symlinks, for reliable packaging)
    # Handles patterns like libfoo.so.1.2.3 -> libfoo.so.1 and libfoo.so
    for f in "$BINARIES_DIR"/libs/*.so.*; do
        [ -f "$f" ] || continue
        base=$(basename "$f")
        # Skip if this is already a soname (e.g. libfoo.so.0 with no further dots)
        # Generate soname: libfoo.so.1.2.3 -> libfoo.so.1, libfoo.so.0.1 -> libfoo.so.0
        soname=$(echo "$base" | sed -E 's/(\.so\.[0-9]+)\..*/\1/')
        if [ "$soname" != "$base" ] && [ ! -f "$BINARIES_DIR/libs/$soname" ]; then
            cp "$f" "$BINARIES_DIR/libs/$soname"
        fi
        # Generate short name: libfoo.so.anything -> libfoo.so
        short=$(echo "$base" | sed 's/\.so\..*/\.so/')
        if [ "$short" != "$base" ] && [ ! -f "$BINARIES_DIR/libs/$short" ]; then
            cp "$f" "$BINARIES_DIR/libs/$short"
        fi
    done

    echo "$LLAMA_VERSION" > "$LLAMA_STAMP"
    echo "   Built: $LLAMA_BIN ($LLAMA_VERSION)"
fi
echo

# ---- whisper-server ----
WHISPER_BIN="$BINARIES_DIR/haruspex-whisper-server-${TARGET}${EXT}"
if sidecar_current "$WHISPER_BIN" "$WHISPER_STAMP" "$WHISPER_VERSION"; then
    echo ">> whisper-server already built ($WHISPER_VERSION), skipping."
else
    echo ">> Building whisper-server (whisper.cpp $WHISPER_VERSION)..."
    WHISPER_SRC="${BUILD_DIR}/whisper.cpp"
    # Wipe any cached checkout so a version bump re-clones at the new pin.
    rm -rf "$WHISPER_SRC"
    clone_pinned https://github.com/ggml-org/whisper.cpp.git "$WHISPER_VERSION" "$WHISPER_SRC"

    rm -rf "$BUILD_DIR/whisper"
    mkdir -p "$BUILD_DIR/whisper"
    cd "$BUILD_DIR/whisper"

    echo "   Configuring..."
    if ! cmake "$WHISPER_SRC" -DCMAKE_BUILD_TYPE=Release -DGGML_NATIVE=OFF $CMAKE_GPU_FLAGS 2>&1; then
        echo "   WARN: cmake configure failed with GPU flags, retrying CPU-only..."
        rm -rf "$BUILD_DIR/whisper"
        mkdir -p "$BUILD_DIR/whisper"
        cd "$BUILD_DIR/whisper"
        cmake "$WHISPER_SRC" -DCMAKE_BUILD_TYPE=Release -DGGML_NATIVE=OFF 2>&1
    fi

    echo "   Building..."
    cmake --build . --config Release -j"$NPROC" --target whisper-server 2>&1

    WHISPER_OUT=$(find . -name "whisper-server${EXT}" -type f | head -1)
    if [ -z "$WHISPER_OUT" ]; then
        echo "ERROR: whisper-server binary not found after build"
        exit 1
    fi
    cp "$WHISPER_OUT" "$WHISPER_BIN"
    chmod +x "$WHISPER_BIN"

    # Copy whisper's OWN shared libraries (libwhisper*, etc.) to libs/.
    #
    # Critically, skip the ggml/llama/mtmd family: whisper.cpp pins an OLDER ggml
    # (different soname version) than llama.cpp. Its versioned files (e.g.
    # libggml-vulkan.so.0.9.8) have distinct names from llama's (…0.14.0), so the
    # "already exists" check below does NOT dedup them — they'd be copied in
    # alongside llama's set. When llama's Vulkan backend is absent, whisper's
    # stale libggml-vulkan then becomes the active soname and ggml refuses to
    # load it against llama's core → CPU-only. whisper-server links libggml.so.1
    # and runs against llama's authoritative copy, so we never bundle whisper's.
    #
    # That only works while both pins carry the SAME ggml major, since the
    # major is the soname. llama.cpp v1.0.0 moved ggml to 1.x (.so.1), so
    # whisper.cpp must stay on v1.9.6 or later; an older whisper wants
    # libggml.so.0, which the llama block above has just deleted. Bump the two
    # pins together whenever ggml's major changes.
    mkdir -p "$BINARIES_DIR/libs"

    # Drop previously-bundled whisper-owned libs first, exactly as the llama
    # block does for its own families. The copy loop below skips any name that
    # already exists (to avoid clobbering llama's authoritative set), and the
    # soname loop only fills in a soname that is MISSING. Together those two
    # guards mean a version bump would otherwise leave libwhisper.so.1 pointing
    # at the previous build forever: the new libwhisper.so.1.9.2 lands beside
    # it, but libwhisper.so.1 — the name whisper-server actually links — stays
    # on 1.8.4. Observed on the v1.8.4 -> v1.9.2 bump.
    rm -f "$BINARIES_DIR"/libs/libwhisper*.so*

    find -L . \( -name "*.so*" -o -name "*.dylib" -o -name "*.dll" \) -type f | while read lib; do
        libname=$(basename "$lib")
        case "$libname" in
            libggml*|libllama*|libmtmd*) continue ;;
        esac
        if [ ! -f "$BINARIES_DIR/libs/$libname" ]; then
            cp -L "$lib" "$BINARIES_DIR/libs/"
        fi
    done

    for f in "$BINARIES_DIR"/libs/*.so.*; do
        [ -f "$f" ] || continue
        base=$(basename "$f")
        soname=$(echo "$base" | sed -E 's/(\.so\.[0-9]+)\..*/\1/')
        if [ "$soname" != "$base" ] && [ ! -f "$BINARIES_DIR/libs/$soname" ]; then
            cp "$f" "$BINARIES_DIR/libs/$soname"
        fi
        short=$(echo "$base" | sed 's/\.so\..*/\.so/')
        if [ "$short" != "$base" ] && [ ! -f "$BINARIES_DIR/libs/$short" ]; then
            cp "$f" "$BINARIES_DIR/libs/$short"
        fi
    done

    echo "$WHISPER_VERSION" > "$WHISPER_STAMP"
    echo "   Built: $WHISPER_BIN ($WHISPER_VERSION)"
fi
echo

# ---- koko (Kokoros TTS) ----
KOKO_BIN="$BINARIES_DIR/haruspex-koko-${TARGET}${EXT}"
if [ -f "$KOKO_BIN" ]; then
    echo ">> koko already built, skipping."
else
    echo ">> Building koko (Kokoros TTS)..."
    KOKO_SRC="${BUILD_DIR}/Kokoros"
    if [ ! -d "$KOKO_SRC" ]; then
        git clone --depth 1 https://github.com/lucasjinreal/Kokoros.git "$KOKO_SRC" 2>/dev/null
    fi

    cd "$KOKO_SRC"
    echo "   Building..."
    # audiopus_sys uses old cmake_minimum_required incompatible with newer cmake
    export CMAKE_POLICY_VERSION_MINIMUM=3.5

    # Use rustls instead of native-tls to avoid OpenSSL dependency.
    # Patch reqwest line in kokoros/Cargo.toml — replace the whole line to avoid
    # regex matching issues with varying formats across upstream versions.
    #
    # Also pin ort to exactly the version upstream asks for. A caret
    # requirement on a pre-release (`ort = "2.0.0-rc.11"`) accepts any later
    # rc, and the fresh resolve below took rc.14, whose SessionBuilder::new
    # changed signature and broke v0.2.4's release build.
    cp kokoros/Cargo.toml kokoros/Cargo.toml.bak
    sed -e 's/^reqwest[[:space:]]*=.*/reqwest = { version = "0.12", default-features = false, features = ["rustls-tls"] }/' \
        -e 's/^\(ort[[:space:]]*=.*version[[:space:]]*=[[:space:]]*"\)\([0-9]\)/\1=\2/' \
        -e 's/^\(ort[[:space:]]*=[[:space:]]*"\)\([0-9]\)/\1=\2/' \
        kokoros/Cargo.toml.bak > kokoros/Cargo.toml
    echo "   Patched reqwest and ort:"
    grep -E '^(reqwest|ort)[[:space:]]*=' kokoros/Cargo.toml
    # Remove lock file to force fresh dependency resolution with rustls. The
    # fresh resolve is wanted beyond that: upstream's lock pins cmake 0.1.54,
    # which cannot find the Visual Studio on current windows-latest images.
    rm -f Cargo.lock

    # ort-sys rc.11 puts its DLLs (DirectML.dll on Windows) in OUT_DIR's third
    # ancestor and that folder's examples/ and deps/. Since Rust 1.100, cargo's
    # build layout is one level deeper, so that ancestor is target/release/build,
    # which has neither folder, and the copy panics. Making them lets the build
    # run; koko doesn't need the copies (Windows ships DirectML.dll).
    mkdir -p target/release/build/examples target/release/build/deps

    # espeak-ng's compat headers guard `#if __has_include_next(<x>)` with
    # `#ifndef __has_include_next`, which defines a fallback for MSVC. MSVC
    # 19.52 (windows-latest from 2026-11) reports the name as defined but
    # can't evaluate it in C, so every source that includes them fails with
    # C7780. MSVC has no include_next anyway: make those tests a plain 0 in
    # the crate's source before its build script copies it out.
    if [[ "$TARGET" == *-windows-msvc ]]; then
        cargo fetch 2>&1
        cargo_home="${CARGO_HOME:-$HOME/.cargo}"
        if command -v cygpath >/dev/null 2>&1; then cargo_home=$(cygpath -u "$cargo_home"); fi
        patched=0
        while IFS= read -r header; do
            sed -E -i '/^#[[:space:]]*(el)?if/ s/__has_include_next[[:space:]]*\([^)]*\)/0/g' "$header"
            patched=$((patched + 1))
        done < <(grep -rlE '^#[[:space:]]*(el)?if.*__has_include_next' \
            "$cargo_home"/registry/src/*/espeak-rs-sys-*/ 2>/dev/null)
        echo "   Patched __has_include_next out of $patched espeak-ng header(s)."
    fi

    cargo build --release --bin koko 2>&1

    # The crates koko was just built from, with their licence texts, for
    # Settings → About → Licences (scripts/build-licences.mjs reads the list).
    # Only this resolve knows them: the lock file was made fresh above. Node
    # on Windows wants Windows paths, not Git Bash's.
    winpath() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else echo "$1"; fi; }
    node "$(winpath "$SCRIPT_DIR/crate-licences.mjs")" "$(winpath "$KOKO_SRC/Cargo.toml")" koko \
        "$TARGET" "$(winpath "$BINARIES_DIR/koko-crates.json")"

    # Restore original Cargo.toml
    mv kokoros/Cargo.toml.bak kokoros/Cargo.toml

    cp target/release/koko${EXT} "$KOKO_BIN"
    chmod +x "$KOKO_BIN"

    # Bundle koko's dynamically-linked shared libraries (e.g. libsonic from espeak-ng)
    mkdir -p "$BINARIES_DIR/libs"
    if command -v ldd >/dev/null 2>&1; then
        ldd "$KOKO_BIN" 2>/dev/null | grep -v "linux-vdso\|ld-linux\|libc\.so\|libm\.so\|libdl\|libpthread\|librt\|libgcc_s\|libstdc++" | \
            awk '/=>/ {print $3}' | while read lib; do
            libname=$(basename "$lib")
            # Only copy libs not already bundled and not standard system libs
            if [ -f "$lib" ] && [ ! -f "$BINARIES_DIR/libs/$libname" ]; then
                case "$libname" in
                    libsonic*|libpcaudio*|libespeak*)
                        cp "$lib" "$BINARIES_DIR/libs/"
                        echo "   Bundled koko dep: $libname"
                        ;;
                esac
            fi
        done
    fi

    # Bundle espeak-ng-data (required for text phonemization at runtime).
    # espeak-rs-sys bakes the build-time path into the binary, so we must
    # ship the data and set ESPEAK_DATA_PATH at launch.
    # We need top-level files + the lang/ subdirectory (~13.5 MB total).
    # The espeak-rs-sys build output is under target/release/build/espeak-rs-sys-*/out/share/espeak-ng-data
    ESPEAK_BUILD_DATA=$(find target/release/build -type d -name "espeak-ng-data" 2>/dev/null | grep -i "share" | head -1)
    if [ -z "$ESPEAK_BUILD_DATA" ]; then
        ESPEAK_BUILD_DATA=$(find target/release/build -type d -name "espeak-ng-data" 2>/dev/null | head -1)
    fi
    ESPEAK_DEST="$BINARIES_DIR/espeak-ng-data"
    ESPEAK_SRC=""
    if [ -n "$ESPEAK_BUILD_DATA" ] && [ -d "$ESPEAK_BUILD_DATA" ]; then
        ESPEAK_SRC="$ESPEAK_BUILD_DATA"
    elif [ -d /usr/share/espeak-ng-data ]; then
        ESPEAK_SRC="/usr/share/espeak-ng-data"
    fi
    if [ -n "$ESPEAK_SRC" ]; then
        echo "   Bundling espeak-ng-data from $ESPEAK_SRC..."
        rm -rf "$ESPEAK_DEST"
        mkdir -p "$ESPEAK_DEST"
        # Copy top-level files (dict files, phontab, intonations)
        find "$ESPEAK_SRC" -maxdepth 1 -type f -exec cp {} "$ESPEAK_DEST/" \;
        # Copy lang/ subdirectory (needed for language identification)
        if [ -d "$ESPEAK_SRC/lang" ]; then
            cp -r "$ESPEAK_SRC/lang" "$ESPEAK_DEST/lang"
        fi
    else
        echo "   WARN: espeak-ng-data not found — TTS phonemization may fail at runtime"
        echo "   Creating placeholder files so the Tauri resource globs don't break the build"
        mkdir -p "$ESPEAK_DEST/lang/placeholder"
        touch "$ESPEAK_DEST/.placeholder"
        touch "$ESPEAK_DEST/lang/.placeholder"
        touch "$ESPEAK_DEST/lang/placeholder/.placeholder"
    fi

    echo "   Built: $KOKO_BIN"
fi
echo

# ---- Linux rpaths ----
# CMake leaves its build directory in llama.cpp's and whisper.cpp's RUNPATH
# (/tmp/haruspex-sidecar-build/llama/bin:, trailing ':' and all), and the
# loader reads that before LD_LIBRARY_PATH: anyone who creates the directory
# could plant a libggml, and the empty entry means the current directory. Point
# every rpath at $ORIGIN instead, as build-media.sh does: binaries find libs/
# beside them (dev: src-tauri/binaries/) or in the installed resources
# (deb/rpm/AppImage: /usr/bin next to /usr/lib/Haruspex). Runs on every build,
# so a cached sidecar is fixed too. Only files that have an rpath are touched.
# shellcheck disable=SC2016 # $ORIGIN is for the dynamic linker, not the shell
case "$TARGET" in
    *-linux-*)
        if ! command -v patchelf >/dev/null 2>&1; then
            echo "ERROR: patchelf is required to fix the sidecars' rpaths (install it from your distro)"
            exit 1
        fi
        for f in "$LLAMA_BIN" "$WHISPER_BIN" "$KOKO_BIN"; do
            [ -f "$f" ] && [ -n "$(patchelf --print-rpath "$f" 2>/dev/null)" ] || continue
            patchelf --set-rpath '$ORIGIN/libs:$ORIGIN/../lib/Haruspex/binaries/libs' "$f"
        done
        for f in "$BINARIES_DIR"/libs/*.so*; do
            [ -f "$f" ] && [ -n "$(patchelf --print-rpath "$f" 2>/dev/null)" ] || continue
            patchelf --set-rpath '$ORIGIN' "$f"
        done
        "$SCRIPT_DIR/check-rpath.sh" "$LLAMA_BIN" "$WHISPER_BIN" "$KOKO_BIN" "$BINARIES_DIR/libs"
        ;;
esac
echo

# ---- Bundle MSVC runtime DLLs on Windows ----
case "$TARGET" in
    *-windows-msvc)
        echo ">> Bundling MSVC runtime DLLs..."
        mkdir -p "$BINARIES_DIR/libs"
        # Find the VC redist base directory (works with VS 2022 Build Tools and full VS).
        # VCToolsRedistDir env var points to e.g. .../Redist/MSVC/14.44.35207/
        MSVC_REDIST_BASE=""
        for base in \
            "$VCToolsRedistDir" \
            "C:/Program Files/Microsoft Visual Studio/2022/Enterprise/VC/Redist/MSVC" \
            "C:/Program Files/Microsoft Visual Studio/2022/Community/VC/Redist/MSVC" \
            "C:/Program Files/Microsoft Visual Studio/2022/BuildTools/VC/Redist/MSVC" \
            "C:/Program Files (x86)/Microsoft Visual Studio/2022/BuildTools/VC/Redist/MSVC"; do
            [ -z "$base" ] && continue
            if [ -d "$base/x64/Microsoft.VC143.CRT" ]; then
                MSVC_REDIST_BASE="$base/x64"
                break
            fi
            # Try globbing version subdirectories
            for ver_dir in "$base"/*/x64; do
                if [ -d "$ver_dir/Microsoft.VC143.CRT" ]; then
                    MSVC_REDIST_BASE="$ver_dir"
                    break 2
                fi
            done
        done

        if [ -n "$MSVC_REDIST_BASE" ]; then
            echo "   Found MSVC redist at: $MSVC_REDIST_BASE"
            # CRT DLLs are in Microsoft.VC143.CRT/
            for dll in msvcp140.dll vcruntime140.dll vcruntime140_1.dll; do
                src="$MSVC_REDIST_BASE/Microsoft.VC143.CRT/$dll"
                if [ -f "$src" ]; then
                    cp "$src" "$BINARIES_DIR/libs/"
                    echo "   Copied: $dll"
                fi
            done
            # OpenMP runtime is in Microsoft.VC143.OpenMP/
            if [ -f "$MSVC_REDIST_BASE/Microsoft.VC143.OpenMP/vcomp140.dll" ]; then
                cp "$MSVC_REDIST_BASE/Microsoft.VC143.OpenMP/vcomp140.dll" "$BINARIES_DIR/libs/"
                echo "   Copied: vcomp140.dll"
            fi
        else
            echo "   WARN: Could not find MSVC runtime DLLs to bundle"
        fi

        echo
        ;;
esac

# ---- Bundle external dylibs (macOS) ----
# Done after all sidecars are built so the function can see every dylib that
# landed in binaries/libs/ from each build.
case "$TARGET" in
    *-apple-darwin)
        echo ">> Bundling external (Homebrew) dylibs for macOS..."
        for sidecar_name in haruspex-llama-server haruspex-whisper-server haruspex-koko; do
            sidecar_path="$BINARIES_DIR/${sidecar_name}-${TARGET}"
            if [ -f "$sidecar_path" ]; then
                bundle_external_dylibs_macos "$sidecar_path"
            fi
        done
        echo
        ;;
esac

# ---- Download PDFium library ----
# Used by pdfium-render in the main app binary for high-quality PDF text
# extraction. Delegated to fetch-pdfium.sh (the single download path, shared
# with dev-setup.sh and the Makefile's ensure-pdfium target).
"$SCRIPT_DIR/fetch-pdfium.sh" --target "$TARGET"
echo

# ---- Summary ----
echo "========================================"
echo "  Sidecars built for $TARGET:"
for bin in "$BINARIES_DIR"/*-"$TARGET"*; do
    [ -f "$bin" ] && echo "    $(basename $bin) ($(du -h "$bin" | cut -f1))"
done
echo "========================================"
