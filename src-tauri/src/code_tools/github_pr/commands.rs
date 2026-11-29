//! Binding a Code session to its pull request: by URL (**Link PR…**), or
//! by looking up the open PR for the session's branch after a turn.
//!
//! Each command is a thin wrapper: it reads where the session's git runs and
//! what its `origin` is, then calls a core function that takes the database
//! and a [`PrApi`], so the tests run the rules with a fake.

use super::watch::PrWatcher;
use super::{
    now_rfc3339, parse_pr_url, PrApi, PrApiFactory, PrError, PrRef, PrResult, PrState, PrTarget,
    PrVia,
};
use crate::code_tools::checkout::github_repo;
use crate::code_tools::git::{self, Place};
use crate::db::{CodeSessionPr, CodeSessionPrPatch, Database};

/// Where a session's git runs, and its folder there.
pub(crate) fn session_place(db: &Database, session_id: &str) -> Result<(Place, String), String> {
    let row = db.load_code_session(session_id)?;
    Ok((Place::new(row.wsl_distro), row.root))
}

/// The session folder's `origin` as `owner/name`, when it is on github.com.
async fn origin_repo(place: &Place, root: &str) -> Option<String> {
    let url = git::run_ok(
        place,
        root,
        &["remote", "get-url", "origin"],
        git::GIT_TIMEOUT,
        false,
    )
    .await
    .ok()?;
    github_repo(url.trim())
}

// ── The rules ───────────────────────────────────────────────────────────

/// Read `pr` and bind it to the session, replacing any PR bound before.
/// Refuses a PR that isn't open.
async fn bind(
    db: &Database,
    api: &dyn PrApi,
    session_id: &str,
    pr: PrRef,
    mcp_server_id: Option<String>,
) -> PrResult<CodeSessionPr> {
    let via = api.via(pr.repo.clone()).await?;
    let snap = api.snapshot(via, pr.clone()).await?;
    match snap.state {
        PrState::Open => {}
        PrState::Merged => return Err(PrError::Github("That PR is merged.".into())),
        PrState::Closed => return Err(PrError::Github("That PR is closed.".into())),
    }
    let access = api
        .access(via, pr.repo.clone(), Some(snap.author.clone()))
        .await?;
    let row = CodeSessionPr::new(
        session_id,
        snap,
        via,
        mcp_server_id,
        access.login,
        access.can_push,
        now_rfc3339(),
    );
    db.put_code_session_pr(&row).map_err(PrError::Io)?;
    Ok(row)
}

/// **Link PR…**: bind the PR at `url`, which must be in the session's own
/// repository (`origin`).
pub(crate) async fn link(
    db: &Database,
    api: &dyn PrApi,
    session_id: &str,
    url: &str,
    mcp_server_id: Option<String>,
    origin: Option<String>,
) -> PrResult<CodeSessionPr> {
    let pr = parse_pr_url(url)
        .ok_or_else(|| PrError::Github("That isn't a link to a GitHub pull request.".into()))?;
    if origin.as_deref() != Some(pr.repo.as_str()) {
        return Err(PrError::WrongRepo);
    }
    bind(db, api, session_id, pr, mcp_server_id).await
}

/// After a turn: the session's PR. A bound open PR is kept, whatever its
/// branch, with no GitHub call: a lookup never replaces it. Otherwise the
/// open PR for `branch` is bound, if there is one. Nothing on the default
/// branch, or in a folder whose `origin` isn't on github.com.
pub(crate) async fn find(
    db: &Database,
    api: &dyn PrApi,
    session_id: &str,
    branch: &str,
    default_branch: Option<&str>,
    mcp_server_id: Option<String>,
    origin: Option<String>,
) -> PrResult<Option<CodeSessionPr>> {
    if let Some(row) = db.code_session_pr(session_id).map_err(PrError::Io)? {
        if row.is_open() {
            return Ok(Some(row));
        }
    }
    if branch.is_empty() || default_branch == Some(branch) {
        return Ok(None);
    }
    let Some(repo) = origin else {
        return Ok(None);
    };
    let via = api.via(repo.clone()).await?;
    let Some(found) = api.find_for_branch(via, repo, branch.to_string()).await? else {
        return Ok(None);
    };
    bind(db, api, session_id, found.pr, mcp_server_id)
        .await
        .map(Some)
}

