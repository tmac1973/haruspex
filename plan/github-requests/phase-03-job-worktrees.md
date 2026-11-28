# Phase 03 — Per-request worktrees for jobs

**Depends on:** nothing · **Enables:** 04 (investigate runs in a worktree), 07,
08 and 09 (fix runs and pushes from one)

## Goal

Let a job make a fresh git worktree of a checkout at the default branch's tip,
with the checkout's dependency folders linked in, run a model turn in it, and
remove it afterwards. Today only Code sessions and subtasks make worktrees, and
`runJobTurn` always runs in `job.working_dir`.

## Files touched

- `src-tauri/src/code_tools/job_worktree.rs` (new) — create, branch, remove.
- `src-tauri/src/code_tools/subtask_git.rs` — make `link_dependencies`,
  `reserve` and `require_git` `pub(crate)` so the new module reuses them.
- `src-tauri/src/code_tools/mod.rs`, `src-tauri/src/lib.rs` — module and
  command registration.
- `src/lib/code/jobWorktree.ts` (new) — TS wrappers.
- `src/lib/agent/jobs/types/types.ts` — `runJobTurn`'s options accept an
  optional `workingDir` override.
- `src/lib/agent/jobs/runner.svelte.ts` — pass the override through (L225).
- Tests: `job_worktree.rs` unit tests with a temp repo; `runner` test for the
  override.

## Steps

1. `job_worktree_create(checkout, key)`:
   - `git fetch origin` in the checkout (the user's own credentials; on
     failure, continue from the local `origin/HEAD` and return a warning).
   - Resolve the default branch from `refs/remotes/origin/HEAD`; when that ref
     is missing, use `origin/main`, then `origin/master`; when neither exists,
     return an error.
   - If the target path already exists and `git worktree list --porcelain`
     lists it (a run that stopped mid-way), remove it with the step 3 removal
     first. If it exists and isn't a worktree, return an error.
   - Make a detached worktree at `<checkout-parent>/<repo-dir>-worktrees/haruspex-<key>`
     (same parent as `worktrees_dir` in `git.rs:654`) from `origin/<default>`.
   - Link dependency folders with `link_dependencies`.
   - List branch names, without the `origin/` prefix, of
     `refs/remotes/origin/haruspex/*` after the fetch, and the `haruspex/*`
     branches checked out in any worktree of the checkout.
   - Return `{ path, base_commit, default_branch, remote_haruspex_branches,
     local_haruspex_branches, warning }`. `warning` is null unless the fetch
     failed.
2. `job_worktree_branch(path, branch, from)` — `git checkout -B <branch> <from>`
   inside the worktree. Refuses any branch not matching
   `^haruspex/issue-[0-9]+(-[0-9]+)?$`. `from` is `origin/<default>` or, for a follow-up
   fix, `origin/<branch>`.
3. `job_worktree_remove(path)` — remove the dependency links, then `git
   worktree remove --force`, then `git worktree prune` in the checkout. Refuses
   a path whose last component does not start with `haruspex-`.
4. `key` is `<repo-name>-<issue>-<request id>`, made filesystem-safe.
5. `runJobTurn(opts)` gets `workingDir?: string`. When set, the runner uses it
   instead of `job.working_dir`. The `canStart` same-folder rule
   (`runner.svelte.ts:841`) keeps using `job.working_dir`, so two requests on
   different issues of one repo can run in parallel worktrees while the job
   itself still runs once at a time.
6. Run `./scripts/export-ipc-types.sh`.

## Build gate

```bash
(cd src-tauri && cargo fmt -- --check && cargo clippy && cargo test job_worktree)
npm run check && npm run lint && npm run test -- runner jobWorktree
```

## Test plan

- Rust, on a temp repo with a bare `origin`: create makes a detached worktree
  at origin's tip with `node_modules` linked; branch refuses `main` and
  `haruspex/other` and accepts `haruspex/issue-7-12`; create lists a
  remote `haruspex/issue-7` branch as `haruspex/issue-7`, and a branch held by
  another worktree in `local_haruspex_branches`; create over a left-over
  worktree at the same path replaces it; a repo without `origin/HEAD` falls
  back to `origin/main`; remove refuses a path outside the naming rule and leaves
  the checkout's own `node_modules` intact.
- Fetch failure (no remote reachable) still creates from the local ref and
  returns the warning.
- Runner test: a turn with `workingDir` set runs its tools there.

## Commit

`feat(jobs): per-request git worktrees and a working-dir override for job turns`

## Rollback

Revert the commit. The override is optional and unused by existing job types;
leftover `haruspex-*` worktrees can be removed with `git worktree remove`.
