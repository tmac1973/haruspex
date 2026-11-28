# Phase 06 — Model forms fill from, and write back to, saved servers

**Depends on:** 03, 04, 05 · **Enables:** 07

## Goal

Wherever a remote server and model are picked through `JobModelFields` (a
job's model, each chain stage, the Code tab's Session model dialog), picking a
server fills its key, and picking a model fills its saved context and vision
with a "Saved" tag. On save, a typed context or vision and a changed key are
written to the saved server, and the job or session stores blanks for them, so
it follows the saved server from then on (phase 04 resolves the blanks).

## Files touched

- `src/lib/components/jobs/JobModelFields.svelte` — server list with names,
  fills, "Saved" tag, probe recording.
- `src/lib/agent/jobs/jobModelForm.ts` (+ test) — `writeBackModelForm(form)`
  and storing blanks.
- `src/lib/code/backends.ts` (+ test) — `backendFromModelForm` stores blanks
  for context, vision and key when the server is saved.
- `src/lib/components/code/CodeModelPicker.svelte` — call
  `writeBackModelForm` before `setBackend`.
- Job editor save path (`src/lib/components/jobs/JobEditor.svelte` and the
  chain-stage save in `src/lib/agent/jobs/chainModel.ts`) — call
  `writeBackModelForm` for each model form before saving.
- `src/lib/components/jobs/JobModelFields.test.ts` — new.
- Guide: the jobs page and `docs/guide/code.md` (Session model) — the
  "Saved" tag and that a typed size is remembered for every job and session on
  that model.

## Steps

1. Server dropdown: options from `listServers(cfg)` labelled
   `serverLabel(s) · host`, plus this form's own URL if it isn't saved, plus
   "Another server…" (free entry, as today's URL field). OpenRouter stays its
   own source.
2. Filling is display only: the saved values are shown, never copied into
   `form`. The form tracks three touched flags, `keyTouched`, `contextTouched`
   and `visionTouched`, set only when the user changes that control. Loading a
   form from an existing job or session sets none of them.
   - Key: the picker's `selectedId` is `form.apiKeyId ?? server?.apiKeyId ??
null`; `form.apiKeyId` stays null until the user picks a key.
   - When the user changes the server, `form.apiKeyId`, the legacy inline
     `form.apiKey`, `form.contextSize` and `form.vision` reset to null / `''` /
     `''` / `'auto'` and all touched flags clear: values that belonged to the
     old server don't carry over.
   - When the user changes the model on the same server, `form.contextSize`
     and `form.vision` reset to `''` / `'auto'` and `contextTouched` /
     `visionTouched` clear, for the same reason; the key belongs to the server
     and stays.
3. Context (on model change, and on open with a server and model set): when
   `form.contextSize === ''`, the field shows `modelFacts(...).contextSize` as
   its value with the "Saved" tag (`title`: "Typed by you on <date>" or
   "Reported by the server on <date>", then "Settings → Inference → Saved
   servers"), while `form.contextSize` stays `''`. Typing sets
   `contextTouched`, writes `form.contextSize` and drops the tag. Vision:
   `form.vision` stays `'auto'`; the select's auto option reads "Saved: yes"
   or "Saved: no" when a saved value exists.
4. Probes: the form-open probe records `'auto-probe'` facts for every model it
   returns; the Probe button records `'pressed-probe'`. Recording a probe for an
   unsaved URL `upsertServer`s it.
5. `writeBackModelForm(form)` in `jobModelForm.ts`, for `source === 'remote'`
   with a URL:
   - `upsertServer(url)`;
   - if `keyTouched`, `setServerKey(url, form.apiKeyId)` (null, "No API
     key", clears the server's key: one server has one key), and the form's
     `apiKeyId` becomes null;
   - if `contextTouched` and `contextSize` is a number,
     `recordFacts(url, modelId, { contextSize }, 'manual')`, and the form's
     `contextSize` becomes `''`;
   - if `visionTouched` and vision is `'yes'`/`'no'`,
     `recordFacts(… { vision }, 'manual')`, and the form's `vision` becomes
     `'auto'`.
     A field the user didn't touch is saved as the form holds it: the job's or
     session's stored value, or blank if a server change in this edit reset it
     (Step 2). So an old job re-saved on the same server keeps its own context,
     vision and key, and a re-save never moves them onto the server; an old job
     moved to another server stores blanks and follows the new server.
6. `modelColumnsFromForm` / `backendFromModelForm` then store the form as
   `writeBackModelForm` returned it.
7. Guide pages.

## Build gate

`npm run check`, `npm run lint`, `npm run test`, `npm run format:check`.

## Test plan

- `jobModelForm.test.ts`: `writeBackModelForm` writes a typed size as manual
  and stores a blank; a touched key sets the server key, a touched "No API
  key" clears it; an untouched saved value is not re-written; an existing
  job's stored context, vision and key survive a re-save on the same server;
  the same job saved on a different server stores blanks, including no
  inline key; the same job saved with a different model on the same server
  keeps its key but stores a blank context and vision;
  OpenRouter and Settings sources are left alone.
- `JobModelFields` test: picking a saved server fills the key; picking a model
  shows the saved size with the tag; typing removes the tag; Probe records
  pressed-probe facts.
- `backends.test.ts`: a session model from a saved server stores no context,
  vision or key.
- Manual: the overview's primary flow, end to end — type MiniMax's size once in
  the Session model dialog; it appears tagged in a job's model fields and a
  chain stage; the job runs with it.

## Commit

`feat(jobs): model pickers fill from saved servers and remember what you type`

## Rollback

Revert the PR. Jobs and sessions saved meanwhile with blanks still resolve
through phase 04, so they keep using the saved values.
