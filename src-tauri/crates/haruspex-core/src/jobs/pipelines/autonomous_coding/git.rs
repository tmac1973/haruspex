//! The run's own git: the baseline, `.gitignore`, the commits and the signing
//! fallback. The runner makes every commit, so the history is the same
//! whatever the model does.

use std::sync::OnceLock;

use regex::Regex;

use super::config::SigningFallback;
use super::loop_state::TaskItem;
use super::Run;
use crate::time_util::now_ms;
use crate::tools::CommandOutcome;

/// Whether the run uses git, and what it does when signing fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitPolicy {
    pub enabled: bool,
    pub fallback: SigningFallback,
}

#[derive(Debug, Default)]
pub struct CommitResult {
    pub committed: bool,
    pub unsigned: bool,
    pub skipped: bool,
    pub error: Option<String>,
}

/// What became of a step's work when it was committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepCommit {
    pub changed: bool,
    pub unsigned: bool,
    pub commit_skipped: bool,
}

/// The tree and commit a turn started from.
pub struct StepBefore {
    pub head: Option<String>,
    pub tree: Option<String>,
    /// The runner's own files, which do not count as the step's work.
    pub bookkeeping: Vec<String>,
}

/// Folders that never go into git, by the file that shows the stack is used.
const IGNORE_BY_MARKER: &[(&str, &[&str])] = &[
    ("package.json", &["node_modules/"]),
    ("Cargo.toml", &["target/"]),
    ("pyproject.toml", &["__pycache__/", ".venv/", "venv/"]),
    ("requirements.txt", &["__pycache__/", ".venv/", "venv/"]),
    ("go.mod", &["vendor/"]),
];

/// `existing` with the `wanted` entries it lacks added at the end. `None`
/// when it has them all. What is there is kept as it is.
pub fn merge_gitignore(existing: &str, wanted: &[&str]) -> Option<String> {
    let key = |s: &str| s.trim().trim_end_matches('/').to_string();
    let have: Vec<String> = existing
        .split('\n')
        .map(key)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let missing: Vec<&str> = wanted
        .iter()
        .copied()
        .filter(|e| !have.contains(&key(e)))
        .collect();
    if missing.is_empty() {
        return None;
    }
    let block = format!(
        "# Added by the autonomous coding run: regenerable, never commit.\n{}\n",
        missing.join("\n")
    );
    Some(if existing.trim().is_empty() {
        block
    } else {
        format!("{}\n\n{block}", existing.trim_end())
    })
}

/// A title safe inside `git commit -m "…"`: no quotes, backticks, dollars,
/// backslashes or line ends, and at most 60 characters.
pub fn commit_title(title: &str) -> String {
    let clean: String = title
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '`' | '$' | '\\' | '\r' | '\n'))
        .take(60)
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        "coding step".into()
    } else {
        clean.to_string()
    }
}

fn git_error(r: &CommandOutcome) -> String {
    let text = if !r.stderr.trim().is_empty() {
        r.stderr.trim().to_string()
    } else if !r.stdout.trim().is_empty() {
        r.stdout.trim().to_string()
    } else {
        format!(
            "exit code {}",
            r.exit_code.map_or("null".to_string(), |c| c.to_string())
        )
    };
    text.chars().take(400).collect()
}

/// Whether a commit failed because the signer refused or had expired.
fn looks_like_signing_failure(r: &CommandOutcome) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)gpg|sign|ssh-keygen|agent").unwrap())
        .is_match(&format!("{} {}", r.stderr, r.stdout))
}

fn ok(r: &CommandOutcome) -> bool {
    r.exit_code == Some(0)
}

