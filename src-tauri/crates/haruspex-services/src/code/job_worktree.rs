//! Git worktrees for job requests: a fresh detached worktree of a checkout at
//! the tip of origin's default branch, for one request to work in and then
//! drop. A GitHub request investigates (and later fixes) an issue here, so the
//! user's own checkout, its branch and its uncommitted work are never touched.
//!
//! Worktrees live beside the checkout's other worktrees, in
//! `<repo>-worktrees/haruspex-<key>`, and borrow the checkout's ignored
//! dependency folders as links (see `subtask_git`). Only a folder named that
//! way is ever branched, pushed or removed here.
//!
//! [`job_worktree_push`] is the app's only `git push`. It sends one request
//! branch to origin, as the user with their own credentials, after checking
//! the branch, the remote and the commits; the model never calls it.

use super::checkout::github_repo;
use super::git::{
    has_work, locate, remove_empty_worktrees_dir, run, run_ok, worktrees_dir, Place, GIT_TIMEOUT,
    WORKTREE_TIMEOUT,
};
use super::subtask_git::{
    link_dependencies, links_at, locate_repo, remove_link, require_git, DEPENDENCY_DIRS,
};
use serde::Serialize;
use std::time::Duration;

/// What every job worktree's folder name starts with.
const PREFIX: &str = "haruspex-";
/// A fetch over a slow link; past this the worktree starts from what is
/// already fetched.
const FETCH_TIMEOUT: Duration = Duration::from_secs(120);
/// Request branches: `haruspex/issue-<n>` or `haruspex/issue-<n>-<m>`.
const BRANCH_PREFIX: &str = "haruspex/issue-";
/// A push over a slow link, hooks included.
const PUSH_TIMEOUT: Duration = Duration::from_secs(300);
/// Where a request's notes live in its worktree; never pushed.
const REQUEST_DIR: &str = ".haruspex-request";
/// What a push's error starts with when origin refused it as not a
/// fast-forward.
pub const PUSH_REJECTED: &str = "push_rejected";

/// A request's worktree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct JobWorktree {
    /// The worktree's top folder.
    pub path: String,
    /// The commit it starts from: origin's default branch after the fetch.
    pub base_commit: String,
    /// Origin's default branch, without `origin/`.
    pub default_branch: String,
    /// The dependency folders linked in, by name.
    pub linked: Vec<String>,
    /// `haruspex/*` branches on origin (as last fetched), without `origin/`.
    pub remote_haruspex_branches: Vec<String>,
    /// `haruspex/*` branches in use here: checked out in a worktree of the
    /// checkout, or with commits that aren't on origin.
    pub local_haruspex_branches: Vec<String>,
    /// Why the fetch failed, when it did; the worktree then starts from the
    /// last fetched tip. Null otherwise.
    pub warning: Option<String>,
}

/// What [`job_worktree_push`] sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct JobWorktreePush {
    /// The commit origin's branch now points at.
    pub pushed_commit: String,
    /// The subjects of the commits from the base to it, oldest first. Empty
    /// when origin's branch was already there (a resumed follow-up).
    pub commit_subjects: Vec<String>,
}

/// A key names a folder: letters, digits, `.`, `-` and `_`, not leading with
/// a dot or a dash.
fn check_key(key: &str) -> Result<(), String> {
    let ok = !key.is_empty()
        && key.len() <= 100
        && !key.starts_with(['.', '-'])
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(())
    } else {
        Err(format!("\"{key}\" is not a valid worktree key."))
    }
}

/// Is `branch` a request branch, `haruspex/issue-<n>[-<m>]`?
fn is_request_branch(branch: &str) -> bool {
    let Some(rest) = branch.strip_prefix(BRANCH_PREFIX) else {
        return false;
    };
    let mut parts = rest.split('-');
    let digits =
        |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let first = parts.next();
    let second = parts.next();
    digits(first) && (second.is_none() || digits(second)) && parts.next().is_none()
}

/// Is `branch` a request branch for `issue`: `haruspex/issue-<issue>` or
/// `haruspex/issue-<issue>-<m>`?
fn is_branch_for(branch: &str, issue: u64) -> bool {
    let own = format!("{BRANCH_PREFIX}{issue}");
    is_request_branch(branch)
        && (branch == own || branch.strip_prefix(&format!("{own}-")).is_some())
}

/// `origin/<name>` with a plain branch name, so it can't be read as an option
/// or reach outside origin's refs.
fn check_start(from: &str) -> Result<(), String> {
    let ok = from.strip_prefix("origin/").is_some_and(|name| {
        !name.is_empty()
            && !name.starts_with(['-', '/', '.'])
            && !name.ends_with(['/', '.'])
            && !name.contains("..")
            && !name.contains("//")
            && !name.ends_with(".lock")
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
    });
    if ok {
        Ok(())
    } else {
        Err(format!("\"{from}\" is not a branch of origin."))
    }
}

/// `path` is named like a job worktree: `<repo>-worktrees/haruspex-<key>`.
fn check_job_path(place: &Place, path: &str) -> Result<(), String> {
    let named = place
        .file_name(path)
        .is_some_and(|n| n.strip_prefix(PREFIX).is_some_and(|k| check_key(k).is_ok()));
    let beside = place
        .parent(path)
        .and_then(|p| place.file_name(&p))
        .is_some_and(|n| n.ends_with("-worktrees"));
    if named && beside {
        Ok(())
    } else {
        Err(format!("{path} is not a job worktree."))
    }
}

/// One entry of `git worktree list --porcelain`.
struct Listed {
    path: String,
    /// The checked-out branch, without `refs/heads/`; none when detached.
    branch: Option<String>,
}

async fn worktree_list(place: &Place, top: &str) -> Result<Vec<Listed>, String> {
    let out = run_ok(
        place,
        top,
        &["worktree", "list", "--porcelain"],
        GIT_TIMEOUT,
        false,
    )
    .await?;
    let mut listed: Vec<Listed> = Vec::new();
    for line in out.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            listed.push(Listed {
                path: path.to_string(),
                branch: None,
            });
        } else if let Some(branch) = line.strip_prefix("branch refs/heads/") {
            if let Some(last) = listed.last_mut() {
                last.branch = Some(branch.to_string());
            }
        }
    }
    Ok(listed)
}

async fn has_ref(place: &Place, top: &str, r: &str) -> bool {
    let spec = format!("{r}^{{commit}}");
    run(
        place,
        top,
        &["rev-parse", "--verify", "--quiet", &spec],
        GIT_TIMEOUT,
        false,
    )
    .await
    .is_ok_and(|o| o.ok)
}

