//! A server user's projects, whose git runs in the command sandbox
//! ([`Place::Held`]): making one from an app's code, and taking one away.
//!
//! A clone needs the app's token, and the sandbox hides it. So Haruspex
//! fetches the app into a repository of its own, whose settings nobody else
//! writes, and hands the code to the user's git as a bundle. A push
//! ([`super::upload`]) goes the other way through one ([`Own::take`]).

use std::path::{Path, PathBuf};

use haruspex_core::inference::CancellationToken;

use super::credentials::{self, Access};
use crate::code::git::{self, Place, WORKTREE_TIMEOUT};

/// Clones the bundle on stdin into the folder `$1`, with the remote `$2` at
/// `$3`. `/tmp` is the sandbox's own.
const CLONE: &str = r#"set -e
b=$(mktemp /tmp/app.XXXXXX)
cat > "$b"
git clone -q -o "$2" -- "$b" "$1"
rm -f -- "$b"
git -C "$1" remote set-url "$2" "$3""#;

/// Where [`Own::take`] puts what a project pushes.
const PUSHED: &str = "refs/heads/pushed";

/// A bare repository of Haruspex's own that can reach one app. Its folder
/// goes when this does.
pub(super) struct Own {
    dir: PathBuf,
    git_url: String,
}

impl Drop for Own {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.dir) {
            log::warn!("[app-toolchest] {} was left: {e}", self.dir.display());
        }
    }
}

impl Own {
    pub async fn new(data_dir: &Path, git_url: &str, access: &Access) -> Result<Self, String> {
        let dir = data_dir
            .join("app-toolchest")
            .join("fetch")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't fetch the app's code: {e}"))?;
        let own = Self {
            dir,
            git_url: git_url.to_string(),
        };
        own.git(&["init", "-q", "--bare", "-b", "main"]).await?;
        credentials::configure(&Place::Host, &own.at(), git_url, access).await?;
        Ok(own)
    }

    /// Its folder, as git is given it. Git runs there as [`Place::Host`].
    pub fn at(&self) -> String {
        self.dir.to_string_lossy().into_owned()
    }

    async fn git(&self, args: &[&str]) -> Result<String, String> {
        git::run_ok(&Place::Host, &self.at(), args, WORKTREE_TIMEOUT, true).await
    }

    async fn fetch(&self) -> Result<(), String> {
        let main = "refs/heads/main:refs/heads/main";
        self.git(&["fetch", "-q", "--no-tags", &self.git_url, main])
            .await
            .map(|_| ())
    }

    /// Fetch the app's `main`; its commit, or none when nothing was pushed.
    pub async fn head(&self) -> Result<Option<String>, String> {
        let listed = self
            .git(&["ls-remote", &self.git_url, "refs/heads/main"])
            .await?;
        if listed.trim().is_empty() {
            return Ok(None);
        }
        self.fetch().await?;
        let head = self.git(&["rev-parse", "refs/heads/main"]).await?;
        Ok(Some(head.trim().to_string()))
    }

    /// Take `branch` from the project whose git runs at `place` with `env`:
    /// the commits after `head`, which the project has. Only that branch, and
    /// nothing before its objects were checked. Its commit.
    pub async fn take(
        &self,
        (place, dir, env): (&Place, &str, &[String]),
        branch: &str,
        head: Option<&str>,
    ) -> Result<String, String> {
        let branch = format!("refs/heads/{branch}");
        let without = head.map(|h| format!("^{h}"));
        let mut args = vec!["bundle", "create", "-q", "-", &branch];
        args.extend(without.as_deref());
        let file = self.dir.join("project.bundle");
        let fail = |e: String| format!("The project's commits can't be pushed. {e}");
        git::run_to_file(place, dir, &args, env, &file, MOST)
            .await
            .map_err(fail)?;
        // Git would follow a file that names another repository.
        if !is_bundle(&file) {
            return Err(fail("Git gave no bundle of them.".into()));
        }
        let into = format!("{branch}:{PUSHED}");
        let file = file.to_string_lossy();
        self.git(&["fetch", "-q", "--no-tags", &file, &into])
            .await
            .map_err(fail)?;
        self.git(&["fsck", "--no-dangling", "--no-progress"])
            .await
            .map_err(fail)?;
        let commit = self.git(&["rev-parse", PUSHED]).await?;
        Ok(commit.trim().to_string())
    }

