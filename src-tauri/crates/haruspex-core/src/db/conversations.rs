use super::*;
use rusqlite::params;

impl UserDb {
    pub fn list_conversations(&self) -> Result<Vec<ConversationSummary>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                // A notebook's own chat lives with its notebook, not in Chat.
                "SELECT id, title, created_at, updated_at, unread, working_dir FROM conversations \
                 WHERE notebook_id IS NULL ORDER BY updated_at DESC",
            )
            .map_err(|e| format!("Query failed: {}", e))?;

        let rows = stmt
            .query_map([], |row| {
                Ok(ConversationSummary {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    created_at: row.get(2)?,
                    updated_at: row.get(3)?,
                    unread: row.get::<_, i64>(4)? != 0,
                    working_dir: row.get(5)?,
                })
            })
            .map_err(|e| format!("Query failed: {}", e))?;

        let mut conversations = Vec::new();
        for row in rows {
            conversations.push(row.map_err(|e| format!("Row read failed: {}", e))?);
        }
        Ok(conversations)
    }

    pub fn get_conversation(&self, id: &str) -> Result<ConversationWithMessages, String> {
        let conn = self.conn();

        let (title, created_at, updated_at) = conn
            .query_row(
                "SELECT title, created_at, updated_at FROM conversations WHERE id = ?1",
                params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .map_err(|e| format!("Conversation not found: {}", e))?;

        let mut stmt = conn
            .prepare(
                "SELECT id, conversation_id, role, content, tool_calls, tool_call_id, created_at, sort_order, steps, went_on
                 FROM messages WHERE conversation_id = ?1 ORDER BY sort_order ASC",
            )
            .map_err(|e| format!("Query failed: {}", e))?;

        let messages = stmt
            .query_map(params![id], |row| {
                Ok(DbMessage {
                    id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    role: row.get(2)?,
                    content: row.get(3)?,
                    tool_calls: row.get(4)?,
                    tool_call_id: row.get(5)?,
                    created_at: row.get(6)?,
                    sort_order: row.get(7)?,
                    steps: row.get(8)?,
                    went_on: row.get(9)?,
                })
            })
            .map_err(|e| format!("Query failed: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Row read failed: {}", e))?;

        Ok(ConversationWithMessages {
            id: id.to_string(),
            title,
            created_at,
            updated_at,
            messages,
        })
    }

    /// The conversation a notebook's agent chat is kept in (`notebook-<id>`),
    /// made the first time. Memory never reads it: it is about the notebook.
    pub fn conversation_for_notebook(&self, notebook_id: &str) -> Result<String, String> {
        let conn = self.conn();
        let title: String = conn
            .query_row(
                "SELECT title FROM notebooks WHERE id = ?1",
                params![notebook_id],
                |r| r.get(0),
            )
            .map_err(|_| format!("No notebook {notebook_id}."))?;
        let id = format!("notebook-{notebook_id}");
        let now = chrono_now();
        conn.execute(
            "INSERT OR IGNORE INTO conversations
             (id, title, created_at, updated_at, notebook_id, memory_enabled, working_dir)
             VALUES (?1, ?2, ?3, ?3, ?4, 0, '')",
            params![id, format!("Notebook: {title}"), now, notebook_id],
        )
        .map_err(|e| format!("Insert failed: {}", e))?;
        Ok(id)
    }

    pub fn create_conversation(&self, id: &str, title: &str) -> Result<(), String> {
        let conn = self.conn();
        let now = chrono_now();
        // Idempotent: a remote chat session derives its conversation id from
        // its own id, so the same id legitimately recurs after a restart and
        // "create it if it isn't there" is the honest operation. Local chat
        // mints a fresh UUID per conversation and is unaffected.
        // It starts with no folder (`''`), not NULL: NULL marks a chat saved
        // before each had its own, which `adopt_conversation_working_dir`
        // would hand the window's old shared folder.
        conn.execute(
            "INSERT OR IGNORE INTO conversations (id, title, created_at, updated_at, working_dir) \
             VALUES (?1, ?2, ?3, ?4, '')",
            params![id, title, now, now],
        )
        .map_err(|e| format!("Insert failed: {}", e))?;
        Ok(())
    }

    pub fn save_message(
        &self,
        conversation_id: &str,
        role: &str,
        content: &str,
        tool_calls: Option<&str>,
        tool_call_id: Option<&str>,
        steps: Option<&str>,
    ) -> Result<i64, String> {
        let conn = self.conn();
        let now = chrono_now();

        // Get next sort_order
        let sort_order: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM messages WHERE conversation_id = ?1",
                params![conversation_id],
                |row| row.get(0),
            )
            .map_err(|e| format!("Query failed: {}", e))?;

        conn.execute(
            "INSERT INTO messages (conversation_id, role, content, tool_calls, tool_call_id, created_at, sort_order, steps)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![conversation_id, role, content, tool_calls, tool_call_id, now, sort_order, steps],
        )
        .map_err(|e| format!("Insert failed: {}", e))?;

        // Update conversation timestamp
        conn.execute(
            "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
            params![now, conversation_id],
        )
        .map_err(|e| format!("Update failed: {}", e))?;

        Ok(conn.last_insert_rowid())
    }

    /// Save what the user sent into a running turn, as that turn takes it in:
    /// after the message the turn is working on, which is marked as having
    /// gone on. A message left without an answer is otherwise one whose turn
    /// failed or was stopped.
    pub fn save_steering(&self, conversation_id: &str, content: &str) -> Result<i64, String> {
        self.conn()
            .execute(
                "UPDATE messages SET went_on = 1 WHERE role = 'user' AND id =
                     (SELECT id FROM messages WHERE conversation_id = ?1
                      ORDER BY sort_order DESC LIMIT 1)",
                params![conversation_id],
            )
            .map_err(|e| format!("Update failed: {}", e))?;
        self.save_message(conversation_id, "user", content, None, None, None)
    }

    pub fn rename_conversation(&self, id: &str, title: &str) -> Result<(), String> {
        let conn = self.conn();
        conn.execute(
            "UPDATE conversations SET title = ?1 WHERE id = ?2",
            params![title, id],
        )
        .map_err(|e| format!("Update failed: {}", e))?;
        Ok(())
    }

    pub fn set_conversation_unread(&self, id: &str, unread: bool) -> Result<(), String> {
        let conn = self.conn();
        conn.execute(
            "UPDATE conversations SET unread = ?1 WHERE id = ?2",
            params![unread as i64, id],
        )
        .map_err(|e| format!("Update failed: {}", e))?;
        Ok(())
    }

    /// The chat's folder, if it has one, and whether it is a notebook's chat.
    pub fn conversation_folder(&self, id: &str) -> Result<(Option<String>, bool), String> {
        let conn = self.conn();
        conn.query_row(
            "SELECT working_dir, notebook_id IS NOT NULL FROM conversations WHERE id = ?1",
            params![id],
            |row| {
                let dir: Option<String> = row.get(0)?;
                Ok((dir.filter(|d| !d.trim().is_empty()), row.get::<_, bool>(1)?))
            },
        )
        .map_err(|e| format!("Conversation {id}: {e}"))
    }

    /// `path` is the chat's folder, or `""` for none. NULL is a chat saved
    /// before each had its own, until `adopt_conversation_working_dir`.
    pub fn set_conversation_working_dir(&self, id: &str, path: &str) -> Result<(), String> {
        let conn = self.conn();
        conn.execute(
            "UPDATE conversations SET working_dir = ?1 WHERE id = ?2",
            params![path, id],
        )
        .map_err(|e| format!("Update failed: {}", e))?;
        Ok(())
    }

    /// Give every chat that has no folder of its own yet `path` (`""` for
    /// none): the one folder all chats shared before each had its own.
    pub fn adopt_conversation_working_dir(&self, path: &str) -> Result<(), String> {
        let conn = self.conn();
        conn.execute(
            "UPDATE conversations SET working_dir = ?1 WHERE working_dir IS NULL",
            params![path],
        )
        .map_err(|e| format!("Update failed: {}", e))?;
        Ok(())
    }

    pub fn delete_conversation(&self, id: &str) -> Result<(), String> {
        let conn = self.conn();
        conn.execute("DELETE FROM conversations WHERE id = ?1", params![id])
            .map_err(|e| format!("Delete failed: {}", e))?;
        Ok(())
    }

    /// The chats whose messages (the user's, or an answer) match every word
    /// of `query`, as prefixes; most matches first. Empty for a query with no
    /// words.
    pub fn search_conversations(&self, query: &str) -> Result<Vec<String>, String> {
        let Some(fts) = super::camera_events::fts_query(query) else {
            return Ok(Vec::new());
        };
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT conversation_id FROM messages_fts WHERE messages_fts MATCH ?1
                 GROUP BY conversation_id ORDER BY count(*) DESC LIMIT 500",
            )
            .map_err(|e| format!("Search failed: {e}"))?;
        let ids = stmt
            .query_map(params![fts], |r| r.get::<_, String>(0))
            .map_err(|e| format!("Search failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Search failed: {e}"))?;
        Ok(ids)
    }

    /// Delete every chat the Chat tab lists. A notebook's own chat isn't one:
    /// it goes when its notebook does.
    pub fn clear_all_conversations(&self) -> Result<(), String> {
        let conn = self.conn();
        conn.execute_batch(
            "BEGIN;
             DELETE FROM messages WHERE conversation_id IN
                 (SELECT id FROM conversations WHERE notebook_id IS NULL);
             DELETE FROM conversations WHERE notebook_id IS NULL;
             COMMIT;",
        )
        .map_err(|e| format!("Clear failed: {}", e))?;
        Ok(())
    }

    /// Replace a conversation's messages (compaction), numbering them from 1.
    ///
    /// The memory watermark follows: the new numbers start again, so a mark
    /// left at the old ones would make extraction skip every turn after the
    /// rewrite until the count caught up. A fully extracted conversation stays
    /// fully extracted; otherwise every kept message is offered again, which
    /// the extraction's repeat check absorbs.
    pub fn replace_messages(
        &self,
        conversation_id: &str,
        messages: &[MessageInput],
    ) -> Result<(), String> {
        let mut conn = self.conn();
        let now = chrono_now();

        // One transaction: a failure partway through the inserts must not
        // leave the conversation with the old messages deleted and only a
        // prefix of the new ones written.
        let tx = conn
            .transaction()
            .map_err(|e| format!("Transaction failed: {}", e))?;

        let (old_last, mark): (i64, i64) = tx
            .query_row(
                "SELECT COALESCE((SELECT MAX(sort_order) FROM messages WHERE conversation_id = ?1), 0),
                        COALESCE((SELECT memory_extracted_to FROM conversations WHERE id = ?1), -1)",
                params![conversation_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| format!("Query failed: {}", e))?;
        let new_mark = if mark >= old_last {
            messages.len() as i64
        } else {
            -1
        };

        tx.execute(
            "DELETE FROM messages WHERE conversation_id = ?1",
            params![conversation_id],
        )
        .map_err(|e| format!("Delete failed: {}", e))?;

        for (i, msg) in messages.iter().enumerate() {
            tx.execute(
                "INSERT INTO messages (conversation_id, role, content, tool_calls, tool_call_id, created_at, sort_order, steps)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    conversation_id,
                    msg.role,
                    msg.content,
                    msg.tool_calls,
                    msg.tool_call_id,
                    now,
                    i as i64 + 1,
                    msg.steps
                ],
            )
            .map_err(|e| format!("Insert failed: {}", e))?;
        }

        tx.execute(
            "UPDATE conversations SET updated_at = ?1, memory_extracted_to = ?2 WHERE id = ?3",
            params![now, new_mark, conversation_id],
        )
        .map_err(|e| format!("Update failed: {}", e))?;

        tx.commit().map_err(|e| format!("Commit failed: {}", e))?;

        Ok(())
    }

    /// Save `summary` as a system message just before `message_id`: the model
    /// reads a chat from its latest summary on, and every message stays saved.
    ///
    /// The memory watermark moves with the message it stands on.
    pub fn insert_summary_before(
        &self,
        conversation_id: &str,
        message_id: i64,
        summary: &str,
    ) -> Result<(), String> {
        let mut conn = self.conn();
        let tx = conn
            .transaction()
            .map_err(|e| format!("Transaction failed: {}", e))?;
        let at: i64 = tx
            .query_row(
                "SELECT sort_order FROM messages WHERE id = ?1 AND conversation_id = ?2",
                params![message_id, conversation_id],
                |row| row.get(0),
            )
            .map_err(|_| "The chat changed while it was being summarised.".to_string())?;
        tx.execute(
            "UPDATE messages SET sort_order = sort_order + 1
             WHERE conversation_id = ?1 AND sort_order >= ?2",
            params![conversation_id, at],
        )
        .map_err(|e| format!("Update failed: {}", e))?;
        tx.execute(
            "UPDATE conversations SET memory_extracted_to = memory_extracted_to + 1
             WHERE id = ?1 AND memory_extracted_to >= ?2",
            params![conversation_id, at],
        )
        .map_err(|e| format!("Update failed: {}", e))?;
        tx.execute(
            "INSERT INTO messages (conversation_id, role, content, created_at, sort_order)
             VALUES (?1, 'system', ?2, ?3, ?4)",
            params![conversation_id, summary, chrono_now(), at],
        )
        .map_err(|e| format!("Insert failed: {}", e))?;
        tx.commit().map_err(|e| format!("Commit failed: {}", e))
    }

    /// Keep a conversation's first `keep` messages and delete the rest: Edit
    /// and Retry in the Chat tab.
    ///
    /// The memory watermark comes down to the last kept message. A new
    /// message takes the next `sort_order` after the kept ones, so a watermark
    /// left above it would make extraction skip every turn sent after the cut.
    pub fn truncate_messages(&self, conversation_id: &str, keep: i64) -> Result<(), String> {
        let mut conn = self.conn();
        let tx = conn
            .transaction()
            .map_err(|e| format!("Transaction failed: {}", e))?;

        let last_kept: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(sort_order), 0) FROM (
                     SELECT sort_order FROM messages WHERE conversation_id = ?1
                     ORDER BY sort_order LIMIT ?2)",
                params![conversation_id, keep.max(0)],
                |row| row.get(0),
            )
            .map_err(|e| format!("Query failed: {}", e))?;

        tx.execute(
            "DELETE FROM messages WHERE conversation_id = ?1 AND sort_order > ?2",
            params![conversation_id, last_kept],
        )
        .map_err(|e| format!("Delete failed: {}", e))?;

        tx.execute(
            "UPDATE conversations
             SET memory_extracted_to = MIN(memory_extracted_to, ?1), updated_at = ?2
             WHERE id = ?3",
            params![last_kept, chrono_now(), conversation_id],
        )
        .map_err(|e| format!("Update failed: {}", e))?;

        tx.commit().map_err(|e| format!("Commit failed: {}", e))?;

        Ok(())
    }

    /// Update the `steps` JSON for the most recently inserted message in a
    /// conversation. Used after the agent loop finishes to attach captured
    /// artifacts to the assistant message persisted at the start of streaming.
    pub fn update_last_message_steps(
        &self,
        conversation_id: &str,
        steps: Option<&str>,
    ) -> Result<(), String> {
        let conn = self.conn();
        conn.execute(
            "UPDATE messages SET steps = ?1 \
             WHERE id = ( \
                 SELECT id FROM messages WHERE conversation_id = ?2 \
                 ORDER BY sort_order DESC LIMIT 1 \
             )",
            params![steps, conversation_id],
        )
        .map_err(|e| format!("Update failed: {}", e))?;
        Ok(())
    }
}
