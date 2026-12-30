//! A server user's projects, whose git runs in the command sandbox
//! ([`Place::Held`]): making one from an app's code, and taking one away.
//!
//! A clone needs the app's token, and the sandbox hides it. So Haruspex
//! fetches the app into a repository of its own, whose settings nobody else
//! writes, and hands the code to the user's git as a bundle.

use std::path::{Path, PathBuf};

use haruspex_core::inference::CancellationToken;

use super::credentials::{self, Access};
use crate::code::git::{self, Place, GIT_TIMEOUT, WORKTREE_TIMEOUT};

/// Clones the bundle on stdin into the folder `$1`, with the remote `$2` at
/// `$3`. `/tmp` is the sandbox's own.
const CLONE: &str = r#"set -e
b=$(mktemp /tmp/app.XXXXXX)
cat > "$b"
git clone -q -o "$2" -- "$b" "$1"
rm -f -- "$b"
git -C "$1" remote set-url "$2" "$3""#;

/// A folder of Haruspex's own that goes when this does.
struct Fetched(PathBuf);

impl Drop for Fetched {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            log::warn!("[app-toolchest] {} was left: {e}", self.0.display());
        }
    }
}

/// The app's code, as a bundle of its `main`.
async fn bundle(data_dir: &Path, git_url: &str, access: &Access) -> Result<Vec<u8>, String> {
    let dir = data_dir
        .join("app-toolchest")
        .join("fetch")
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't fetch the app's code: {e}"))?;
    let own = Fetched(dir);
    let at = own.0.to_string_lossy();
    let host = Place::Host;
    let init = ["init", "-q", "--bare", "-b", "main"];
    git::run_ok(&host, &at, &init, GIT_TIMEOUT, true).await?;
    credentials::configure(&host, &at, git_url, access).await?;
    let fetch = ["fetch", "-q", git_url, "refs/heads/main:refs/heads/main"];
    git::run_ok(&host, &at, &fetch, WORKTREE_TIMEOUT, true).await?;
    let pack = ["bundle", "create", "-q", "-", "HEAD", "main"];
    let made = git::run_raw(&host, &at, &pack, WORKTREE_TIMEOUT, true, &[], None).await?;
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