/// The Auto-merge switch: turn GitHub's auto-merge on or off for the
/// session's PR (on a merge-queue base, queue it or take it out). Needs gh:
/// the MCP server has no tool for it. Saves the switch and what GitHub now
/// says, and returns the row.
pub(crate) async fn set_auto_merge(
    db: &Database,
    api: &dyn PrApi,
    session_id: &str,
    enabled: bool,
) -> PrResult<CodeSessionPr> {
    let row = db
        .code_session_pr(session_id)
        .map_err(PrError::Io)?
        .ok_or_else(|| PrError::Github("This session has no PR.".into()))?;
    let pr = PrRef {
        repo: row.repo.clone(),
        number: row.number,
    };
    // A PR read over MCP may have gh signed in since.
    let via = match row.via {
        PrVia::Gh => PrVia::Gh,
        PrVia::Mcp => api.via(pr.repo.clone()).await?,
    };
    if via != PrVia::Gh {
        return Err(PrError::NeedsGh);
    }
    let mut snap = api.snapshot(via, pr).await?;
    api.set_auto_merge(via, snap.clone(), enabled)
        .await
        .map_err(|e| match e {
            PrError::Github(m) if m.contains("clean status") => PrError::Github(
                "It can be merged now, so there is nothing to wait for: merge it on GitHub.".into(),
            ),
            other => other,
        })?;
    // What GitHub now says, until the next poll reads it back.
    if snap.merge_queue_base {
        snap.is_merge_queue = enabled;
    } else {
        snap.auto_merge_enabled = enabled;
    }
    let patch = CodeSessionPrPatch {
        via: Some(via),
        auto_merge: Some(enabled),
        snapshot: Some(snap),
        next_poll_at: Some(None),
        ..Default::default()
    };
    db.patch_code_session_pr(session_id, &patch)
        .map_err(PrError::Io)?
        .ok_or(PrError::NotFound)
}

// ── Commands ────────────────────────────────────────────────────────────

fn api_for(
    factory: &PrApiFactory,
    place: Place,
    mcp_server_id: &Option<String>,
) -> std::sync::Arc<dyn PrApi> {
    factory(PrTarget {
        place,
        mcp_server: mcp_server_id.clone(),
    })
}

/// The session's bound PR, if any.
#[tauri::command]
pub async fn code_pr_get(
    db: tauri::State<'_, Database>,
    session_id: String,
) -> Result<Option<CodeSessionPr>, String> {
    db.code_session_pr(&session_id)
}

/// Bind the PR at `url` to the session. `mcp_server_id`: the GitHub MCP
/// server to fall back on when gh can't be used.
#[tauri::command]
pub async fn code_pr_link(
    db: tauri::State<'_, Database>,
    factory: tauri::State<'_, PrApiFactory>,
    session_id: String,
    url: String,
    mcp_server_id: Option<String>,
) -> Result<CodeSessionPr, String> {
    let (place, root) = session_place(&db, &session_id)?;
    let origin = origin_repo(&place, &root).await;
    let api = api_for(&factory, place, &mcp_server_id);
    Ok(link(&db, &*api, &session_id, &url, mcp_server_id, origin).await?)
}

