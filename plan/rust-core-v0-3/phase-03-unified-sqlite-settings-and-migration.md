# Phase 03 — Unified Versioned SQLite Settings, Migration & `settings.ts` Split (`A3`)

**Depends on:** Phase 02 · **Enables:** Phases 04–12

## Goal

Consolidate Haruspex's scattered settings stores (`localStorage` ↔ `webview-store.json` plus the 5 standalone Rust JSON files: `background.json`, `owner-clients.json`, `owner-tls.json`, `instance-id`, `created_files.json`) into a single schema-versioned SQLite `app_settings` table inside `haruspex-core`, with seamless automatic one-way migration and timestamped backups on first `0.3.x` startup. Simultaneously split the 2,719-line `src/lib/stores/settings.ts` into focused per-domain TypeScript modules backed by typed `rpc.settings_*` calls.

## Files touched

- `src-tauri/crates/haruspex-core/src/db/mod.rs` — add SQLite migration creating `app_settings (section TEXT PRIMARY KEY, schema_version INTEGER NOT NULL, payload TEXT NOT NULL, updated_at INTEGER NOT NULL)`.
- `src-tauri/crates/haruspex-core/src/settings/{mod.rs,sections.rs,migrate.rs}` (new) — typed `serde` + `ts-rs` structs per domain (`inference`, `ui`, `integrations`, `media`, `cameras`, `remote`, `code`, `shell`, `background`, `owner_clients`, `owner_tls`, `instance_identity`, `created_files`), monotonic `CURRENT_SCHEMA_VERSION = 1` (replacing permanent `*Defaulted`/`*Migrated` sentinel booleans), atomic per-section load/patch/save/reset, and one-way migrator from `webview-store.json` + legacy JSON files creating `<file>.pre-v03.<timestamp>.bak` backups.
- `src-tauri/src/settings_commands.rs` (new) — thin Tauri commands (`settings_load_all`, `settings_get_section`, `settings_update_section`, `settings_reset_defaults`) registered in `generate_handler!` and `src-tauri/src/rpc_manifest.rs`.
- `src-tauri/src/{background.rs,lib.rs}`, `src-tauri/src/owner/{clients,identity,tls}.rs`, `src-tauri/src/fs_tools/created.rs` — read/write through `haruspex_core::settings` instead of standalone JSON files.
- `src-tauri/src/webview_store.rs` — mark legacy write path deprecated (migrator reads it on startup; new settings writes go to SQLite via `rpc.settings_update_section`).
- `src/lib/stores/settings/{inference,ui,integrations,media,cameras,remote,code,shell,types,index}.ts` (new) — per-domain settings slices (≤ 350 lines each) synchronized with Rust SQLite via typed `rpc.settings_*`, keeping a reactive Svelte 5 subscriber snapshot.
- `src/lib/stores/settings.ts` — reduced to a thin facade re-exporting from `src/lib/stores/settings/` so existing UI imports continue working without a flag-day rewrite.
- `src/lib/ipc/commands.ts`, `src/lib/ipc/gen/*.ts`, `src/lib/ipc/rpc.ts` — regenerated via `scripts/export-ipc-types.sh`.
- `src-tauri/crates/haruspex-core/tests/settings_migration.rs` (new) — automated upgrade tests against real anonymized `0.2.x` `webview-store.json` and legacy JSON fixtures.

## Steps

