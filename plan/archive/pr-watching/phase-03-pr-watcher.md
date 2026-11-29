# Phase 03 — Watch bound PRs in Rust

**Depends on:** 01, 02 · **Enables:** 04 (the badge listens for its events), 05
(notifications), 07 (Auto-fix events).

## As built

- `ChecksPassed` carries `head_sha` too, like the other check events.
- The row's `seen` stays `serde_json::Value` in the DB layer. `watch.rs`
  reads it as `WatchMemory` (`WatchMemory::from_row`), so `db/` doesn't
  depend on the watcher. `WatchMemory.started` marks the first poll after a
  bind, which records old comments without reporting them.
- The loop is split for testing. `poll_one` reads, saves and reports one
  PR. `poll_due(now, all)` runs the due ones (all of them on the catch-up
  round, or after a sleep) and returns the next wake. `run` is a thin loop
  around `poll_due`. The tests call `poll_due` with explicit times rather
  than a paused tokio clock, and a `PrSink` trait stands in for the Tauri
  events.
- `PrWatcher` is managed as `Arc<PrWatcher>`. `code_pr_poll_now` clears the
  row's `next_poll_at` and nudges the loop.
- An `Unknown` mergeable state keeps what was known before, so GitHub
  recomputing it never raises or clears a conflict.

## Goal

A Rust background loop that polls every bound, open PR on the schedule from the
overview, saves each snapshot, works out what changed, and emits one Tauri
event per change. It catches up once on start. With this phase alone, the
`code_session_prs` rows stay current and the events can be watched in
devtools.

## Files touched

- `src-tauri/src/code_tools/github_pr/watch.rs` — new. The loop, the
  schedule and the diff.
- `src-tauri/src/code_tools/github_pr/commands.rs` — add `code_pr_poll_now`.
- `src-tauri/src/lib.rs` — `.manage(PrWatcher::default())`, and start the loop
  in `setup` beside the camera watcher (about l.1087).
- `src-tauri/src/db/code_session_prs.rs` — add `open_code_session_prs`,
  `patch_code_session_pr` and `CodeSessionPrPatch` (moved here from
  phase 02), and type the `seen` column as `WatchMemory`.

## Steps

1. **Events.** `PrEvent` (`#[ts(export)]`, `tag = "kind"`):
   - `ChecksFailed { head_sha, checks: Vec<PrCheck> }`: checks that are
     Failure now and
     were not Failure on the same head SHA before.
   - `ChecksPassed`: every check is Success on the head SHA, at least one
     check exists, and the previous snapshot was not all-Success on that SHA.
   - `Conflict { head_sha }`: `mergeable` became Conflicting.
   `head_sha` is the snapshot's head SHA when the event was raised.
   - `Comments { comments: Vec<PrComment> }`: comments whose ids are not in
     `seen`, from any author other than the `PrAccess.login` recorded at bind
     time. Bot comments are included.
   - `Merged`, `Closed`.
   The Tauri event is `code-pr-event` with payload `{ sessionId, event, row }`,
   where `row` is the saved `CodeSessionPr` (its `snapshot` included), so a
   listener can read the switches without another call. Every poll that saves a snapshot also emits `code-pr-changed`
   with `{ sessionId, row }`, so a badge redraws even when no event fires.
2. **Memory.** `WatchMemory { head_sha, failed: Vec<String> /* check names */,
   all_passed: bool, conflicting: bool, comment_ids: Vec<String> /* last 500 */ }`,
   stored in `seen`. `diff(prev: &WatchMemory, now: &PrSnapshot, me: &str) ->
   (Vec<PrEvent>, WatchMemory)` is a pure function. On the first poll after a
   bind, `diff` records the current comments without raising `Comments`, so
   old comments never wake anyone. Failed checks and conflicts that already
   exist at bind time do raise their events.
3. **Schedule.** `next_delay(snapshot, quiet_since, now)`:
   - 60 s while any check is Pending, or within 10 minutes of a new head SHA.
   - 60 s while nothing has changed for less than 30 minutes.
   - 5 minutes after 30 quiet minutes.
   `quiet_since` resets to `now` on any event or new head SHA. The loop
   sleeps until the earliest `next_poll_at` over all open rows, capped at 60 s
   so new rows are picked up, then polls the rows that are due, at most four
   at once.
4. **One poll.** Read the row, get the session's place (phase 02), get a
   client with `factory(PrTarget { place, mcp_server: row.mcp_server_id })`,
   and call `snapshot` with the row's stored `via`. On `SignedOut` or
   `Unavailable`, re-run `via`, store the new value, and retry once. If both
   backends fail, store nothing, emit `code-pr-changed` with an `error` field
   (one sentence), and try again in 5 minutes. On success, `diff`, save
   `snapshot`, `seen`, `quiet_since` and `next_poll_at`, emit the events, and
   on `Merged` or `Closed` stop polling the row (`list_open` drops it).
5. **Catch-up on start.** At startup, every open row's `next_poll_at` is set to
   now. The first poll's `diff` against the stored `seen` produces whatever
   happened while the app was quit.
6. **Nudges.** `code_pr_poll_now(session_id)` sets the row's `next_poll_at` to
   now and wakes the loop through `PrWatcher.wake`. Phase 04 calls it on
   window focus and after a turn that pushed.
7. **Sleep.** The loop compares wall-clock time across each sleep, as the email
   watcher does (`integrations/email/watch.rs`). A gap longer than 2 minutes
   means the computer slept, and every open row is polled at once.
8. **`PrWatcher`** (managed state): `wake: tokio::sync::Notify` and `started:
   AtomicBool` (so `setup` starts the loop once). The loop gets its clients
   from the managed `PrApiFactory` (phase 01, step 5), so tests run it with a
   factory that returns a fake `PrApi`.

## Build gate

`cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo
test`; `npm run check`; the export script leaves no diff.

## Test plan

- `diff` unit tests: first poll with old comments raises no `Comments`; a new
  failure on the same SHA raises `ChecksFailed` once and not again on the next
  poll; a new head SHA with the same failure raises it again; all green after
  red raises `ChecksPassed` once; a new conflict raises `Conflict` once; own
  comments are ignored and bot comments are kept; merged raises `Merged`.
- `next_delay` unit tests for each band of the schedule.
- A loop test with a fake `PrApi` and a paused tokio clock: two rows, one
  pending and one quiet, are polled at 60 s and 5 min; `code_pr_poll_now`
  polls at once; a `SignedOut` from `gh` switches the row to MCP.
- By hand: bind a real PR, push a commit that fails a check, and watch
  `code-pr-event` arrive in the devtools console within about a minute.

## Commit

`feat(code): watch bound pull requests and emit their changes`

## Rollback

Revert the commit. The loop is the only thing that writes `snapshot` and `seen`
after a bind. Without it, rows keep their bind-time snapshot, and nothing reads
the events yet.
