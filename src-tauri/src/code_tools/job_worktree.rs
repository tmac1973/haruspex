//! Git worktrees for job requests: a fresh detached worktree of a checkout at
//! the tip of origin's default branch, for one request to work in and then
//! drop. A GitHub request investigates (and later fixes) an issue here, so the
//! user's own checkout, its branch and its uncommitted work are never touched.
//!
//! Worktrees live beside the checkout's other worktrees, in
//! `<repo>-worktrees/haruspex-<key>`, and borrow the checkout's ignored
//! dependency folders as links (see `subtask_git`). Only a folder named that
//! way is ever branched or removed here.

use super::git::{
    locate, remove_empty_worktrees_dir, run, run_ok, worktrees_dir, Place, GIT_TIMEOUT,
    WORKTREE_TIMEOUT,
};
use super::subtask_git::{
    link_dependencies, locate_repo, remove_link, require_git, DEPENDENCY_DIRS,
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
    /// `haruspex/*` branches checked out in any worktree of the checkout.
    pub local_haruspex_branches: Vec<String>,
    /// Why the fetch failed, when it did; the worktree then starts from the
    /// last fetched tip. Null otherwise.
    pub warning: Option<String>,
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
    let linked = link_dependencies(place, &top, &path).await;

    let mut local_haruspex_branches: Vec<String> = worktree_list(place, &top)
        .await?
        .into_iter()
        .filter_map(|l| l.branch)
        .filter(|b| b.starts_with("haruspex/"))
        .collect();
    local_haruspex_branches.sort();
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

/// The top of the job worktree at `path`, and the main repository it
/// belongs to; an error when `path` is not a linked worktree's top.
async fn worktree_and_main(place: &Place, path: &str) -> Result<(String, String), String> {
    match locate(place, path).await? {
        Some((top, common, git_dir)) if place.same(&top, path) && git_dir != common => {
            let main = place.parent(&common).unwrap_or(common);
            Ok((top, main))
        }
        _ => Err(format!("{path} is not a git worktree.")),
    }
}

/// [`job_worktree_branch`] in `place`.
pub async fn branch_in(place: &Place, path: &str, branch: &str, from: &str) -> Result<(), String> {
    check_job_path(place, path)?;
    if !is_request_branch(branch) {
        return Err(format!(
            "\"{branch}\" is not a request branch (haruspex/issue-<number>)."
        ));
    }
    check_start(from)?;
    require_git(place).await?;
    let (top, _) = worktree_and_main(place, path).await?;
    let start = format!("refs/remotes/{from}");
    if !has_ref(place, &top, &start).await {
        return Err(format!("{from} does not exist."));
    }
    // No upstream: a bare `git push` must never reach the branch it started from.
    run_ok(
        place,
        &top,
        &["checkout", "--quiet", "--no-track", "-B", branch, &start],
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
    let (_, main) = worktree_and_main(place, path).await?;
    // The links first, so nothing below can follow one into the real folder.
    for name in DEPENDENCY_DIRS {
        remove_link(place, &place.join(path, name)).await;
    }
    run_ok(
        place,
        &main,
        &["worktree", "remove", "--force", path],
        WORKTREE_TIMEOUT,
        true,
    )
    .await?;
    run_ok(place, &main, &["worktree", "prune"], GIT_TIMEOUT, true).await?;
    remove_empty_worktrees_dir(place, path);
    Ok(())
}

// --- commands ----------------------------------------------------------------

/// A fresh detached worktree of `checkout` at origin's default branch (fetched
/// first), named for `key`, with the checkout's dependency folders linked in.
/// A left-over worktree of the same name is replaced.
#[tauri::command]
pub async fn job_worktree_create(
    checkout: String,
    key: String,
    wsl_distro: Option<String>,
) -> Result<JobWorktree, String> {
    create_in(&Place::new(wsl_distro), &checkout, &key).await
}

/// Check out `branch` (a request branch) in the job worktree at `path`,
/// starting at `from` (`origin/<branch>`), with no upstream.
#[tauri::command]
pub async fn job_worktree_branch(
    path: String,
    branch: String,
    from: String,
    wsl_distro: Option<String>,
) -> Result<(), String> {
    branch_in(&Place::new(wsl_distro), &path, &branch, &from).await
}

/// Remove the job worktree at `path`, its links first.
#[tauri::command]
pub async fn job_worktree_remove(path: String, wsl_distro: Option<String>) -> Result<(), String> {
    remove_in(&Place::new(wsl_distro), &path).await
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
        git(&base, &["clone", "-q", &s(&origin), &s(&proj)]);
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
}
