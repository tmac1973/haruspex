#!/usr/bin/env bash
# Regenerate the committed TS types for IPC boundary structs (ts-rs),
# the IPC command-name constant, and the typed RPC wrapper module.
# Run after changing any #[ts(export)] struct, generate_handler![], or
# rpc_manifest.rs; CI fails if any of these are stale.
set -euo pipefail
cd "$(dirname "$0")/.."

TS_RS_EXPORT_DIR="$PWD/src/lib/ipc/gen" cargo test --manifest-path src-tauri/Cargo.toml --workspace export_bindings
node scripts/check-ipc.mjs --write
node scripts/gen-ipc-rpc.mjs
echo "IPC bindings and typed RPC wrappers regenerated."