/// Origin's default branch: `origin/HEAD`'s target, else `main`, else `master`.
async fn default_branch(place: &Place, top: &str) -> Result<String, String> {
    let head = run(
        place,
        top,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
        GIT_TIMEOUT,
        false,
    )
    .await?;
    if head.ok {
        if let Some(name) = head.stdout.trim().strip_prefix("refs/remotes/origin/") {
            if has_ref(place, top, &format!("refs/remotes/origin/{name}")).await {
                return Ok(name.to_string());
            }
        }
    }
    for name in ["main", "master"] {
        if has_ref(place, top, &format!("refs/remotes/origin/{name}")).await {
            return Ok(name.to_string());
        }
    }
    Err(
        "origin has no default branch: there is no origin/HEAD, origin/main or origin/master."
            .to_string(),
    )
}

/// The `haruspex/*` branches origin had at the last fetch.
async fn remote_haruspex_branches(place: &Place, top: &str) -> Result<Vec<String>, String> {
    let out = run_ok(
        place,
        top,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/remotes/origin/haruspex/",
        ],
        GIT_TIMEOUT,
        false,
    )
    .await?;
    let mut names: Vec<String> = out
        .lines()
        .filter_map(|l| l.strip_prefix("refs/remotes/origin/"))
        .map(str::to_string)
        .collect();
    names.sort();
    Ok(names)
}

/// Has the local branch `branch` commits that no branch of origin has (as
/// last fetched)? False when there is no such branch.
async fn has_unpushed(place: &Place, top: &str, branch: &str) -> Result<bool, String> {
    let local = format!("refs/heads/{branch}");
    if !has_ref(place, top, &local).await {
        return Ok(false);
    }
    let args = [
        "rev-list",
        "--max-count=1",
        &local,
        "--not",
        "--remotes=origin",
    ];
    Ok(!lines(place, top, &args).await?.is_empty())
}

/// The `haruspex/*` branches that must not be moved: checked out in a
/// worktree, or with commits that aren't on origin.
async fn branches_in_use(place: &Place, top: &str) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = worktree_list(place, top)
        .await?
        .into_iter()
        .filter_map(|l| l.branch)
        .filter(|b| b.starts_with("haruspex/"))
        .collect();
    let args = [
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads/haruspex/",
    ];
    for name in lines(place, top, &args).await? {
        let name = name.trim_start_matches("refs/heads/");
        if !names.iter().any(|n| n == name) && has_unpushed(place, top, name).await? {
            names.push(name.to_string());
        }
    }
    names.sort();
    Ok(names)
}

/// [`job_worktree_create`] in `place`.
pub async fn create_in(place: &Place, checkout: &str, key: &str) -> Result<JobWorktree, String> {
    check_key(key)?;
    require_git(place).await?;
    let (top, common, _) = locate_repo(place, checkout).await?;

    // The user's own remote and credentials; a failure isn't fatal, since the
    // last fetch still has a tip to start from.
    let fetch_error = match run(
        place,
        &top,
        &["fetch", "--quiet", "origin"],
        FETCH_TIMEOUT,
        true,
    )
    .await
    {
        Ok(o) if o.ok => None,
        Ok(o) if o.stderr.is_empty() => Some("git fetch failed.".to_string()),
        Ok(o) => Some(o.stderr),
        Err(e) => Some(e),
    };
    let default_branch = default_branch(place, &top).await?;
    let base_commit = run_ok(
        place,
        &top,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/remotes/origin/{default_branch}^{{commit}}"),
        ],
        GIT_TIMEOUT,
        false,
    )
    .await?
    .trim()
    .to_string();

    let dir = worktrees_dir(place, &top, &common)?;
    let path = place.join(&dir, &format!("{PREFIX}{key}"));
    // A worktree whose folder was deleted would still block the name.
    run_ok(place, &top, &["worktree", "prune"], GIT_TIMEOUT, true).await?;
    if place.exists(&path) {
        let listed = worktree_list(place, &top).await?;
        if !listed.iter().any(|l| place.same(&l.path, &path)) {
            return Err(format!("{path} is in the way: it is not a worktree."));
        }
        // Left by a run that stopped part-way.
        remove_in(place, &path).await?;
    }

    place
        .create_dir_all(&dir)
        .map_err(|e| format!("Couldn't create {dir}: {e}"))?;
    if let Err(e) = run_ok(
        place,
        &top,
        &[
            "worktree",
            "add",
            "--detach",
            "--quiet",
            &path,
            &base_commit,
        ],
        WORKTREE_TIMEOUT,
        true,
    )
    .await
    {
        place.remove_empty_dir(&path);
        remove_empty_worktrees_dir(place, &path);
        return Err(e);
    }
    let path = place.canonical(&path);
    ignore_request_dir(place, &path)?;
    let linked = link_dependencies(place, &top, &path).await;

    let local_haruspex_branches = branches_in_use(place, &top).await?;
    Ok(JobWorktree {
        path,
        base_commit,
        warning: fetch_error.map(|e| {
            format!("Couldn't fetch from origin, so the worktree starts from the last fetched origin/{default_branch}: {e}")
        }),
        default_branch,
        linked,
        remote_haruspex_branches: remote_haruspex_branches(place, &top).await?,
        local_haruspex_branches,
    })
}

/// Make the worktree's `.haruspex-request/` ignore itself, so a run's
/// `git add -A` never stages the request's notes (the push refuses a branch
/// whose commits touch them). A `.gitignore` inside the folder, not
/// `info/exclude`, which every worktree of the checkout shares.
fn ignore_request_dir(place: &Place, top: &str) -> Result<(), String> {
    let dir = place.join(top, REQUEST_DIR);
    place
        .create_dir_all(&dir)
        .and_then(|()| std::fs::write(place.host_path(&place.join(&dir, ".gitignore")), "*\n"))
        .map_err(|e| format!("Couldn't write {dir}/.gitignore: {e}"))
}

/// The top of the job worktree at `path`, and the git folder it shares with
/// its repository, which git can remove it from; an error when `path` is not a linked worktree's top.
async fn worktree_and_common(place: &Place, path: &str) -> Result<(String, String), String> {
    match locate(place, path).await? {
        Some((top, common, git_dir)) if place.same(&top, path) && git_dir != common => {
            Ok((top, common))
        }
        _ => Err(format!("{path} is not a git worktree.")),
    }
}