/// After a turn: keep the session's open PR, or bind the open PR for
/// `branch`.
#[tauri::command]
pub async fn code_pr_find(
    db: tauri::State<'_, Database>,
    factory: tauri::State<'_, PrApiFactory>,
    session_id: String,
    branch: String,
    mcp_server_id: Option<String>,
) -> Result<Option<CodeSessionPr>, String> {
    // A bound open PR needs no git or GitHub call at all.
    if let Some(row) = db.code_session_pr(&session_id)? {
        if row.is_open() {
            return Ok(Some(row));
        }
    }
    let (place, root) = session_place(&db, &session_id)?;
    let default_branch = git::status_in(&place, &root)
        .await
        .ok()
        .flatten()
        .and_then(|s| s.default_branch);
    let origin = origin_repo(&place, &root).await;
    let api = api_for(&factory, place, &mcp_server_id);
    Ok(find(
        &db,
        &*api,
        &session_id,
        &branch,
        default_branch.as_deref(),
        mcp_server_id,
        origin,
    )
    .await?)
}

/// The badge's Auto-merge switch.
#[tauri::command]
pub async fn code_pr_set_auto_merge(
    db: tauri::State<'_, Database>,
    factory: tauri::State<'_, PrApiFactory>,
    watcher: tauri::State<'_, std::sync::Arc<PrWatcher>>,
    session_id: String,
    enabled: bool,
) -> Result<CodeSessionPr, String> {
    let (place, _) = session_place(&db, &session_id)?;
    let mcp = db
        .code_session_pr(&session_id)?
        .and_then(|row| row.mcp_server_id);
    let api = api_for(&factory, place, &mcp);
    let row = set_auto_merge(&db, &*api, &session_id, enabled).await?;
    watcher.nudge();
    Ok(row)
}