impl Run<'_> {
    async fn git(&self, command: &str) -> Result<CommandOutcome, String> {
        self.exec(command, super::GIT_TIMEOUT_SECS).await
    }

    pub(super) async fn git_head(&self) -> Result<Option<String>, String> {
        let r = self.git("git rev-parse HEAD").await?;
        Ok(ok(&r).then(|| r.stdout.trim().to_string()))
    }

    /// Make sure `.gitignore` covers the regenerable folders of the stacks
    /// this folder uses, before anything is staged.
    async fn ensure_gitignore(&self) -> Result<(), String> {
        let mut wanted: Vec<&str> = Vec::new();
        for (marker, entries) in IGNORE_BY_MARKER {
            if self.exists(marker) {
                for entry in *entries {
                    if !wanted.contains(entry) {
                        wanted.push(entry);
                    }
                }
            }
        }
        if wanted.is_empty() {
            return Ok(());
        }
        let existing = self.read_text(".gitignore").unwrap_or_default();
        match merge_gitignore(&existing, &wanted) {
            Some(merged) => self.write_text(".gitignore", &merged),
            None => Ok(()),
        }
    }

    /// Stage everything. Whether anything is staged.
    async fn stage_pending(&self) -> Result<bool, String> {
        self.ensure_gitignore().await?;
        self.git("git add -A").await?;
        Ok(!ok(&self.git("git diff --cached --quiet").await?))
    }

    /// Stage everything and give the index's tree id: the work as it stands.
    pub(super) async fn staged_tree(&self) -> Result<Option<String>, String> {
        self.stage_pending().await?;
        let r = self.git("git write-tree").await?;
        Ok(ok(&r).then(|| r.stdout.trim().to_string()))
    }

    /// Whether the index differs from `tree` outside `excluded`. `None` with
    /// no tree, or when git cannot say.
    async fn changed_since_tree(
        &self,
        tree: Option<&str>,
        excluded: &[String],
    ) -> Result<Option<bool>, String> {
        let Some(tree) = tree else { return Ok(None) };
        let specs: String = excluded
            .iter()
            .map(|p| format!(" \":(exclude){p}\""))
            .collect();
        let r = self
            .git(&format!("git diff --cached --quiet {tree} -- .{specs}"))
            .await?;
        Ok(match r.exit_code {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        })
    }

    /// Whether anything changed outside the plan folder. The runner writes
    /// into that folder on every pass, so it does not count. `None` with git
    /// off, or when git cannot say.
    pub(super) async fn changed_outside_plan_dir(
        &self,
        git: GitPolicy,
    ) -> Result<Option<bool>, String> {
        if !git.enabled {
            return Ok(None);
        }
        let dir = self.plan_dir.trim_end_matches('/');
        // `status`, not `diff`: it lists untracked files too.
        let r = self
            .git(&format!("git status --porcelain -- . \":(exclude){dir}\""))
            .await?;
        Ok(ok(&r).then(|| !r.stdout.trim().is_empty()))
    }

    /// Commit what is staged. When signing fails: `Unsigned` commits again
    /// with signing off, `Skip` leaves the work uncommitted and says so.
    async fn commit(
        &self,
        message: &str,
        git: GitPolicy,
        allow_empty: bool,
    ) -> Result<CommitResult, String> {
        if !git.enabled {
            return Ok(CommitResult::default());
        }
        let flags = if allow_empty { " --allow-empty" } else { "" };
        let first = self
            .git(&format!("git commit{flags} -m \"{message}\""))
            .await?;
        if ok(&first) {
            return Ok(CommitResult {
                committed: true,
                ..CommitResult::default()
            });
        }
        if git.fallback == SigningFallback::Skip {
            return Ok(if looks_like_signing_failure(&first) {
                CommitResult {
                    skipped: true,
                    ..CommitResult::default()
                }
            } else {
                CommitResult {
                    error: Some(git_error(&first)),
                    ..CommitResult::default()
                }
            });
        }
        let retry = self
            .git(&format!(
                "git -c commit.gpgsign=false commit{flags} -m \"{message}\""
            ))
            .await?;
        Ok(if ok(&retry) {
            CommitResult {
                committed: true,
                unsigned: true,
                ..CommitResult::default()
            }
        } else {
            CommitResult {
                error: Some(git_error(&first)),
                ..CommitResult::default()
            }
        })
    }

    /// Make the working folder a git repository with a clean baseline commit
    /// before the loop changes anything. Run right after preflight: the first
    /// commit is where a signer asks for authorization, and the user is still
    /// there.
    pub(super) async fn ensure_git_baseline(
        &self,
        fallback: SigningFallback,
        create_branch: bool,
    ) -> Result<(), String> {
        if !ok(&self.git("git rev-parse --is-inside-work-tree").await?) {
            let init = self.git("git init").await?;
            if !ok(&init) {
                return Err(format!(
                    "git init failed in the working directory: {}",
                    git_error(&init)
                ));
            }
        }
        if create_branch {
            // A repository with no commits stays on its default branch, and a
            // resumed run stays on the branch its first run made.
            if self.git_head().await?.is_some() {
                static RUN_BRANCH: OnceLock<Regex> = OnceLock::new();
                let current = self.git("git branch --show-current").await?;
                let on_run_branch = RUN_BRANCH
                    .get_or_init(|| Regex::new(r"^haruspex/autonomous-coding/\d+$").unwrap())
                    .is_match(current.stdout.trim());
                if !on_run_branch {
                    let name = format!("haruspex/autonomous-coding/{}", now_ms());
                    let branch = self.git(&format!("git checkout -b {name}")).await?;
                    if !ok(&branch) {
                        return Err(format!(
                            "Could not create working branch {name}: {}",
                            git_error(&branch)
                        ));
                    }
                }
            }
        }
        self.ensure_gitignore().await?;
        let dirty = !self
            .git("git status --porcelain")
            .await?
            .stdout
            .trim()
            .is_empty();
        let unborn = self.git_head().await?.is_none();
        if dirty || unborn {
            self.git("git add -A").await?;
            let c = self
                .commit(
                    "chore: pre-ralph baseline",
                    GitPolicy {
                        enabled: true,
                        fallback,
                    },
                    true,
                )
                .await?;
            if c.skipped {
                return Err(
                    "Baseline commit failed: commit signing is not authorized. Authorize your \
                     signer (e.g. 1Password) and re-run — or switch this job to the unsigned-\
                     commit fallback."
                        .into(),
                );
            }
            if !c.committed {
                return Err(format!(
                    "Baseline commit failed — is git user.name/user.email configured? {}",
                    c.error.unwrap_or_default()
                ));
            }
        } else {
            // A clean repository needs no baseline, but the signer is still
            // warmed up now, with an empty commit that is dropped at once.
            let warm = self
                .git("git commit --allow-empty -m \"ralph signing warm-up\"")
                .await?;
            if ok(&warm) {
                self.git("git reset --soft HEAD~1").await?;
            }
        }
        Ok(())
    }

    /// Commit a phase as a unit on its verification outcome. Whether it was
    /// committed, and the note to add when the commit is unsigned or skipped.
    /// A commit git refuses fails the run, as a step's does: the work would
    /// otherwise be reported done and never reach the branch.
    pub(super) async fn commit_phase_outcome(
        &self,
        phase_id: &str,
        phase_title: &str,
        verified: bool,
        git: GitPolicy,
    ) -> Result<(bool, String), String> {
        if !git.enabled || !self.stage_pending().await? {
            return Ok((false, String::new()));
        }
        let marker = if verified {
            ""
        } else {
            " [UNVERIFIED — phase verification failed]"
        };
        let c = self
            .commit(
                &format!(
                    "feat: {}{marker}",
                    commit_title(&format!("Phase {phase_id} — {phase_title}"))
                ),
                git,
                false,
            )
            .await?;
        if let Some(error) = c.error {
            return Err(format!(
                "Phase commit failed — is git user.name/user.email configured? {error}"
            ));
        }
        let note = if c.unsigned {
            "\n\nNOTE: commit made UNSIGNED — the signing authorization (e.g. 1Password) was \
             unavailable. If the branch needs signed commits, re-sign it before pushing (e.g. \
             git rebase --exec 'git commit --amend --no-edit -S')."
        } else if c.skipped {
            "\n\nNOTE: commit SKIPPED — the signing authorization was unavailable and this job \
             never commits unsigned. The phase's work remains uncommitted in the working tree."
        } else {
            ""
        };
        Ok((c.committed, note.to_string()))
    }

    /// Commit an iteration's work as `feat: <title> [ralph NN/total]`.
    /// `changed` is false when the turn left neither a diff nor a commit of
    /// its own, measured against the tree staged right before the turn.
    pub(super) async fn commit_step_work(
        &self,
        target: &TaskItem,
        total_items: usize,
        git: GitPolicy,
        before: &StepBefore,
    ) -> Result<StepCommit, String> {
        // With no git there is no diff to judge by, so the work is believed.
        let mut out = StepCommit {
            changed: true,
            unsigned: false,
            commit_skipped: false,
        };
        if !git.enabled {
            return Ok(out);
        }
        let staged = self.stage_pending().await?;
        if self.git_head().await? == before.head {
            let changed = self
                .changed_since_tree(before.tree.as_deref(), &before.bookkeeping)
                .await?;
            if !changed.unwrap_or(staged) {
                out.changed = false;
                return Ok(out);
            }
        }
        if staged {
            let c = self
                .commit(
                    &format!(
                        "feat: {} [ralph {}/{total_items:02}]",
                        commit_title(&target.title),
                        target.id
                    ),
                    git,
                    false,
                )
                .await?;
            if let Some(error) = c.error {
                return Err(format!(
                    "Step commit failed — is git user.name/user.email configured? {error}"
                ));
            }
            out.unsigned = c.unsigned;
            out.commit_skipped = c.skipped;
        }
        Ok(out)
    }

    /// Stage and commit whatever is pending. Never fails the run: the file is
    /// on disk either way.
    pub(super) async fn commit_best_effort(&self, message: &str, git: GitPolicy) {
        if !git.enabled {
            return;
        }
        let staged = async {
            self.git("git add -A").await?;
            Ok::<bool, String>(!ok(&self.git("git diff --cached --quiet").await?))
        };
        if let Ok(true) = staged.await {
            let _ = self.commit(&commit_title(message), git, false).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_title_cannot_break_out_of_its_quotes() {
        assert_eq!(
            commit_title("Add \"quoted\" `cmd` $HOME \\ path\nnext"),
            "Add quoted cmd HOME  pathnext"
        );
        assert_eq!(commit_title(&"x".repeat(100)).len(), 60);
        assert_eq!(commit_title("\"$`"), "coding step");
    }

    #[test]
    fn missing_ignore_entries_are_added_after_what_is_there() {
        assert_eq!(
            merge_gitignore("", &["node_modules/"]).as_deref(),
            Some(
                "# Added by the autonomous coding run: regenerable, never commit.\nnode_modules/\n"
            )
        );
        assert_eq!(
            merge_gitignore("dist\n# node_modules/\n\n", &["node_modules/", "target/"]).as_deref(),
            Some(
                "dist\n# node_modules/\n\n# Added by the autonomous coding run: regenerable, never commit.\nnode_modules/\ntarget/\n"
            )
        );
    }

    #[test]
    fn an_entry_already_ignored_with_or_without_its_slash_is_left_alone() {
        assert_eq!(merge_gitignore("node_modules\n", &["node_modules/"]), None);
        assert_eq!(
            merge_gitignore(" target/ \n", &["target/", "vendor/"]).as_deref(),
            Some(" target/\n\n# Added by the autonomous coding run: regenerable, never commit.\nvendor/\n")
        );
    }

    #[test]
    fn a_signing_failure_is_told_from_any_other() {
        let failed = |stderr: &str| CommandOutcome {
            stderr: stderr.into(),
            exit_code: Some(128),
            ..CommandOutcome::default()
        };
        assert!(looks_like_signing_failure(&failed(
            "error: gpg failed to sign the data"
        )));
        assert!(looks_like_signing_failure(&failed(
            "1Password: agent returned an error"
        )));
        assert!(!looks_like_signing_failure(&failed(
            "Author identity unknown"
        )));
        assert_eq!(git_error(&failed("  fatal: no  ")), "fatal: no");
        assert_eq!(git_error(&failed("")), "exit code 128");
    }
}