/// The local name for the `n`th stand-in for `branch` (see [`branch_in`]).
fn stand_in(branch: &str, n: u32) -> String {
    format!("{branch}-local-{n}")
}

/// Is `head` the branch a request for `branch` works on: itself, or a
/// stand-in for it?
fn works_on(head: &str, branch: &str) -> bool {
    head == branch
        || head
            .strip_prefix(branch)
            .and_then(|rest| rest.strip_prefix("-local-"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// [`job_worktree_branch`] in `place`. A local `branch` that is in use (see
/// [`branches_in_use`]) stays as it is: the worktree then gets a stand-in,
/// `<branch>-local-<n>`, which [`push_in`] still pushes as `branch`.
pub async fn branch_in(place: &Place, path: &str, branch: &str, from: &str) -> Result<(), String> {
    check_job_path(place, path)?;
    if !is_request_branch(branch) {
        return Err(format!(
            "\"{branch}\" is not a request branch (haruspex/issue-<number>)."
        ));
    }
    check_start(from)?;
    require_git(place).await?;
    let (top, _) = worktree_and_common(place, path).await?;
    let start = format!("refs/remotes/{from}");
    if !has_ref(place, &top, &start).await {
        return Err(format!("{from} does not exist."));
    }
    let in_use = branches_in_use(place, &top).await?;
    let mut local = branch.to_string();
    let mut n = 0;
    while in_use.contains(&local) {
        n += 1;
        local = stand_in(branch, n);
    }
    // No upstream: a bare `git push` must never reach the branch it started from.
    run_ok(
        place,
        &top,
        &["checkout", "--quiet", "--no-track", "-B", &local, &start],
        GIT_TIMEOUT,
        true,
    )
    .await?;
    Ok(())
}

/// [`job_worktree_remove`] in `place`.
pub async fn remove_in(place: &Place, path: &str) -> Result<(), String> {
    check_job_path(place, path)?;
    if !place.exists(path) {
        remove_empty_worktrees_dir(place, path);
        return Ok(());
    }
    require_git(place).await?;
    let (_, common) = worktree_and_common(place, path).await?;
    // The links first, so nothing below can follow one into the real folder.
    for name in DEPENDENCY_DIRS {
        remove_link(place, &place.join(path, name)).await;
    }
    run_ok(
        place,
        &common,
        &["worktree", "remove", "--force", path],
        WORKTREE_TIMEOUT,
        true,
    )
    .await?;
    run_ok(place, &common, &["worktree", "prune"], GIT_TIMEOUT, true).await?;
    remove_empty_worktrees_dir(place, path);
    Ok(())
}

/// [`remove_in`], unless the worktree has work in it that would go too (see
/// [`has_work`]; the dependency links made with it don't count). False when
/// it was kept.
pub async fn remove_if_unused_in(place: &Place, path: &str) -> Result<bool, String> {
    check_job_path(place, path)?;
    if place.exists(path) {
        require_git(place).await?;
        if has_work(place, path, &links_at(place, path).await).await? {
            return Ok(false);
        }
    }
    remove_in(place, path).await?;
    Ok(true)
}

/// Every URL a push to origin goes to, after the user's URL rewrites.
async fn push_urls(place: &Place, top: &str) -> Result<Vec<String>, String> {
    let out = run_ok(
        place,
        top,
        &["remote", "get-url", "--push", "--all", "origin"],
        GIT_TIMEOUT,
        false,
    )
    .await
    .map_err(|e| format!("The worktree has no origin to push to: {e}"))?;
    Ok(out.lines().map(str::to_string).collect())
}

/// Does every one of `urls` name the GitHub repo `repo` (`owner/name`)?
fn all_name(urls: &[String], repo: &str) -> bool {
    let want = repo.trim().to_lowercase();
    !urls.is_empty()
        && urls
            .iter()
            .all(|u| github_repo(u).is_some_and(|have| have == want))
}

/// Git's stdout as lines, blank ones dropped.
async fn lines(place: &Place, top: &str, args: &[&str]) -> Result<Vec<String>, String> {
    let out = run_ok(place, top, args, GIT_TIMEOUT, false).await?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

/// What a push of `branch` would send: the checks on its commits since
/// `base_ref`, and their subjects. None when there is nothing new because
/// origin's branch is already at HEAD.
async fn commits_to_push(
    place: &Place,
    top: &str,
    branch: &str,
    base_ref: &str,
) -> Result<Option<Vec<String>>, String> {
    let base = format!("refs/remotes/{base_ref}");
    if !has_ref(place, top, &base).await {
        return Err(format!("{base_ref} does not exist."));
    }
    let ancestor = run(
        place,
        top,
        &["merge-base", "--is-ancestor", &base, "HEAD"],
        GIT_TIMEOUT,
        false,
    )
    .await?;
    if !ancestor.ok {
        return Err(format!("{branch} doesn't start from {base_ref}."));
    }
    let range = format!("{base}..HEAD");
    let commits = lines(place, top, &["rev-list", &range]).await?;
    if commits.is_empty() {
        // Pushing updates origin/<branch>, so a resumed follow-up finds
        // nothing between the two: it is already there.
        if base_ref.strip_prefix("origin/") == Some(branch) {
            return Ok(None);
        }
        return Err(format!("{branch} has no commits since {base_ref}."));
    }
    if !lines(place, top, &["rev-list", "--merges", &range])
        .await?
        .is_empty()
    {
        return Err(format!("{branch} has a merge commit since {base_ref}."));
    }
    let touched = lines(
        place,
        top,
        &[
            "log",
            "--no-renames",
            "--format=",
            "--name-only",
            &range,
            "--",
            REQUEST_DIR,
        ],
    )
    .await?;
    if !touched.is_empty() {
        return Err(format!(
            "A commit on {branch} changes {REQUEST_DIR}/, which is never pushed."
        ));
    }
    lines(place, top, &["log", "--reverse", "--format=%s", &range])
        .await
        .map(Some)
}

/// [`job_worktree_push`] in `place`.
pub async fn push_in(
    place: &Place,
    path: &str,
    branch: &str,
    issue: u64,
    base_ref: &str,
    repo: &str,
) -> Result<JobWorktreePush, String> {
    let names_repo = |urls: &[String]| all_name(urls, repo);
    push_checked(place, path, branch, issue, base_ref, repo, &names_repo).await
}

/// [`push_in`], with `origin_ok` deciding whether origin's push URLs are
/// `repo`'s (a test's origin is a local folder).
async fn push_checked(
    place: &Place,
    path: &str,
    branch: &str,
    issue: u64,
    base_ref: &str,
    repo: &str,
    origin_ok: &(dyn Fn(&[String]) -> bool + Sync),
) -> Result<JobWorktreePush, String> {
    check_job_path(place, path)?;
    if !is_branch_for(branch, issue) {
        return Err(format!(
            "\"{branch}\" is not a request branch for issue #{issue}."
        ));
    }
    check_start(base_ref)?;
    require_git(place).await?;
    let (top, _) = worktree_and_common(place, path).await?;
    let head = run_ok(
        place,
        &top,
        &["rev-parse", "--abbrev-ref", "HEAD"],
        GIT_TIMEOUT,
        false,
    )
    .await?;
    if !works_on(head.trim(), branch) {
        return Err(format!("The worktree is not on {branch}."));
    }
    if !origin_ok(&push_urls(place, &top).await?) {
        return Err(format!("origin is not github.com/{repo}."));
    }
    let subjects = commits_to_push(place, &top, branch, base_ref).await?;
    let pushed_commit = run_ok(place, &top, &["rev-parse", "HEAD"], GIT_TIMEOUT, false)
        .await?
        .trim()
        .to_string();
    let Some(commit_subjects) = subjects else {
        return Ok(JobWorktreePush {
            pushed_commit,
            commit_subjects: Vec::new(),
        });
    };
    // No `--force` and no `+`: origin takes a fast-forward or nothing. No
    // tags, no submodules, and no signed push, whatever the user's config says.
    let refspec = format!("HEAD:refs/heads/{branch}");
    let out = run(
        place,
        &top,
        &[
            "push",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--no-signed",
            "origin",
            &refspec,
        ],
        PUSH_TIMEOUT,
        true,
    )
    .await?;
    if !out.ok {
        let why = out.stderr;
        let rejected = ["[rejected]", "non-fast-forward", "fetch first"]
            .iter()
            .any(|m| why.contains(m));
        return Err(if rejected {
            format!("{PUSH_REJECTED}: {why}")
        } else if why.is_empty() {
            "git push failed.".to_string()
        } else {
            why
        });
    }
    Ok(JobWorktreePush {
        pushed_commit,
        commit_subjects,
    })
}

// --- the host core calls ---------------------------------------------------

/// The job worktrees core's GitHub requests pipeline asks for, on this
/// computer (no WSL: a job's checkout is a local path).
pub struct OsJobWorktreeHost;

#[async_trait::async_trait]
impl haruspex_core::job_worktree::JobWorktreeHost for OsJobWorktreeHost {
    async fn find_checkout(&self, repo: &str, roots: &[String]) -> Option<String> {
        let (repo, roots) = (repo.to_string(), roots.to_vec());
        tokio::task::spawn_blocking(move || super::checkout::find(&repo, &roots))
            .await
            .ok()
            .flatten()
    }

    async fn create(
        &self,
        checkout: &str,
        key: &str,
    ) -> Result<haruspex_core::job_worktree::JobWorktree, String> {
        let wt = create_in(&Place::new(None), checkout, key).await?;
        Ok(haruspex_core::job_worktree::JobWorktree {
            path: wt.path,
            default_branch: wt.default_branch,
            remote_haruspex_branches: wt.remote_haruspex_branches,
            local_haruspex_branches: wt.local_haruspex_branches,
            warning: wt.warning,
        })
    }

    async fn branch(&self, path: &str, branch: &str, from: &str) -> Result<(), String> {
        branch_in(&Place::new(None), path, branch, from).await
    }

    async fn push(
        &self,
        path: &str,
        branch: &str,
        issue: i64,
        base_ref: &str,
        repo: &str,
    ) -> Result<haruspex_core::job_worktree::JobWorktreePush, String> {
        let issue = u64::try_from(issue).map_err(|_| format!("{issue} is not an issue number"))?;
        let pushed = push_in(&Place::new(None), path, branch, issue, base_ref, repo).await?;
        Ok(haruspex_core::job_worktree::JobWorktreePush {
            commit_subjects: pushed.commit_subjects,
        })
    }

    async fn remove(&self, path: &str) -> Result<(), String> {
        remove_in(&Place::new(None), path).await
    }

    async fn remove_if_unused(&self, path: &str) -> Result<bool, String> {
        remove_if_unused_in(&Place::new(None), path).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{temp_dir, TestDir};
    use std::path::{Path, PathBuf};

    fn git_out(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn git(dir: &Path, args: &[&str]) {
        git_out(dir, args);
    }

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    struct Repo {
        _base: TestDir,
        base: PathBuf,
        /// Pushes to origin, as another machine would.
        seed: PathBuf,
        /// The user's checkout, cloned from origin, with `node_modules`.
        proj: PathBuf,
    }

    /// A bare `origin.git` with one commit on `main`, `seed` pushing to it,
    /// and `proj` cloned from it.
    fn repo(name: &str) -> Repo {
        let base_dir = temp_dir(name);
        let base = base_dir.to_path_buf();
        let origin = base.join("origin.git");
        let seed = base.join("seed");
        let proj = base.join("proj");
        std::fs::create_dir_all(&seed).unwrap();
        git(&base, &["init", "-q", "--bare", "-b", "main", &s(&origin)]);
        git(&seed, &["init", "-q", "-b", "main"]);
        std::fs::write(seed.join(".gitignore"), "node_modules/\n").unwrap();
        std::fs::write(seed.join("a.txt"), "one\n").unwrap();
        git(&seed, &["add", "."]);
        git(&seed, &["commit", "-q", "-m", "init"]);
        git(&seed, &["remote", "add", "origin", &s(&origin)]);
        git(&seed, &["push", "-q", "origin", "main"]);
        // A Windows git set to `autocrlf` would check files out as `two\r\n`.
        // Set at clone time, so the clone's own files match, and the job
        // worktrees share the config.
        git(
            &base,
            &[
                "clone",
                "-q",
                "-c",
                "core.autocrlf=false",
                &s(&origin),
                &s(&proj),
            ],
        );
        std::fs::create_dir_all(proj.join("node_modules/pkg")).unwrap();
        std::fs::write(proj.join("node_modules/pkg/index.js"), "x\n").unwrap();
        Repo {
            _base: base_dir,
            base,
            seed,
            proj,
        }
    }

    /// A second commit on origin's `main`, which `proj` hasn't fetched.
    fn advance_origin(r: &Repo) -> String {
        std::fs::write(r.seed.join("a.txt"), "two\n").unwrap();
        git(&r.seed, &["commit", "-q", "-am", "two"]);
        git(&r.seed, &["push", "-q", "origin", "main"]);
        git_out(&r.seed, &["rev-parse", "HEAD"])
    }

    async fn create(r: &Repo, key: &str) -> JobWorktree {
        create_in(&Place::Host, &s(&r.proj), key).await.unwrap()
    }

    #[tokio::test]
    async fn create_makes_a_detached_worktree_at_origins_fetched_tip() {
        let r = repo("jwt_create");
        let tip = advance_origin(&r);
        let wt = create(&r, "proj-7-1").await;

        let path = PathBuf::from(&wt.path);
        assert_eq!(path.file_name().unwrap(), "haruspex-proj-7-1");
        assert_eq!(
            path.parent().unwrap().file_name().unwrap(),
            "proj-worktrees"
        );
        assert_eq!(wt.base_commit, tip);
        assert_eq!(wt.default_branch, "main");
        assert_eq!(wt.warning, None);
        assert_eq!(git_out(&path, &["rev-parse", "HEAD"]), tip);
        assert_eq!(git_out(&path, &["branch", "--show-current"]), "");
        assert_eq!(
            std::fs::read_to_string(path.join("a.txt")).unwrap(),
            "two\n"
        );
        assert_eq!(wt.linked, vec!["node_modules".to_string()]);
        assert!(path.join("node_modules/pkg/index.js").exists());
        // The user's checkout keeps its branch and its old tip.
        assert_eq!(git_out(&r.proj, &["branch", "--show-current"]), "main");
        assert_ne!(git_out(&r.proj, &["rev-parse", "HEAD"]), tip);
    }

    #[tokio::test]
    async fn create_keeps_the_request_dir_out_of_commits() {
        let r = repo("jwt_request_dir");
        // Skip linking node_modules so `git add -A` matches the real coding run
        // on both Unix (symlink) and Windows (junction ignored by `.gitignore`).
        std::fs::remove_dir_all(r.proj.join("node_modules")).unwrap();
        let wt = create(&r, "proj-7-1").await;
        let path = PathBuf::from(&wt.path);
        branch_in(&Place::Host, &wt.path, "haruspex/issue-7", "origin/main")
            .await
            .unwrap();
        std::fs::write(path.join(".haruspex-request/plan.md"), "notes\n").unwrap();
        let status = |dir: &Path| git_out(dir, &["status", "--porcelain"]);
        assert_eq!(status(&path), "");
        std::fs::write(path.join("a.txt"), "fixed\n").unwrap();
        git(&path, &["add", "-A"]);
        git(&path, &["commit", "-q", "-m", "fix"]);
        assert_eq!(
            git_out(&path, &["show", "--name-only", "--format=", "HEAD"]),
            "a.txt"
        );
        // The user's checkout is untouched.
        assert!(!r.proj.join(".haruspex-request").exists());
        assert_eq!(status(&r.proj), "");
    }

    #[tokio::test]
    async fn create_lists_haruspex_branches_on_origin_and_in_worktrees() {
        let r = repo("jwt_branches");
        git(&r.seed, &["push", "-q", "origin", "main:haruspex/issue-7"]);
        git(&r.seed, &["push", "-q", "origin", "main:feature"]);
        let other = r.base.join("other");
        git(
            &r.proj,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "haruspex/issue-3",
                &s(&other),
            ],
        );
        let wt = create(&r, "proj-9-2").await;
        assert_eq!(wt.remote_haruspex_branches, vec!["haruspex/issue-7"]);
        assert_eq!(wt.local_haruspex_branches, vec!["haruspex/issue-3"]);
    }

    #[tokio::test]
    async fn create_replaces_a_left_over_worktree_of_the_same_name() {
        let r = repo("jwt_leftover");
        let first = create(&r, "proj-7-1").await;
        std::fs::write(PathBuf::from(&first.path).join("junk.txt"), "x").unwrap();
        branch_in(&Place::Host, &first.path, "haruspex/issue-7", "origin/main")
            .await
            .unwrap();

        let second = create(&r, "proj-7-1").await;
        let path = PathBuf::from(&second.path);
        assert_eq!(second.path, first.path);
        assert!(!path.join("junk.txt").exists());
        assert_eq!(git_out(&path, &["branch", "--show-current"]), "");
        // The left-over's branch is free again.
        assert!(second.local_haruspex_branches.is_empty());
    }

    #[tokio::test]
    async fn create_refuses_a_folder_in_the_way_that_is_not_a_worktree() {
        let r = repo("jwt_in_way");
        let path = r.base.join("proj-worktrees/haruspex-proj-1-1");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("mine.txt"), "keep").unwrap();
        let err = create_in(&Place::Host, &s(&r.proj), "proj-1-1")
            .await
            .unwrap_err();
        assert!(err.contains("in the way"), "{err}");
        assert!(path.join("mine.txt").exists());
    }

    #[tokio::test]
    async fn without_origin_head_create_falls_back_to_origin_main() {
        let r = repo("jwt_no_head");
        git(&r.proj, &["remote", "set-head", "origin", "-d"]);
        let wt = create(&r, "proj-2-1").await;
        assert_eq!(wt.default_branch, "main");
    }

    #[tokio::test]
    async fn a_failed_fetch_starts_from_the_last_fetched_tip_with_a_warning() {
        let r = repo("jwt_offline");
        let old = git_out(&r.proj, &["rev-parse", "origin/main"]);
        let gone = r.base.join("gone.git");
        git(&r.proj, &["remote", "set-url", "origin", &s(&gone)]);
        let wt = create(&r, "proj-3-1").await;
        assert_eq!(wt.base_commit, old);
        let warning = wt.warning.expect("a warning");
        assert!(
            warning.starts_with("Couldn't fetch from origin"),
            "{warning}"
        );
    }

    #[tokio::test]
    async fn branch_takes_only_request_branches_and_sets_no_upstream() {
        let r = repo("jwt_branch");
        let wt = create(&r, "proj-7-12").await;
        for bad in [
            "main",
            "haruspex/other",
            "haruspex/issue-",
            "haruspex/issue-7-x",
            "-b",
        ] {
            let err = branch_in(&Place::Host, &wt.path, bad, "origin/main")
                .await
                .unwrap_err();
            assert!(err.contains("not a request branch"), "{bad}: {err}");
        }
        for bad in ["main", "origin/-x", "origin/../x", "origin/a..b"] {
            assert!(
                branch_in(&Place::Host, &wt.path, "haruspex/issue-7", bad)
                    .await
                    .is_err(),
                "{bad}"
            );
        }
        let missing = branch_in(&Place::Host, &wt.path, "haruspex/issue-7", "origin/nope")
            .await
            .unwrap_err();
        assert!(missing.contains("does not exist"), "{missing}");

        branch_in(&Place::Host, &wt.path, "haruspex/issue-7-12", "origin/main")
            .await
            .unwrap();
        let path = PathBuf::from(&wt.path);
        assert_eq!(
            git_out(&path, &["branch", "--show-current"]),
            "haruspex/issue-7-12"
        );
        let upstream = std::process::Command::new("git")
            .arg("-C")
            .arg(&path)
            .args(["config", "branch.haruspex/issue-7-12.merge"])
            .output()
            .unwrap();
        assert!(!upstream.status.success(), "the branch has an upstream");
    }

    #[tokio::test]
    async fn branch_refuses_the_users_own_checkout() {
        let r = repo("jwt_branch_own");
        let err = branch_in(&Place::Host, &s(&r.proj), "haruspex/issue-1", "origin/main")
            .await
            .unwrap_err();
        assert!(err.contains("not a job worktree"), "{err}");
        assert_eq!(git_out(&r.proj, &["branch", "--show-current"]), "main");
    }

    #[tokio::test]
    async fn remove_drops_the_worktree_and_keeps_the_real_dependencies() {
        let r = repo("jwt_remove");
        let wt = create(&r, "proj-4-1").await;
        remove_in(&Place::Host, &wt.path).await.unwrap();
        assert!(!Path::new(&wt.path).exists());
        // The last one gone, `proj-worktrees` goes too.
        assert!(!r.base.join("proj-worktrees").exists());
        assert!(r.proj.join("node_modules/pkg/index.js").exists());
        assert!(!git_out(&r.proj, &["worktree", "list"]).contains("haruspex-"));
        // Removing it again is fine.
        remove_in(&Place::Host, &wt.path).await.unwrap();
    }

    #[tokio::test]
    async fn a_worktree_with_work_in_it_is_kept_and_its_branch_gets_a_stand_in() {
        let r = repo("jwt_used");
        let detach = |dir: &Path| git(dir, &["checkout", "-q", "--detach"]);
        // (what someone did there, whether it is still there)
        type Work<'a> = &'a dyn Fn(&Path);
        let works: [(&str, Work); 3] = [
            ("edit", &|dir| {
                std::fs::write(dir.join("a.txt"), "mine\n").unwrap()
            }),
            ("new-file", &|dir| {
                std::fs::write(dir.join("mine.txt"), "mine\n").unwrap()
            }),
            ("loose-commit", &|dir| {
                detach(dir);
                commit(dir, "mine.txt", "mine");
            }),
        ];
        for (key, work) in works {
            let branch = "haruspex/issue-7";
            let wt = on_branch(&r, key, branch, "origin/main").await;
            let path = PathBuf::from(&wt.path);
            work(&path);
            let before = git_out(&path, &["status", "--porcelain"]);
            assert!(!remove_if_unused_in(&Place::Host, &wt.path).await.unwrap());
            assert_eq!(git_out(&path, &["status", "--porcelain"]), before, "{key}");
            assert!(path.join("node_modules/pkg/index.js").exists());

            if key != "loose-commit" {
                let next = on_branch(&r, "next", branch, "origin/main").await;
                assert_eq!(
                    git_out(Path::new(&next.path), &["branch", "--show-current"]),
                    "haruspex/issue-7-local-1"
                );
                remove_in(&Place::Host, &next.path).await.unwrap();
            }
            remove_in(&Place::Host, &wt.path).await.unwrap();
        }
    }

    /// The dependency links and the request's notes are Haruspex's own, and
    /// commits on a branch outlive the worktree.
    #[tokio::test]
    async fn a_worktree_with_no_work_in_it_is_removed() {
        let r = repo("jwt_unused");
        let branch = "haruspex/issue-7";
        let wt = on_branch(&r, "proj-7-1", branch, "origin/main").await;
        let path = PathBuf::from(&wt.path);
        assert!(path.join("node_modules/pkg/index.js").exists());
        std::fs::write(path.join(REQUEST_DIR).join("plan.md"), "plan\n").unwrap();
        commit(&path, "a.txt", "fix");
        assert!(remove_if_unused_in(&Place::Host, &wt.path).await.unwrap());
        assert!(!path.exists());
        assert!(r.proj.join("node_modules/pkg/index.js").exists());
        assert_eq!(
            git_out(&r.proj, &["log", "-1", "--format=%s", branch]),
            "fix"
        );
        // Gone already is fine.
        assert!(remove_if_unused_in(&Place::Host, &wt.path).await.unwrap());
    }

    #[tokio::test]
    async fn remove_refuses_a_path_outside_the_naming_rule() {
        let r = repo("jwt_remove_refuse");
        let other = r.base.join("proj-worktrees/feature");
        git(&r.proj, &["worktree", "add", "-q", "--detach", &s(&other)]);
        for path in [s(&other), s(&r.proj), s(&r.base.join("haruspex-proj"))] {
            let err = remove_in(&Place::Host, &path).await.unwrap_err();
            assert!(err.contains("not a job worktree"), "{path}: {err}");
        }
        assert!(other.exists());
        assert!(r.proj.join("a.txt").exists());
    }

    #[tokio::test]
    async fn bad_keys_are_refused() {
        let r = repo("jwt_keys");
        for key in ["", "../x", "a/b", ".hidden", "-x", "a b"] {
            assert!(
                create_in(&Place::Host, &s(&r.proj), key).await.is_err(),
                "{key:?}"
            );
        }
    }

    // --- push ----------------------------------------------------------------

    /// Accepts any origin: a test's origin is a folder, not GitHub.
    fn any_origin(_: &[String]) -> bool {
        true
    }

    /// A commit in `dir` that writes `file`.
    fn commit(dir: &Path, file: &str, msg: &str) {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{msg}\n")).unwrap();
        git(dir, &["add", "--", file]);
        git(dir, &["commit", "-q", "-m", msg]);
    }

    /// A worktree for `key` on `branch` from `from`.
    async fn on_branch(r: &Repo, key: &str, branch: &str, from: &str) -> JobWorktree {
        let wt = create(r, key).await;
        branch_in(&Place::Host, &wt.path, branch, from)
            .await
            .unwrap();
        wt
    }

    async fn push(
        wt: &JobWorktree,
        branch: &str,
        issue: u64,
        base: &str,
    ) -> Result<JobWorktreePush, String> {
        push_checked(
            &Place::Host,
            &wt.path,
            branch,
            issue,
            base,
            "t/proj",
            &any_origin,
        )
        .await
    }

    fn origin_has(r: &Repo, branch: &str) -> Option<String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(r.base.join("origin.git"))
            .args([
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ])
            .output()
            .unwrap();
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    #[tokio::test]
    async fn push_sends_the_request_branch_and_its_subjects() {
        let r = repo("jwt_push");
        let wt = on_branch(&r, "proj-7-1", "haruspex/issue-7", "origin/main").await;
        let top = PathBuf::from(&wt.path);
        commit(&top, "src/fix.txt", "fix: the first part");
        commit(&top, "src/more.txt", "fix: the second part");
        let sent = push(&wt, "haruspex/issue-7", 7, "origin/main")
            .await
            .unwrap();
        assert_eq!(
            sent.commit_subjects,
            ["fix: the first part", "fix: the second part"]
        );
        assert_eq!(
            origin_has(&r, "haruspex/issue-7"),
            Some(sent.pushed_commit.clone())
        );
        // Again with nothing new: git has nothing to send, and says so calmly.
        let again = push(&wt, "haruspex/issue-7", 7, "origin/main")
            .await
            .unwrap();
        assert_eq!(again.pushed_commit, sent.pushed_commit);
    }

    #[tokio::test]
    async fn a_follow_up_adds_to_the_branch_and_a_resumed_one_is_already_there() {
        let r = repo("jwt_push_follow");
        let first = on_branch(&r, "proj-7-1", "haruspex/issue-7", "origin/main").await;
        commit(Path::new(&first.path), "a.txt", "fix: one");
        push(&first, "haruspex/issue-7", 7, "origin/main")
            .await
            .unwrap();
        // The first request is done, and its worktree with it.
        remove_in(&Place::Host, &first.path).await.unwrap();

        let next = on_branch(
            &r,
            "proj-7-2",
            "haruspex/issue-7",
            "origin/haruspex/issue-7",
        )
        .await;
        commit(Path::new(&next.path), "b.txt", "fix: two");
        let sent = push(&next, "haruspex/issue-7", 7, "origin/haruspex/issue-7")
            .await
            .unwrap();
        assert_eq!(sent.commit_subjects, ["fix: two"]);
        assert_eq!(
            origin_has(&r, "haruspex/issue-7"),
            Some(sent.pushed_commit.clone())
        );

        // The push moved origin/haruspex/issue-7 to HEAD, so a resumed push
        // finds nothing between them, and that is not an error.
        let resumed = push(&next, "haruspex/issue-7", 7, "origin/haruspex/issue-7")
            .await
            .unwrap();
        assert_eq!(resumed.pushed_commit, sent.pushed_commit);
        assert!(resumed.commit_subjects.is_empty());
    }

    #[tokio::test]
    async fn push_refuses_branches_that_are_not_this_requests() {
        let r = repo("jwt_push_names");
        let wt = on_branch(&r, "proj-7-1", "haruspex/issue-7", "origin/main").await;
        commit(Path::new(&wt.path), "a.txt", "fix");
        for (branch, issue) in [
            ("main", 7),
            ("haruspex/issue-8", 7),
            ("haruspex/issue-70", 7),
            ("haruspex/issue-7-x", 7),
            ("haruspex/issue-7", 8),
        ] {
            let e = push(&wt, branch, issue, "origin/main").await.unwrap_err();
            assert!(e.contains("not a request branch"), "{branch} #{issue}: {e}");
        }
        // A request branch for the issue that isn't the one checked out.
        let e = push(&wt, "haruspex/issue-7-2", 7, "origin/main")
            .await
            .unwrap_err();
        assert!(e.contains("not on haruspex/issue-7-2"), "{e}");
        assert_eq!(origin_has(&r, "haruspex/issue-7"), None);
    }

    #[tokio::test]
    async fn push_refuses_a_detached_head_and_a_users_checkout() {
        let r = repo("jwt_push_detached");
        let wt = create(&r, "proj-7-1").await;
        let e = push(&wt, "haruspex/issue-7", 7, "origin/main")
            .await
            .unwrap_err();
        assert!(e.contains("not on haruspex/issue-7"), "{e}");

        git(&r.proj, &["checkout", "-q", "-b", "haruspex/issue-7"]);
        commit(&r.proj, "a.txt", "fix");
        let e = push_checked(
            &Place::Host,
            &s(&r.proj),
            "haruspex/issue-7",
            7,
            "origin/main",
            "t/proj",
            &any_origin,
        )
        .await
        .unwrap_err();
        assert!(e.contains("is not a job worktree"), "{e}");
        assert_eq!(origin_has(&r, "haruspex/issue-7"), None);
    }

    #[tokio::test]
    async fn push_refuses_an_origin_that_is_not_the_jobs_repo() {
        let r = repo("jwt_push_origin");
        let wt = on_branch(&r, "proj-7-1", "haruspex/issue-7", "origin/main").await;
        commit(Path::new(&wt.path), "a.txt", "fix");
        // The real check: a folder origin names no GitHub repo.
        let e = push_in(
            &Place::Host,
            &wt.path,
            "haruspex/issue-7",
            7,
            "origin/main",
            "t/proj",
        )
        .await
        .unwrap_err();
        assert!(e.contains("origin is not github.com/t/proj"), "{e}");
        assert_eq!(origin_has(&r, "haruspex/issue-7"), None);
    }

    #[test]
    fn every_push_url_has_to_name_the_repo() {
        let one = |u: &str| vec![u.to_string()];
        assert!(all_name(&one("git@github.com:T/Proj.git"), "t/proj"));
        assert!(all_name(&one("https://github.com/t/proj"), "T/Proj"));
        assert!(!all_name(&one("git@github.com:t/other.git"), "t/proj"));
        assert!(!all_name(&one("https://gitlab.com/t/proj.git"), "t/proj"));
        assert!(!all_name(&[], "t/proj"));
        let two = vec![
            "git@github.com:t/proj.git".to_string(),
            "git@github.com:someone/else.git".to_string(),
        ];
        assert!(!all_name(&two, "t/proj"));
    }

    #[tokio::test]
    async fn push_refuses_a_branch_with_nothing_new() {
        let r = repo("jwt_push_empty");
        let wt = on_branch(&r, "proj-7-1", "haruspex/issue-7", "origin/main").await;
        let e = push(&wt, "haruspex/issue-7", 7, "origin/main")
            .await
            .unwrap_err();
        assert!(e.contains("no commits since origin/main"), "{e}");
        assert_eq!(origin_has(&r, "haruspex/issue-7"), None);
    }

    #[tokio::test]
    async fn push_refuses_a_commit_that_touches_the_request_notes() {
        let r = repo("jwt_push_notes");
        let wt = on_branch(&r, "proj-7-1", "haruspex/issue-7", "origin/main").await;
        let top = PathBuf::from(&wt.path);
        // The folder ignores itself, so only a forced add gets it committed.
        std::fs::write(top.join(".haruspex-request/plan.md"), "notes\n").unwrap();
        git(&top, &["add", "-f", "--", ".haruspex-request/plan.md"]);
        git(&top, &["commit", "-q", "-m", "notes"]);
        // Deleting it again doesn't make the history clean.
        git(&top, &["rm", "-q", "-r", ".haruspex-request"]);
        git(&top, &["commit", "-q", "-m", "drop notes"]);
        commit(&top, "a.txt", "fix");
        let e = push(&wt, "haruspex/issue-7", 7, "origin/main")
            .await
            .unwrap_err();
        assert!(e.contains(".haruspex-request/"), "{e}");
        assert_eq!(origin_has(&r, "haruspex/issue-7"), None);
    }

    #[tokio::test]
    async fn a_diverged_branch_on_origin_is_rejected_and_left_alone() {
        let r = repo("jwt_push_diverged");
        // Someone else's haruspex/issue-7 on origin, from main.
        git(&r.seed, &["checkout", "-q", "-b", "haruspex/issue-7"]);
        commit(&r.seed, "theirs.txt", "theirs");
        git(&r.seed, &["push", "-q", "origin", "haruspex/issue-7"]);
        let theirs = origin_has(&r, "haruspex/issue-7");

        let wt = on_branch(&r, "proj-7-1", "haruspex/issue-7", "origin/main").await;
        commit(Path::new(&wt.path), "ours.txt", "ours");
        let e = push(&wt, "haruspex/issue-7", 7, "origin/main")
            .await
            .unwrap_err();
        assert!(e.starts_with(PUSH_REJECTED), "{e}");
        assert_eq!(origin_has(&r, "haruspex/issue-7"), theirs);
    }

    /// `haruspex/issue-7` on origin with one fix, and in the user's checkout
    /// with a commit of theirs on top that they haven't pushed.
    fn unpushed_commit(r: &Repo) -> String {
        git(&r.proj, &["checkout", "-q", "-b", "haruspex/issue-7"]);
        commit(&r.proj, "fix.txt", "fix: one");
        git(&r.proj, &["push", "-q", "origin", "haruspex/issue-7"]);
        commit(&r.proj, "mine.txt", "mine");
        let mine = git_out(&r.proj, &["rev-parse", "HEAD"]);
        git(&r.proj, &["checkout", "-q", "main"]);
        mine
    }

    #[tokio::test]
    async fn a_follow_up_leaves_a_branch_with_unpushed_commits_alone() {
        let r = repo("jwt_unpushed");
        let mine = unpushed_commit(&r);
        let from = "origin/haruspex/issue-7";
        let wt = create(&r, "proj-7-2").await;
        assert_eq!(wt.local_haruspex_branches, ["haruspex/issue-7"]);
        branch_in(&Place::Host, &wt.path, "haruspex/issue-7", from)
            .await
            .unwrap();
        let top = PathBuf::from(&wt.path);
        assert_eq!(
            git_out(&top, &["branch", "--show-current"]),
            "haruspex/issue-7-local-1"
        );
        assert!(!top.join("mine.txt").exists());

        // The stand-in is pushed as the request's branch.
        commit(&top, "b.txt", "fix: two");
        let sent = push(&wt, "haruspex/issue-7", 7, from).await.unwrap();
        assert_eq!(sent.commit_subjects, ["fix: two"]);
        assert_eq!(origin_has(&r, "haruspex/issue-7"), Some(sent.pushed_commit));
        assert_eq!(git_out(&r.proj, &["rev-parse", "haruspex/issue-7"]), mine);
    }

    #[tokio::test]
    async fn a_branch_with_nothing_unpushed_is_used_again() {
        let r = repo("jwt_level");
        git(&r.proj, &["checkout", "-q", "-b", "haruspex/issue-7"]);
        commit(&r.proj, "fix.txt", "fix: one");
        git(&r.proj, &["push", "-q", "origin", "haruspex/issue-7"]);
        git(&r.proj, &["checkout", "-q", "main"]);
        let wt = create(&r, "proj-7-2").await;
        assert!(wt.local_haruspex_branches.is_empty());
        let from = "origin/haruspex/issue-7";
        branch_in(&Place::Host, &wt.path, "haruspex/issue-7", from)
            .await
            .unwrap();
        assert_eq!(
            git_out(Path::new(&wt.path), &["branch", "--show-current"]),
            "haruspex/issue-7"
        );
    }

    #[test]
    fn a_stand_in_works_only_for_its_own_branch() {
        assert!(works_on("haruspex/issue-7", "haruspex/issue-7"));
        assert!(works_on("haruspex/issue-7-local-2", "haruspex/issue-7"));
        for other in [
            "haruspex/issue-7-2",
            "haruspex/issue-7-local-",
            "haruspex/issue-7-local-x",
            "haruspex/issue-70-local-1",
        ] {
            assert!(!works_on(other, "haruspex/issue-7"), "{other}");
        }
    }

    #[tokio::test]
    async fn a_submodules_worktree_is_removed() {
        let r = repo("jwt_submodule");
        let sup = r.base.join("super");
        std::fs::create_dir_all(&sup).unwrap();
        git(&sup, &["init", "-q", "-b", "main"]);
        let url = s(&r.base.join("origin.git"));
        let add = ["submodule", "add", "-q", &url, "lib"];
        git(
            &sup,
            &[&["-c", "protocol.file.allow=always"], &add[..]].concat(),
        );
        // The fetch is refused without the setting; the last tip will do.
        let wt = create_in(&Place::Host, &s(&sup.join("lib")), "proj-7-1")
            .await
            .unwrap();
        remove_in(&Place::Host, &wt.path).await.unwrap();
        assert!(!Path::new(&wt.path).exists());
    }
}
