#!/usr/bin/env bash
# Regenerate the committed TS types for IPC boundary structs (ts-rs),
# the IPC command-name constant, and the typed RPC wrapper module.
# Run after changing any #[ts(export)] struct, the command_groups! list in lib.rs, or
# rpc_manifest.rs; CI fails if any of these are stale.
set -euo pipefail
cd "$(dirname "$0")/.."

# From src-tauri, so cargo reads src-tauri/.cargo/config.toml: from the repo
# root it doesn't, and aws-lc-sys links a system AWS-LC that won't link.
(cd src-tauri && TS_RS_EXPORT_DIR="$OLDPWD/src/lib/ipc/gen" cargo test --workspace export_bindings)
node scripts/check-ipc.mjs --write
node scripts/gen-ipc-rpc.mjs
echo "IPC bindings and typed RPC wrappers regenerated."