/// Stop watching the session's PR and forget it.
#[tauri::command]
pub async fn code_pr_unlink(
    db: tauri::State<'_, Database>,
    session_id: String,
) -> Result<(), String> {
    db.delete_code_session_pr(&session_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_tools::github_pr::{FoundPr, Mergeable, PrAccess, PrSnapshot};
    use crate::server_util::BoxFuture;
    use std::sync::Mutex;

    /// Answers from canned values and counts its GitHub calls.
    struct FakeApi {
        via: PrResult<PrVia>,
        state: PrState,
        author: String,
        found: Option<FoundPr>,
        merge_queue_base: bool,
        merge: PrResult<()>,
        calls: Mutex<Vec<String>>,
    }

    impl FakeApi {
        fn open() -> Self {
            Self {
                via: Ok(PrVia::Gh),
                state: PrState::Open,
                author: "tmac1973".into(),
                found: None,
                merge_queue_base: false,
                merge: Ok(()),
                calls: Mutex::default(),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn note(&self, call: &str) {
            self.calls.lock().unwrap().push(call.into());
        }
    }

    fn snap(pr: PrRef, state: PrState, author: &str) -> PrSnapshot {
        PrSnapshot {
            url: format!("https://github.com/{}/pull/{}", pr.repo, pr.number),
            pr,
            node_id: "PR_x".into(),
            title: "A change".into(),
            state,
            head_branch: "feature".into(),
            head_sha: "abc".into(),
            base_branch: "main".into(),
            mergeable: Mergeable::Clean,
            checks: vec![],
            comments: vec![],
            auto_merge_enabled: false,
            is_merge_queue: false,
            merge_queue_base: false,
            author: author.into(),
            fetched_at: "2026-11-28T00:00:00Z".into(),
        }
    }

    impl PrApi for FakeApi {
        fn via(&self, _repo: String) -> BoxFuture<PrResult<PrVia>> {
            self.note("via");
            let v = self.via.clone();
            Box::pin(async move { v })
        }

        fn access(
            &self,
            via: PrVia,
            _repo: String,
            pr_author: Option<String>,
        ) -> BoxFuture<PrResult<PrAccess>> {
            self.note("access");
            Box::pin(async move {
                Ok(PrAccess {
                    login: "tmac1973".into(),
                    can_push: pr_author.as_deref() == Some("tmac1973"),
                    via,
                })
            })
        }

        fn find_for_branch(
            &self,
            _via: PrVia,
            _repo: String,
            _branch: String,
        ) -> BoxFuture<PrResult<Option<FoundPr>>> {
            self.note("find");
            let f = self.found.clone();
            Box::pin(async move { Ok(f) })
        }

        fn snapshot(&self, _via: PrVia, pr: PrRef) -> BoxFuture<PrResult<PrSnapshot>> {
            self.note("snapshot");
            let mut s = snap(pr, self.state, &self.author);
            s.merge_queue_base = self.merge_queue_base;
            Box::pin(async move { Ok(s) })
        }

        fn failed_log(
            &self,
            _via: PrVia,
            _repo: String,
            _run_id: Option<u64>,
            _job_id: u64,
        ) -> BoxFuture<PrResult<String>> {
            unreachable!()
        }

        fn set_auto_merge(
            &self,
            via: PrVia,
            _snap: PrSnapshot,
            on: bool,
        ) -> BoxFuture<PrResult<()>> {
            self.note(&format!("auto-merge {via:?} {on}"));
            let r = self.merge.clone();
            Box::pin(async move { r })
        }
    }

    const REPO: &str = "tmac1973/haruspex";
    const URL: &str = "https://github.com/tmac1973/haruspex/pull/7";

    fn db_with_session() -> (Database, String) {
        let db = Database::open_in_memory();
        let dir = std::env::temp_dir();
        let row = db
            .create_code_session(dir.to_str().unwrap(), None, None)
            .unwrap();
        (db, row.id)
    }

    fn origin() -> Option<String> {
        Some(REPO.into())
    }

    #[tokio::test]
    async fn link_binds_an_open_pr_with_switches_off() {
        let (db, id) = db_with_session();
        let api = FakeApi::open();
        let row = link(&db, &api, &id, URL, Some("mcp-1".into()), origin())
            .await
            .unwrap();
        assert_eq!((row.repo.as_str(), row.number), (REPO, 7));
        assert_eq!(row.head_branch, "feature");
        assert_eq!(row.via, PrVia::Gh);
        assert_eq!(row.mcp_server_id.as_deref(), Some("mcp-1"));
        assert_eq!(row.login, "tmac1973");
        assert!(row.can_push);
        assert!(!row.auto_fix && !row.auto_merge);
        assert_eq!(db.code_session_pr(&id).unwrap(), Some(row));
    }

    #[tokio::test]
    async fn link_refuses_another_repo_and_closed_prs() {
        let (db, id) = db_with_session();
        let api = FakeApi::open();
        let other = "https://github.com/someone/else/pull/7";
        assert_eq!(
            link(&db, &api, &id, other, None, origin()).await,
            Err(PrError::WrongRepo)
        );
        assert_eq!(
            link(&db, &api, &id, URL, None, None).await,
            Err(PrError::WrongRepo),
            "a folder with no GitHub origin"
        );
        assert!(api.calls().is_empty(), "refused before any GitHub call");
        assert!(matches!(
            link(
                &db,
                &api,
                &id,
                "https://github.com/tmac1973/haruspex/issues/7",
                None,
                origin()
            )
            .await,
            Err(PrError::Github(_))
        ));

        let closed = FakeApi {
            state: PrState::Closed,
            ..FakeApi::open()
        };
        assert_eq!(
            link(&db, &closed, &id, URL, None, origin()).await,
            Err(PrError::Github("That PR is closed.".into()))
        );
        let merged = FakeApi {
            state: PrState::Merged,
            ..FakeApi::open()
        };
        assert_eq!(
            link(&db, &merged, &id, URL, None, origin()).await,
            Err(PrError::Github("That PR is merged.".into()))
        );
        assert_eq!(db.code_session_pr(&id).unwrap(), None);
    }

    #[tokio::test]
    async fn link_records_push_access_from_the_author() {
        let (db, id) = db_with_session();
        let api = FakeApi {
            author: "someone-else".into(),
            ..FakeApi::open()
        };
        let row = link(&db, &api, &id, URL, None, origin()).await.unwrap();
        assert!(!row.can_push);
    }

    #[tokio::test]
    async fn find_skips_the_default_branch_and_foreign_origins() {
        let (db, id) = db_with_session();
        let api = FakeApi::open();
        assert_eq!(
            find(&db, &api, &id, "main", Some("main"), None, origin()).await,
            Ok(None)
        );
        assert_eq!(
            find(&db, &api, &id, "feature", Some("main"), None, None).await,
            Ok(None)
        );
        assert_eq!(
            find(&db, &api, &id, "", None, None, origin()).await,
            Ok(None)
        );
        assert!(api.calls().is_empty());
    }

    #[tokio::test]
    async fn find_binds_the_branchs_open_pr() {
        let (db, id) = db_with_session();
        let none = FakeApi::open();
        assert_eq!(
            find(&db, &none, &id, "feature", Some("main"), None, origin()).await,
            Ok(None)
        );
        let api = FakeApi {
            found: Some(FoundPr {
                pr: PrRef {
                    repo: REPO.into(),
                    number: 7,
                },
                url: URL.into(),
            }),
            ..FakeApi::open()
        };
        let row = find(&db, &api, &id, "feature", Some("main"), None, origin())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.number, 7);
        assert_eq!(db.code_session_pr(&id).unwrap(), Some(row));
    }

    #[tokio::test]
    async fn find_keeps_a_bound_open_pr_on_any_branch() {
        let (db, id) = db_with_session();
        link(&db, &FakeApi::open(), &id, URL, None, origin())
            .await
            .unwrap();
        let api = FakeApi::open();
        for branch in ["feature", "another"] {
            let row = find(&db, &api, &id, branch, Some("main"), None, origin())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.number, 7, "{branch}");
        }
        assert!(api.calls().is_empty(), "no GitHub call for a bound open PR");
    }

    #[tokio::test]
    async fn find_replaces_a_merged_pr() {
        let (db, id) = db_with_session();
        let mut row = link(&db, &FakeApi::open(), &id, URL, None, origin())
            .await
            .unwrap();
        row.snapshot.as_mut().unwrap().state = PrState::Merged;
        db.put_code_session_pr(&row).unwrap();

        let api = FakeApi {
            found: Some(FoundPr {
                pr: PrRef {
                    repo: REPO.into(),
                    number: 8,
                },
                url: "https://github.com/tmac1973/haruspex/pull/8".into(),
            }),
            ..FakeApi::open()
        };
        let next = find(&db, &api, &id, "next", Some("main"), None, origin())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(next.number, 8);
        assert_eq!(api.calls(), ["via", "find", "via", "snapshot", "access"]);
    }

    #[tokio::test]
    async fn find_reports_no_backend() {
        let (db, id) = db_with_session();
        let api = FakeApi {
            via: Err(PrError::Unavailable),
            ..FakeApi::open()
        };
        assert_eq!(
            find(&db, &api, &id, "feature", Some("main"), None, origin()).await,
            Err(PrError::Unavailable)
        );
    }

    /// By hand: `HARUSPEX_LIVE_PR=<url> cargo test commands::tests::live -- --ignored
    /// --nocapture`. Binds that PR through the real gh, then finds it again
    /// by its branch.
    #[tokio::test]
    #[ignore]
    async fn live() {
        use crate::code_tools::github_pr::{gh::PlaceRunner, PrClient};
        let url = std::env::var("HARUSPEX_LIVE_PR").expect("HARUSPEX_LIVE_PR");
        let pr = parse_pr_url(&url).expect("a PR URL");
        let api = PrClient::new(std::sync::Arc::new(PlaceRunner::new(Place::Host)), None);
        let (db, id) = db_with_session();
        let row = link(&db, &api, &id, &url, None, Some(pr.repo.clone()))
            .await
            .unwrap();
        eprintln!("linked: {row:#?}");
        db.delete_code_session_pr(&id).unwrap();
        let found = find(
            &db,
            &api,
            &id,
            &row.head_branch,
            Some("main"),
            None,
            Some(pr.repo),
        )
        .await
        .unwrap()
        .expect("found by branch");
        assert_eq!(found.number, row.number);
    }

    // ── Auto-merge ──────────────────────────────────────────────────────

    async fn bound(db: &Database, id: &str, via: PrVia) {
        link(db, &FakeApi::open(), id, URL, None, origin())
            .await
            .unwrap();
        db.patch_code_session_pr(
            id,
            &CodeSessionPrPatch {
                via: Some(via),
                next_poll_at: Some(Some("2026-11-28T12:05:00Z".into())),
                ..Default::default()
            },
        )
        .unwrap();
    }

    #[tokio::test]
    async fn auto_merge_on_and_off_over_gh() {
        let (db, id) = db_with_session();
        bound(&db, &id, PrVia::Gh).await;
        let api = FakeApi::open();
        let row = set_auto_merge(&db, &api, &id, true).await.unwrap();
        assert!(row.auto_merge);
        assert!(row.snapshot.as_ref().unwrap().auto_merge_enabled);
        assert_eq!(row.next_poll_at, None, "polled again at once");
        assert_eq!(api.calls(), ["snapshot", "auto-merge Gh true"]);

        let row = set_auto_merge(&db, &api, &id, false).await.unwrap();
        assert!(!row.auto_merge);
        assert!(!row.snapshot.unwrap().auto_merge_enabled);
    }

    #[tokio::test]
    async fn auto_merge_on_a_queue_base_queues_it() {
        let (db, id) = db_with_session();
        bound(&db, &id, PrVia::Gh).await;
        let api = FakeApi {
            merge_queue_base: true,
            ..FakeApi::open()
        };
        let snap = set_auto_merge(&db, &api, &id, true)
            .await
            .unwrap()
            .snapshot
            .unwrap();
        assert!(snap.is_merge_queue && !snap.auto_merge_enabled);
    }

    #[tokio::test]
    async fn auto_merge_needs_gh() {
        let (db, id) = db_with_session();
        bound(&db, &id, PrVia::Mcp).await;
        let still_mcp = FakeApi {
            via: Ok(PrVia::Mcp),
            ..FakeApi::open()
        };
        assert_eq!(
            set_auto_merge(&db, &still_mcp, &id, true).await,
            Err(PrError::NeedsGh)
        );
        assert!(!db.code_session_pr(&id).unwrap().unwrap().auto_merge);

        // Signed in to gh since: it switches over and turns it on.
        let gh_now = FakeApi::open();
        let row = set_auto_merge(&db, &gh_now, &id, true).await.unwrap();
        assert_eq!(row.via, PrVia::Gh);
        assert!(row.auto_merge);
        assert_eq!(gh_now.calls(), ["via", "snapshot", "auto-merge Gh true"]);
    }

    #[tokio::test]
    async fn auto_merge_refusals_say_why() {
        let (db, id) = db_with_session();
        assert!(matches!(
            set_auto_merge(&db, &FakeApi::open(), &id, true).await,
            Err(PrError::Github(_))
        ));
        bound(&db, &id, PrVia::Gh).await;
        let clean = FakeApi {
            merge: Err(PrError::Github(
                "Pull request Pull request is in clean status (enablePullRequestAutoMerge)".into(),
            )),
            ..FakeApi::open()
        };
        assert_eq!(
            set_auto_merge(&db, &clean, &id, true).await,
            Err(PrError::Github(
                "It can be merged now, so there is nothing to wait for: merge it on GitHub.".into()
            ))
        );
        let row = db.code_session_pr(&id).unwrap().unwrap();
        assert!(!row.auto_merge, "nothing saved when GitHub refuses");
    }
}