1. Add the `app_settings` table migration in `haruspex-core::db::mod.rs` (`CREATE TABLE IF NOT EXISTS app_settings (section TEXT PRIMARY KEY, schema_version INTEGER NOT NULL, payload TEXT NOT NULL, updated_at INTEGER NOT NULL)`).
2. Define typed Rust structs with `#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]` and `Default` impls for every section in `haruspex-core::settings::sections`:
   - `inference` (backend mode, saved servers, remote model facts, local context size, `kvCacheQuant`, `allowSpillToSystemRam`, `visionProjectorInSystemRam`, `localParallelSlots`, `llamaServerExtraArgs`, `mtpEnabled`, response token caps, thinking/effort defaults, active local model filename)
   - `ui` (theme, accent, response format, lean mode, tool deferring, home/notebooks tabs, voice/audio device, speech model, startup notices)
   - `integrations` (email accounts, DAV accounts, MCP servers, Brave/SearXNG, search proxy, app proxy, API key metadata — secret values remain in OS keyring `secrets.rs`)
   - `media` (generation servers, image/video/upscaler/music model entries, video presets, TTS options)
   - `cameras` (camera configs and alert settings)
   - `remote` (owner API bind/access/trusted hosts, peers config, refused peers)
   - `code` (code custom system prompt, timeouts, step limits, helper defaults)
   - `shell` (shell selection, full-access default, step limits)
   - Rust-only operational sections: `background`, `owner_clients`, `owner_tls`, `instance_identity`, `created_files`.
3. Implement `haruspex-core::settings::migrate::migrate_legacy_files(data_dir, db)` running idempotently at startup before any store loads:
   - Checks if `app_settings` is already populated at `schema_version >= 1`; if so, skips cleanly.
   - Reads `webview-store.json` (`haruspex-settings` JSON string) and all 5 legacy JSON files when present, maps every field (including legacy `0.2.x` field fallbacks currently handled in `settings.ts` load), writes all sections inside a single SQLite transaction, and copies each source file to `<name>.pre-v03.<unix-ts>.bak` before marking migration complete.
4. Rewire `background.rs`, `owner/{clients,identity,tls}.rs`, and `created_files` in `src-tauri/src/` to read/write their respective `haruspex_core::settings` sections.
5. Register `settings_load_all`, `settings_get_section`, `settings_update_section`, and `settings_reset_defaults` in `src-tauri/src/lib.rs` and `src-tauri/src/rpc_manifest.rs`, and run `scripts/export-ipc-types.sh`.
6. Split `src/lib/stores/settings.ts` into domain modules under `src/lib/stores/settings/` (each ≤ 350 lines), initializing from `rpc.settings_load_all()` at app boot and persisting changes per section via `rpc.settings_update_section({ section, payload })` (and resetting via `rpc.settings_reset_defaults()`) instead of serializing all 142 fields to `localStorage`/`webview-store.json`. Retain `src/lib/stores/settings.ts` as a thin re-export barrel so all callers remain intact.
7. Add fixture-based migration tests covering: clean fresh install, `0.2.x` full `webview-store.json` + all 5 legacy JSON files, partial/corrupt legacy JSON fallback, idempotent re-run on second boot, and preservation of OS keyring key IDs.

## Build gate

- `scripts/export-ipc-types.sh` (zero drift)
- `cargo test --manifest-path src-tauri/Cargo.toml --workspace settings`
- `make check` (`lint`, `format:check`, `svelte-check`, `vitest`, `cargo fmt`, `cargo clippy -- -D warnings`, `cargo test`)

## Test plan

- Run `settings_migration.rs` against realistic `0.2.x` `webview-store.json` + 5 legacy JSON fixtures and assert 100% field parity, valid `.bak` backups created, and idempotent second boot.
- Run all existing `src/lib/stores/settings.test.ts` cases (124+ tests) against the split modules to guarantee zero regression in sampling profiles, reasoning effort validation, saved servers, and defaults.
- Manual desktop smoke test: boot over a copy of an existing `~/.local/share/com.haruspex.app`, verify all settings/saved servers/API key refs survive intact, toggle a setting, restart, and verify persistence from SQLite.

## Commit

`feat(settings): unify settings into versioned SQLite with 0.2.x migration and split settings.ts`

## Rollback

Because legacy JSON files are backed up (`*.pre-v03.*.bak`) and untouched on disk during migration, reverting restores `webview-store.json` + standalone JSON file reads without user data loss (renaming `.bak` files back only if the user edited settings while testing `0.3.x`).
