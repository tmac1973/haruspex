//! Home dashboard aggregation service directly over `haruspex-core::db`.

use serde::Serialize;
use ts_rs::TS;

use crate::db::{CodeSessionSummary, ConversationSummary, Database, JobSummary};

#[derive(Clone, Debug, Default, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct HomeDashboardSnapshot {
    pub conversations: Vec<ConversationSummary>,
    pub jobs: Vec<JobSummary>,
    pub code_sessions: Vec<CodeSessionSummary>,
    #[ts(type = "number")]
    pub memory_count: i64,
}

/// Build a consolidated Home dashboard snapshot directly from SQLite.
pub fn build_home_snapshot(
    db: &Database,
    user: &crate::db::UserDb,
) -> Result<HomeDashboardSnapshot, String> {
    let conversations = user.list_conversations().unwrap_or_default();
    let jobs = user.list_jobs().unwrap_or_default();
    let code_sessions = user.list_code_sessions().unwrap_or_default();
    let memory_count = db.count_memories().unwrap_or(0);
    Ok(HomeDashboardSnapshot {
        conversations,
        jobs,
        code_sessions,
        memory_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_home_snapshot_from_in_memory_db() {
        let db = Database::open_in_memory();
        let user = crate::db::UserDb::over(&db);
        user.create_conversation("c1", "Hello").unwrap();
        let snap = build_home_snapshot(&db, &user).unwrap();
        assert_eq!(snap.conversations.len(), 1);
        assert_eq!(snap.memory_count, 0);
    }
}
