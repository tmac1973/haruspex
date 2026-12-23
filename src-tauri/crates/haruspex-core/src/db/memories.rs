//! Agentic-memory persistence: store, search, dedupe, and the per-conversation
//! extraction cursor.
//!
//! Search is a brute-force cosine scan. 5k memories × 384 f32 is ~7.5 MB read
//! and compared per query — sub-millisecond on any machine this app targets,
//! and it keeps the schema plain SQLite with no vector extension to ship.
//! Revisit past ~50k rows.
//!
//! Embedding is the caller's job (the command layer, inside `spawn_blocking`).
//! This module only ever sees vectors, which is what keeps `db` free of an
//! ONNX dependency and lets every query here be tested with synthetic ones.

use super::vector::{cosine_similarity, decode_embedding, encode_embedding, recency_factor};
use super::*;
use rusqlite::params;

/// Columns every `MemoryMeta` read needs, in the order `read_meta` expects.
///
/// Qualified with `m.` because the manager's list joins `conversations` for
/// the source title; the search path uses the same list without a join, so
/// the alias has to be there in both.
const META_COLUMNS: &str = "m.id, m.content, m.category, m.source_conversation_id, \
     m.created_at, m.last_seen_at, m.use_count, m.origin";

/// Reads the eight `META_COLUMNS`, leaving `source_title` empty. Search does
/// not need provenance and should not pay for a join to get it.
fn read_meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryMeta> {
    Ok(MemoryMeta {
        id: row.get(0)?,
        content: row.get(1)?,
        category: row.get(2)?,
        source_conversation_id: row.get(3)?,
        source_title: None,
        created_at: row.get(4)?,
        last_seen_at: row.get(5)?,
        use_count: row.get(6)?,
        origin: row.get(7)?,
    })
}

/// `read_meta` plus the joined conversation title in column 8.
fn read_meta_with_source(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryMeta> {
    Ok(MemoryMeta {
        source_title: row.get(8)?,
        ..read_meta(row)?
    })
}

/// What the extraction pass has to store about one fact.
pub enum Learned<'a> {
    New {
        content: &'a str,
        category: &'a str,
        embedding: &'a [f32],
    },
    /// Memory `id`, rewritten to hold a detail the fact added.
    Detail {
        id: &'a str,
        content: &'a str,
        embedding: &'a [f32],
    },
    /// The fact is memory `id`, seen again.
    Repeat { id: &'a str },
}

#[allow(clippy::too_many_arguments)]
fn insert_on(
    conn: &Connection,
    content: &str,
    category: &str,
    embedding: &[f32],
    embedding_model: &str,
    source_conversation_id: Option<&str>,
    origin: &str,
    now: i64,
) -> Result<String, String> {
    let id = format!("mem-{}-{}", now, fastrand_suffix());
    conn.execute(
        "INSERT INTO memories
            (id, content, category, embedding, embedding_model,
             source_conversation_id, origin, created_at, last_seen_at, use_count)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, 0)",
        params![
            id,
            content,
            category,
            encode_embedding(embedding),
            embedding_model,
            source_conversation_id,
            origin,
            now
        ],
    )
    .map_err(|e| format!("Memory insert failed: {}", e))?;
    Ok(id)
}

fn update_on(
    conn: &Connection,
    id: &str,
    content: &str,
    embedding: &[f32],
    embedding_model: &str,
) -> Result<bool, String> {
    let n = conn
        .execute(
            "UPDATE memories SET content = ?1, embedding = ?2, embedding_model = ?3
             WHERE id = ?4",
            params![content, encode_embedding(embedding), embedding_model, id],
        )
        .map_err(|e| format!("Memory update failed: {}", e))?;
    Ok(n > 0)
}

fn touch_on(conn: &Connection, id: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE memories SET last_seen_at = ?1, use_count = use_count + 1 WHERE id = ?2",
        params![now, id],
    )
    .map_err(|e| format!("Memory touch failed: {}", e))?;
    Ok(())
}

