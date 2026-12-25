# Phase 06 — Replies written to be heard

**Depends on:** nothing · **Enables:** 07, 08, 10

## Goal
A turn can be marked as spoken, and the model then answers for the ear: short, plain sentences,
with code, tables and long detail left on screen. A turn that was cancelled also says so, which
spoken failure messages need.

## Files touched
- `src-tauri/crates/haruspex-core/src/prompts/spoken.rs`: `SPOKEN_REPLY_HINT` and
  `push_spoken_hint(&mut String, spoken: bool)`; exported from `prompts/mod.rs`.
- `src-tauri/crates/haruspex-core/src/chat/turn.rs`: `spoken: Option<bool>` on
  `ChatSendTurnRequest`, and through the notebook send, which takes a `NotebookMessage`
  (`content`, `spoken`) in place of the content alone.
- `src-tauri/crates/haruspex-core/src/shell/turn.rs`, `src-tauri/crates/haruspex-core/src/code/turn.rs`:
  the same field on `ShellSendTurnRequest` and `CodeSendTurnRequest`.
- `src-tauri/src/rpc_manifest.rs`, `src-tauri/src/chat_commands.rs`,
  `src-tauri/crates/haruspex-core/src/http_api/rpc_notebooks.rs`: `spoken` on `NotebookChatSendArgs`.
- `src-tauri/crates/haruspex-core/src/http_api/rpc_dispatch.rs`: `spoken` on the web API's own
  `ChatSendArgs`, which would drop it otherwise. Only an owner's is used, since a guest has no
  conversation mode.
- `src-tauri/crates/haruspex-core/src/events/types.rs`, `src/agent/loop_driver.rs`, `src/core.rs` and
  `src/scope.rs` in that crate: `cancelled: bool` on `CoreEvent::TurnError`, from
  `InferenceError::is_cancelled` (`src/inference/errors.rs`).
- `src-tauri/crates/haruspex-core/tests/spoken_replies_integration.rs`: the test plan below.
- Generated types.

## Steps
1. The hint: "The user is talking to you and hears your reply read aloud. Answer in one to four
   short spoken sentences, the result first. No headings, lists, tables, links or markdown in
   what you say. When the answer needs code, a table or long detail, put it after the spoken part
   and say that it is on screen. Before a tool call that takes a while, say in a few words what
   you are about to do. If you didn't catch something, ask." Phase 07 adds its own "on screen"
   remark only when the reply was not written with this hint. Phase 08 adds a second wording, for
   people who have whole replies read.
2. Append it as the last section of the system prompt, after the summary of earlier turns that Chat,
   Shell and Code add there late (`DEEP_RESEARCH_HINT` goes in before that summary). Every turn of
   a conversation then has the same prompt, so the model server's prompt cache holds and replies
   start sooner. Only changing between typed and spoken turns costs one re-read, of what follows
   the system prompt.
3. Absent or `false` changes nothing: the prompt is byte for byte what it is today.
4. The stored user message is the words alone. The hint is never saved.
5. Each request keeps its other fields, so tools, step limits and thinking work as before.
6. `TurnError.cancelled` is true when the error is `InferenceError::Cancelled`, whoever cancelled.
   Its text can't tell: core words it several ways ("Turn cancelled", "Request cancelled").

## Build gate
From `src-tauri/`: fmt, clippy and `cargo test --workspace`; `./scripts/export-ipc-types.sh`
with no drift; `npm run check`, `npm run test`.

## Test plan
- For Chat, Notebook, Shell and Code: a spoken request's system prompt ends with the hint, and
  an unspoken one's equals today's.
- The saved conversation has no trace of the hint.
- A turn cancelled while queued, while streaming and between steps gives `cancelled: true`; a model
  server that refuses gives `false`.
- By API against Tim's usual model: "compare three laptops" with `spoken: true` starts with at
  most four plain sentences, any table after them. Try the default 9B once and note the result.
  - 2026-12-25, `hy4.1-flash`: both spoken replies start with three plain sentences and put the table
    after them. It first asks which laptops with `ask_user_question`, so phase 12 has to read that out.
  - The default 9B asks which laptops in two plain sentences. Once told, it starts with two and then
    speaks two short lists.
  - After "on screen", the models wrote 58 to 202 more words around and below the table. So speech
    stops where the first block starts (phase 07).

## Commit
`feat(core): let a turn ask for a reply written to be read aloud`

## Rollback
Revert the commit. The field is optional, so older clients are unaffected either way.
