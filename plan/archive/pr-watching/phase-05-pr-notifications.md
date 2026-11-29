# Phase 05 — Desktop notifications for PR events

**Depends on:** 03, 04 · **Enables:** 07 (Auto-fix's "gave up" and "waiting
for approval" notifications use the same helper).

## As built

- `needsYouHandled` isn't here: a stub that always says false is dead code,
  and lint refuses its unused arguments. Phase 07 adds it to
  `notification()` in `prNotify.ts`, and skips the needs-you kinds when it
  says true.
- The throttle key is session, PR number and event kind.
- The showcase card's example now includes the notification.

## Goal

Tell the user when a watched PR merges or closes, when all its checks pass, and
when something needs them (a failed check, a conflict or a comment). Auto-fix
doesn't exist yet, so in this phase every needs-you event notifies. Phase 07
then stops these when Auto-fix handles the event.

## Files touched

- `src/lib/code/prNotify.ts` — new. Turns a `code-pr-event` into a
  notification.
- `src/routes/+layout.svelte` — start the listener in the main window only,
  beside `startScheduler` (about l.482-496).
- `docs/guide/code-prs.md` — a "Get told when it changes" section, and drop
  the "doesn't send notifications yet" line from "What it doesn't do".

## Steps

1. `startPrNotifications()` listens for `code-pr-event` in the main window. A
   PR event belongs to one session, but notifications must not repeat in
   detached windows, so only the main window shows them.
2. Map each event to `notify(title, body)` from `src/lib/notify.ts`. The title
   is `#123 <PR title, cut to 60 characters>`:
   - `Merged` → "Merged."
   - `Closed` → "Closed without merging."
   - `ChecksPassed` → "All checks passed."
   - `ChecksFailed` → "Failed: <first check name>" plus "and N more" when
     there are more.
   - `Conflict` → "Has a merge conflict."
   - `Comments` → "<author>: <first line of the first comment, cut to 80
     characters>", plus "and N more".
3. Export `needsYouHandled(row: CodeSessionPr, event: PrEvent): boolean`,
   fed the `row` from the event payload (phase 03). It returns `false` for
   now. `ChecksFailed`, `Conflict` and `Comments` notify only when it
   returns `false`. Phase 07 makes it return `true` when Auto-fix is on and
   available for that PR.
4. Throttle: at most one notification per PR per event kind per 60 s, so a
   flapping check doesn't flood the desktop.
5. No setting. The feature gates its own notifications, like the other
   callers of `notify`, and the user turns notifications off in the desktop's
   own settings.

## Build gate

`npm run check`, `npm run lint`, `npm run format:check`, `npm run test`,
`node scripts/guide-check.mjs`.

## Test plan

- Unit tests in `src/lib/code/prNotify.test.ts` with a mocked `notify`: each
  event kind gives the expected title and body; the 60 s throttle drops the
  second of two `ChecksFailed` events and allows a `Merged` straight after;
  a stubbed `needsYouHandled` returning `true` stops the needs-you kinds only.
- By hand: with the window hidden to the tray, a failing push shows "Failed:
  …", and the fixed push shows "All checks passed."

## Commit

`feat(code): notify when a watched pull request changes`

## Rollback

Revert the commit. Watching and the badge keep working; only the
notifications stop.