    /// Push `commit` to the app's `main`, never forced.
    pub async fn push(&self, commit: &str) -> Result<(), String> {
        push(&Place::Host, &self.at(), &self.git_url, commit).await
    }
}

/// The most a project may push at once.
const MOST: u64 = 500_000_000;

fn is_bundle(file: &Path) -> bool {
    use std::io::Read;
    let mut start = [0; 16];
    let read = std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut start));
    read.is_ok() && matches!(&start, b"# v2 git bundle\n" | b"# v3 git bundle\n")
}

/// Push `commit` of the repository at `dir`, which has the app's settings, to
/// the app's `main`, never forced.
pub(super) async fn push(
    place: &Place,
    dir: &str,
    git_url: &str,
    commit: &str,
) -> Result<(), String> {
    let what = format!("{commit}:refs/heads/main");
    let args = ["push", "-q", "--no-follow-tags", git_url, &what];
    let said = git::run_ok(place, dir, &args, WORKTREE_TIMEOUT, true).await;
    said.map(|_| ()).map_err(|e| {
        match ["(fetch first)", "(non-fast-forward)"]
            .iter()
            .any(|s| e.contains(s))
        {
            true => super::upload::DIVERGED.to_string(),
            false => format!("The push failed. {}", credentials::scrub(&e)),
        }
    })
}

/// The app's code, as a bundle of its `main`.
async fn bundle(data_dir: &Path, git_url: &str, access: &Access) -> Result<Vec<u8>, String> {
    let own = Own::new(data_dir, git_url, access).await?;
    own.fetch().await?;
    let pack = ["bundle", "create", "-q", "-", "HEAD", "main"];
    let host = Place::Host;
    let made = git::run_raw(&host, &own.at(), &pack, WORKTREE_TIMEOUT, true, &[], None).await?;
    match made.ok {
        true => Ok(made.stdout),
        false => Err(made.stderr),
    }
}

/// Run `program` in the sandbox; its error is what it said.
async fn run(
    place: &Place,
    program: &str,
    args: &[&str],
    stdin: Option<&[u8]>,
) -> Result<(), String> {
    let env = ["GIT_TERMINAL_PROMPT=0", "LC_ALL=C"];
    let cmd = place.program(program, args, &env)?;
    let out = git::run_command(place, cmd, program, WORKTREE_TIMEOUT, stdin).await?;
    match out.ok {
        true => Ok(()),
        false => Err(out.stderr),
    }
}

/// Put the app at `git_url` into the new folder `name` in `parent`, with a
/// remote that has no token. The folder goes again when it fails or `cancel`
/// stops it. The new folder.
pub async fn clone(
    place: &Place,
    data_dir: &Path,
    git_url: &str,
    access: &Access,
    (parent, name): (&str, &str),
    cancel: &CancellationToken,
) -> Result<String, String> {
    let root = place.join(parent, name);
    let bundle = tokio::select! {
        bundle = bundle(data_dir, git_url, access) => bundle?,
        () = cancel.cancelled() => return Err(stopped()),
    };
    // Made in the sandbox: a folder above it may have become a link.
    run(place, "mkdir", &["--", &root], None)
        .await
        .map_err(|e| match e.contains("File exists") {
            true => git::already_there(name),
            false => format!("Can't make '{name}' in '{parent}': {e}"),
        })?;
    let args = ["-c", CLONE, "sh", &root, credentials::REMOTE, git_url];
    let cloned = tokio::select! {
        cloned = run(place, "sh", &args, Some(&bundle)) => cloned,
        () = cancel.cancelled() => Err(stopped()),
    };
    if cloned.is_err() {
        if let Err(e) = remove(place, &root).await {
            log::warn!("[app-toolchest] {e}");
        }
    }
    cloned.map(|()| root)
}

fn stopped() -> String {
    "The clone was stopped.".to_string()
}

/// Delete the project at `root`.
pub async fn remove(place: &Place, root: &str) -> Result<(), String> {
    run(place, "rm", &["-rf", "--", root], None)
        .await
        .map_err(|e| format!("Couldn't delete {root}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Git reads one of these as the repository it names.
    #[test]
    fn a_file_that_names_a_repository_is_no_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        for (text, is) in [
            ("# v2 git bundle\nabc", true),
            ("# v3 git bundle\n@x", true),
            ("gitdir: /srv/haruspex/eve/site/.git\n", false),
            ("", false),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(is_bundle(&file), is, "{text}");
        }
    }
}
