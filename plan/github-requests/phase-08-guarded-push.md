# Phase 08 — Guarded push of a request branch

**Depends on:** 03 (the worktree and its `haruspex/issue-N` branch) ·
**Enables:** 09 (the fix pushes through it)

## Goal

One Rust command that pushes a worktree's `haruspex/issue-<N>` branch to
`origin` and nothing else, with the user's own git credentials. Nothing in the
app runs `git push` today.

## Files touched

- `src-tauri/src/code_tools/job_worktree.rs` — `job_worktree_push`.
- `src-tauri/src/lib.rs` — register it.
- `src/lib/code/jobWorktree.ts` — the wrapper.
- Tests in `job_worktree.rs`.

## Steps

1. `job_worktree_push(path, branch, issue, base_ref, repo)`. `base_ref` is the
   ref the branch was made from in phase 03 (`origin/<default>`, or
   `origin/<branch>` for a follow-up); `repo` is the job's listed `owner/name`.
   - Refuse unless `path` follows the phase 03 naming rule, `branch` equals
     `haruspex/issue-<issue>` or `haruspex/issue-<issue>-<n>`, and `git rev-parse --abbrev-ref HEAD` in the
     worktree is that branch.
   - Refuse if `origin`'s URL doesn't parse (with `code_checkout_find`'s
     parser) to `repo`.
   - Refuse if there are no commits in `base_ref..HEAD`, or if any of them
     touches a path under `.haruspex-request/`.
   - Run `git push origin HEAD:refs/heads/<branch>` with no `--force` and no
     `+` refspec. A non-fast-forward rejection returns `push_rejected`.
   - Runs outside the sandbox, as the user, with the normal environment, so
     SSH keys and credential helpers work. The model never calls it.
2. Return `{ pushed_commit, commit_subjects: string[] }` (`git log
   --format=%s base_ref..HEAD`, oldest first).
3. Run `./scripts/export-ipc-types.sh`.

## Build gate

```bash
(cd src-tauri && cargo fmt -- --check && cargo clippy && cargo test job_worktree)
./scripts/export-ipc-types.sh && git diff --exit-code src/lib/ipc/gen
```

## Test plan

- Temp repo with a bare `origin`: push of `haruspex/issue-7` succeeds; `main`,
  `haruspex/issue-8` from issue 7, a detached HEAD, a wrong `repo` and a
  commit touching `.haruspex-request/` are refused; a branch
  with no new commits is refused; a diverged remote branch returns
  `push_rejected` and the remote is unchanged.

## Commit

`feat(jobs): push a request worktree's haruspex/issue branch, and only that`

## Rollback

Revert the commit. Nothing calls it before phase 09.