fn cursor_on(conn: &Connection, conversation_id: &str) -> Result<MemoryCursor, String> {
    conn.query_row(
        "SELECT memory_enabled, memory_extracted_to FROM conversations WHERE id = ?1",
        params![conversation_id],
        |row| {
            Ok(MemoryCursor {
                memory_enabled: row.get::<_, i64>(0)? != 0,
                memory_extracted_to: row.get(1)?,
            })
        },
    )
    .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(MemoryCursor {
            memory_enabled: false,
            memory_extracted_to: -1,
        }),
        other => Err(format!("Memory cursor read failed: {}", other)),
    })
}

impl UserDb {
    /// Store one fact. Returns its id.
    ///
    /// `id` is generated here rather than by the caller so the frontend never
    /// has to invent one, and `created_at`/`last_seen_at` start equal — a
    /// brand-new memory is by definition as fresh as it will ever be.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_memory(
        &self,
        content: &str,
        category: &str,
        embedding: &[f32],
        embedding_model: &str,
        source_conversation_id: Option<&str>,
        origin: &str,
        now: i64,
    ) -> Result<String, String> {
        insert_on(
            &self.conn(),
            content,
            category,
            embedding,
            embedding_model,
            source_conversation_id,
            origin,
            now,
        )
    }

    /// Store what the extraction pass learned from a chat, unless that chat
    /// is incognito or gone. The chat's switch is read under the same lock as
    /// the write, so nothing is stored once it is off. Returns whether the
    /// chat still had memory on.
    pub fn store_from_chat(
        &self,
        conversation_id: &str,
        learned: Learned<'_>,
        embedding_model: &str,
        now: i64,
    ) -> Result<bool, String> {
        let conn = self.conn();
        if !cursor_on(&conn, conversation_id)?.memory_enabled {
            return Ok(false);
        }
        match learned {
            Learned::New {
                content,
                category,
                embedding,
            } => {
                insert_on(
                    &conn,
                    content,
                    category,
                    embedding,
                    embedding_model,
                    Some(conversation_id),
                    // The pass inferred it; remember_this is the other origin.
                    "extracted",
                    now,
                )?;
            }
            Learned::Detail {
                id,
                content,
                embedding,
            } => {
                update_on(&conn, id, content, embedding, embedding_model)?;
                touch_on(&conn, id, now)?;
            }
            Learned::Repeat { id } => touch_on(&conn, id, now)?,
        }
        Ok(true)
    }

    pub fn count_memories(&self) -> Result<i64, String> {
        let conn = self.conn();
        conn.query_row("SELECT COUNT(*) FROM memories", [], |row| row.get(0))
            .map_err(|e| format!("Memory count failed: {}", e))
    }

    /// Newest first, optionally filtered by a content substring.
    ///
    /// Ordered by `created_at` rather than relevance because this backs the
    /// manager UI, where "what did it learn recently" is the question being
    /// asked; relevance ordering belongs to `search_memories`.
    pub fn list_memories(
        &self,
        offset: i64,
        limit: i64,
        filter: Option<&str>,
    ) -> Result<Vec<MemoryMeta>, String> {
        let conn = self.conn();
        // The filter is text to find, so LIKE's own wildcards are escaped.
        let like = filter.map(str::trim).filter(|f| !f.is_empty()).map(|f| {
            let text = f
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("%{text}%")
        });
        // LEFT JOIN, not JOIN: a memory whose source conversation was deleted
        // must still be listed. It outlives its source by design, and a row
        // vanishing from the manager because the chat was cleared would leave
        // the user unable to delete something still being recalled.
        let sql = format!(
            "SELECT {META_COLUMNS}, c.title FROM memories m
             LEFT JOIN conversations c ON c.id = m.source_conversation_id
             {}
             ORDER BY m.created_at DESC LIMIT ?1 OFFSET ?2",
            if like.is_some() {
                "WHERE m.content LIKE ?3 ESCAPE '\\'"
            } else {
                ""
            }
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("Memory list failed: {}", e))?;
        let rows = match &like {
            Some(f) => stmt.query_map(params![limit, offset, f], read_meta_with_source),
            None => stmt.query_map(params![limit, offset], read_meta_with_source),
        }
        .map_err(|e| format!("Memory list failed: {}", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Memory row read failed: {}", e))
    }

    /// Replace a memory's text and its vector together.
    ///
    /// Both or neither: content and embedding are two representations of the
    /// same fact, and a row whose text says one thing while its vector says
    /// another is recalled for the wrong queries and shown as the wrong
    /// answer. The caller re-embeds before calling.
    pub fn update_memory_content(
        &self,
        id: &str,
        content: &str,
        embedding: &[f32],
        embedding_model: &str,
    ) -> Result<bool, String> {
        update_on(&self.conn(), id, content, embedding, embedding_model)
    }

    pub fn delete_memory(&self, id: &str) -> Result<bool, String> {
        let conn = self.conn();
        let n = conn
            .execute("DELETE FROM memories WHERE id = ?1", params![id])
            .map_err(|e| format!("Memory delete failed: {}", e))?;
        Ok(n > 0)
    }

    /// Merge duplicates into one: `keep_id` takes `content` and `embedding`
    /// and every id in `delete_ids` is removed, all or nothing.
    pub fn merge_memories(
        &self,
        keep_id: &str,
        delete_ids: &[String],
        content: &str,
        embedding: &[f32],
        embedding_model: &str,
    ) -> Result<(), String> {
        if delete_ids.iter().any(|id| id == keep_id) {
            return Err("the memory kept can't also be deleted".into());
        }
        let mut conn = self.conn();
        let tx = conn
            .transaction()
            .map_err(|e| format!("Transaction failed: {}", e))?;
        let n = tx
            .execute(
                "UPDATE memories SET content = ?1, embedding = ?2, embedding_model = ?3
                 WHERE id = ?4",
                params![
                    content,
                    encode_embedding(embedding),
                    embedding_model,
                    keep_id
                ],
            )
            .map_err(|e| format!("Memory update failed: {}", e))?;
        if n == 0 {
            return Err("that memory no longer exists".into());
        }
        for id in delete_ids {
            tx.execute("DELETE FROM memories WHERE id = ?1", params![id])
                .map_err(|e| format!("Memory delete failed: {}", e))?;
        }
        tx.commit().map_err(|e| format!("Commit failed: {}", e))
    }

    pub fn delete_all_memories(&self) -> Result<i64, String> {
        let conn = self.conn();
        let n = conn
            .execute("DELETE FROM memories", [])
            .map_err(|e| format!("Memory clear failed: {}", e))?;
        Ok(n as i64)
    }

    /// Top-k memories for a query vector, reranked by age.
    ///
    /// `min_similarity` is applied to raw cosine, BEFORE the recency discount:
    /// the threshold is answering "is this fact about the same thing", which
    /// has nothing to do with how old it is. Recency then breaks ties among
    /// the survivors.
    ///
    /// Rows embedded by a different model are skipped, not compared — cosine
    /// between two embedding spaces is a number with no meaning, and acting
    /// on it would be worse than recalling nothing.
    pub fn search_memories(
        &self,
        query: &[f32],
        embedding_model: &str,
        k: usize,
        min_similarity: f32,
        now: i64,
    ) -> Result<Vec<MemoryHit>, String> {
        let mut hits = self.score_all(query, embedding_model, min_similarity, now)?;
        // Descending score; NaN cannot appear (cosine_similarity rejects
        // zero-magnitude vectors) but total_cmp keeps the sort total anyway.
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        hits.truncate(k);
        self.mark_used(&hits, now)?;
        Ok(hits)
    }

    /// The dedupe primitive: the single closest memory above `threshold`.
    ///
    /// Extraction asks "have I already been told this?", so it wants the best
    /// match and nothing else. Unlike search, this does NOT bump usage
    /// counters — deciding not to store a duplicate is not the memory being
    /// used, and counting it would inflate the recall stats the manager shows.
    pub fn find_similar(
        &self,
        embedding: &[f32],
        embedding_model: &str,
        threshold: f32,
        now: i64,
    ) -> Result<Option<MemoryHit>, String> {
        let mut hits = self.score_all(embedding, embedding_model, threshold, now)?;
        hits.sort_by(|a, b| b.similarity.total_cmp(&a.similarity));
        Ok(hits.into_iter().next())
    }

    /// Bump `last_seen_at` and `use_count` — a duplicate fact re-observed is
    /// evidence the fact is still current, which is exactly what the recency
    /// rerank should reward.
    pub fn touch_memory(&self, id: &str, now: i64) -> Result<(), String> {
        touch_on(&self.conn(), id, now)
    }

    /// Score every stored memory against `query`, keeping those at or above
    /// `min_similarity`. Shared by search and dedupe so the two can never
    /// disagree about what "similar" means.
    /// Every memory embedded with `embedding_model`, with its vector. A row
    /// whose vector is unreadable or the wrong width is left out rather than
    /// scored: there is no honest similarity to report for it.
    fn rows_with_vectors(
        &self,
        embedding_model: &str,
    ) -> Result<Vec<(MemoryMeta, Vec<f32>)>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {META_COLUMNS}, m.embedding FROM memories m WHERE m.embedding_model = ?1"
            ))
            .map_err(|e| format!("Memory search failed: {}", e))?;
        let rows = stmt
            .query_map(params![embedding_model], |row| {
                // Index 8: the embedding follows the eight META_COLUMNS.
                Ok((read_meta(row)?, row.get::<_, Vec<u8>>(8)?))
            })
            .map_err(|e| format!("Memory search failed: {}", e))?;
        let mut out = Vec::new();
        for row in rows {
            let (meta, blob) = row.map_err(|e| format!("Memory row read failed: {}", e))?;
            if let Some(vector) = decode_embedding(&blob) {
                out.push((meta, vector));
            }
        }
        Ok(out)
    }

    fn score_all(
        &self,
        query: &[f32],
        embedding_model: &str,
        min_similarity: f32,
        now: i64,
    ) -> Result<Vec<MemoryHit>, String> {
        let mut hits = Vec::new();
        for (meta, vector) in self.rows_with_vectors(embedding_model)? {
            let Some(similarity) = cosine_similarity(query, &vector) else {
                continue;
            };
            if similarity < min_similarity {
                continue;
            }
            let score = similarity * recency_factor(meta.last_seen_at, now);
            hits.push(MemoryHit {
                memory: meta,
                score,
                similarity,
            });
        }
        Ok(hits)
    }

    /// The `k` memories most like `embedding`, at least `min_similarity`
    /// alike, most alike first. For the extraction pass's duplicate review:
    /// unlike search, it doesn't count as the memories being used.
    pub fn neighbors(
        &self,
        embedding: &[f32],
        embedding_model: &str,
        k: usize,
        min_similarity: f32,
        now: i64,
    ) -> Result<Vec<MemoryHit>, String> {
        let mut hits = self.score_all(embedding, embedding_model, min_similarity, now)?;
        hits.sort_by(|a, b| b.similarity.total_cmp(&a.similarity));
        hits.truncate(k);
        Ok(hits)
    }

    /// Pairs of stored memories at least `min_similarity` alike, most alike
    /// first, at most `limit`: the candidates Settings → Memory's tidy-up
    /// shows the model. Quadratic, which is fine at the sizes memory reaches.
    pub fn similar_pairs(
        &self,
        embedding_model: &str,
        min_similarity: f32,
        limit: usize,
    ) -> Result<Vec<MemoryPair>, String> {
        let rows = self.rows_with_vectors(embedding_model)?;
        let mut pairs = Vec::new();
        for (i, (a, va)) in rows.iter().enumerate() {
            for (b, vb) in &rows[i + 1..] {
                if let Some(similarity) = cosine_similarity(va, vb) {
                    if similarity >= min_similarity {
                        pairs.push(MemoryPair {
                            a: a.clone(),
                            b: b.clone(),
                            similarity,
                        });
                    }
                }
            }
        }
        pairs.sort_by(|x, y| y.similarity.total_cmp(&x.similarity));
        pairs.truncate(limit);
        Ok(pairs)
    }

    fn mark_used(&self, hits: &[MemoryHit], now: i64) -> Result<(), String> {
        for hit in hits {
            self.touch_memory(&hit.memory.id, now)?;
        }
        Ok(())
    }

    /// The conversation's incognito flag and extraction watermark.
    ///
    /// A conversation that no longer exists reads as memory-disabled with
    /// nothing extracted: the extraction scheduler races deletion, and
    /// "process this vanished chat" is the wrong default for a privacy
    /// feature.
    pub fn get_memory_cursor(&self, conversation_id: &str) -> Result<MemoryCursor, String> {
        cursor_on(&self.conn(), conversation_id)
    }

    pub fn set_memory_enabled(&self, conversation_id: &str, enabled: bool) -> Result<(), String> {
        let conn = self.conn();
        conn.execute(
            "UPDATE conversations SET memory_enabled = ?1 WHERE id = ?2",
            params![if enabled { 1 } else { 0 }, conversation_id],
        )
        .map_err(|e| format!("Memory flag update failed: {}", e))?;
        Ok(())
    }

    /// Advance the watermark to the message `last_read`, never retreat it.
    ///
    /// Two extraction passes can overlap (an idle timer firing as the user
    /// switches away), and the later-finishing one may hold the older cursor.
    /// Taking the max means a stale writer cannot cause the same turns to be
    /// distilled again.
    ///
    /// The message is named by its id, which is never used twice: an edit or
    /// a compact while the pass ran deletes it, and new messages take its
    /// `sort_order`. The watermark then stays where that change left it, or
    /// those would be skipped. Returns whether the message was still there.
    pub fn mark_memory_read(&self, conversation_id: &str, last_read: i64) -> Result<bool, String> {
        let conn = self.conn();
        let n = conn
            .execute(
                "UPDATE conversations SET memory_extracted_to = MAX(memory_extracted_to, m.sort_order)
                 FROM messages m
                 WHERE conversations.id = ?1 AND m.id = ?2 AND m.conversation_id = ?1",
                params![conversation_id, last_read],
            )
            .map_err(|e| format!("Memory watermark update failed: {}", e))?;
        Ok(n > 0)
    }

    /// Put the watermark at `sort_order`, whatever messages there are.
    #[cfg(test)]
    pub fn set_memory_extracted_to(
        &self,
        conversation_id: &str,
        sort_order: i64,
    ) -> Result<(), String> {
        let conn = self.conn();
        conn.execute(
            "UPDATE conversations SET memory_extracted_to = ?1
             WHERE id = ?2",
            params![sort_order, conversation_id],
        )
        .map_err(|e| format!("Memory watermark update failed: {}", e))?;
        Ok(())
    }
}

/// Short random suffix for a memory id.
///
/// Ids are `mem-<millis>-<suffix>`: the timestamp keeps them roughly ordered
/// and greppable, and the suffix separates the several facts one extraction
/// pass inserts inside the same millisecond.
fn fastrand_suffix() -> String {
    let nanos = crate::time_util::now_nanos() % 1_000_000_000;
    format!("{:06x}", nanos % 0x100_0000)
}
