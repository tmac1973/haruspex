//! Which App Toolchest app a repository deploys to (`deploy_targets`). The
//! rules (creating the app, its git credential) are `app_toolchest`'s in
//! haruspex-services; this only reads and writes the rows.

use super::*;
use rusqlite::{params, OptionalExtension};

/// A repository's app. All its worktrees share it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployTarget {
    /// Names its credential.
    pub id: String,
    /// The canonical shared `.git` folder, in its place's spelling. With
    /// `wsl_distro`, the key.
    pub repo_dir: String,
    /// Windows: the WSL distro the repository is in.
    pub wsl_distro: Option<String>,
    /// The App Toolchest connection's MCP server.
    pub server_id: String,
    pub app: String,
    pub template: String,
    /// The app's repository, without a token.
    pub git_url: String,
    pub preview_url: Option<String>,
    pub live_url: Option<String>,
    /// The local branch that deploys.
    pub branch: String,
    /// RFC 3339.
    pub created_at: String,
    /// The id App Toolchest gives itself, which stays when its address
    /// changes. None for one made before Haruspex kept it.
    pub toolchest_id: Option<String>,
}

const COLUMNS: &str = "id, repo_dir, wsl_distro, server_id, app, template, git_url, preview_url, \
     live_url, branch, created_at, toolchest_id";

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DeployTarget> {
    let distro: String = row.get(2)?;
    Ok(DeployTarget {
        id: row.get(0)?,
        repo_dir: row.get(1)?,
        wsl_distro: (!distro.is_empty()).then_some(distro),
        server_id: row.get(3)?,
        app: row.get(4)?,
        template: row.get(5)?,
        git_url: row.get(6)?,
        preview_url: row.get(7)?,
        live_url: row.get(8)?,
        branch: row.get(9)?,
        created_at: row.get(10)?,
        toolchest_id: row.get(11)?,
    })
}

impl UserDb {
    pub fn deploy_target(
        &self,
        repo_dir: &str,
        wsl_distro: Option<&str>,
    ) -> Result<Option<DeployTarget>, String> {
        self.conn()
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM deploy_targets WHERE repo_dir = ?1 AND wsl_distro = ?2"
                ),
                params![repo_dir, wsl_distro.unwrap_or_default()],
                read_row,
            )
            .optional()
            .map_err(|e| format!("Reading a project's app failed: {e}"))
    }

    pub fn deploy_targets(&self) -> Result<Vec<DeployTarget>, String> {
        let fail = |e: rusqlite::Error| format!("Reading the projects' apps failed: {e}");
        let conn = self.conn();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM deploy_targets ORDER BY created_at, id"
            ))
            .map_err(fail)?;
        let rows = stmt.query_map([], read_row).map_err(fail)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(fail)
    }

    /// Save `t`, replacing its repository's earlier one.
    pub fn put_deploy_target(&self, t: &DeployTarget) -> Result<(), String> {
        self.conn()
            .execute(
                &format!(
                    "INSERT OR REPLACE INTO deploy_targets ({COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
                ),
                params![
                    t.id,
                    t.repo_dir,
                    t.wsl_distro.as_deref().unwrap_or_default(),
                    t.server_id,
                    t.app,
                    t.template,
                    t.git_url,
                    t.preview_url,
                    t.live_url,
                    t.branch,
                    t.created_at,
                    t.toolchest_id,
                ],
            )
            .map(|_| ())
            .map_err(|e| format!("Saving a project's app failed: {e}"))
    }

    pub fn delete_deploy_target(&self, id: &str) -> Result<(), String> {
        self.conn()
            .execute("DELETE FROM deploy_targets WHERE id = ?1", params![id])
            .map(|_| ())
            .map_err(|e| format!("Forgetting a project's app failed: {e}"))
    }
}
