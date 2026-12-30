use super::*;
use crate::db::types::{EngineStatDelta, SearchFailureKind};
use rusqlite::{params, Connection};
use std::collections::HashMap;

fn test_db() -> InstanceDb {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    let db = InstanceDb {
        conn: Arc::new(Mutex::new(conn)),
    };
    db.migrate().unwrap();
    db
}

#[test]
fn migration_creates_tables() {
    let db = test_db();
    let conn = db.conn.lock().unwrap();
    let _: i64 = conn
        .query_row("SELECT count(*) FROM conversations", [], |r| r.get(0))
        .unwrap();
    let _: i64 = conn
        .query_row("SELECT count(*) FROM messages", [], |r| r.get(0))
        .unwrap();
}

#[test]
fn create_and_list_conversations() {
    let db = test_db();
    db.user().create_conversation("id1", "First chat").unwrap();
    db.user().create_conversation("id2", "Second chat").unwrap();

    let convs = db.user().list_conversations().unwrap();
    assert_eq!(convs.len(), 2);
    let ids: Vec<&str> = convs.iter().map(|c| c.id.as_str()).collect();
    assert!(ids.contains(&"id1"));
    assert!(ids.contains(&"id2"));
}

#[test]
fn save_and_get_messages() {
    let db = test_db();
    db.user().create_conversation("c1", "Test").unwrap();
    db.user()
        .save_message("c1", "user", "Hello", None, None, None)
        .unwrap();
    db.user()
        .save_message("c1", "assistant", "Hi there!", None, None, None)
        .unwrap();

    let conv = db.user().get_conversation("c1").unwrap();
    assert_eq!(conv.messages.len(), 2);
    assert_eq!(conv.messages[0].role, "user");
    assert_eq!(conv.messages[0].content, "Hello");
    assert_eq!(conv.messages[1].role, "assistant");
    assert_eq!(conv.messages[0].sort_order, 1);
    assert_eq!(conv.messages[1].sort_order, 2);
}

#[test]
fn cascade_delete() {
    let db = test_db();
    db.user().create_conversation("c1", "Test").unwrap();
    db.user()
        .save_message("c1", "user", "msg1", None, None, None)
        .unwrap();
    db.user()
        .save_message("c1", "assistant", "msg2", None, None, None)
        .unwrap();

    db.user().delete_conversation("c1").unwrap();

    let convs = db.user().list_conversations().unwrap();
    assert_eq!(convs.len(), 0);

    // Messages should be gone too
    let conn = db.conn.lock().unwrap();
    let count: i64 = conn
        .query_row("SELECT count(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn rename_conversation() {
    let db = test_db();
    db.user().create_conversation("c1", "Old title").unwrap();
    db.user().rename_conversation("c1", "New title").unwrap();

    let convs = db.user().list_conversations().unwrap();
    assert_eq!(convs[0].title, "New title");
}

#[test]
fn conversation_unread_round_trips() {
    let db = test_db();
    db.user().create_conversation("c1", "Chat").unwrap();
    assert!(!db.user().list_conversations().unwrap()[0].unread);

    db.user().set_conversation_unread("c1", true).unwrap();
    assert!(db.user().list_conversations().unwrap()[0].unread);

    db.user().set_conversation_unread("c1", false).unwrap();
    assert!(!db.user().list_conversations().unwrap()[0].unread);
}

#[test]
fn conversation_working_dir_is_adopted_once_then_kept() {
    let db = test_db();
    db.user().create_conversation("old", "Old").unwrap();
    db.user().create_conversation("new", "New").unwrap();
    db.user()
        .create_conversation("api", "Made over the API")
        .unwrap();
    db.user()
        .set_conversation_working_dir("new", "/mine")
        .unwrap();
    // A chat saved before each had a folder of its own.
    db.conn()
        .execute(
            "UPDATE conversations SET working_dir = NULL WHERE id = 'old'",
            [],
        )
        .unwrap();
    let dir = |id: &str| {
        db.user()
            .list_conversations()
            .unwrap()
            .into_iter()
            .find(|c| c.id == id)
            .unwrap()
            .working_dir
    };
    assert_eq!(dir("old"), None);

    db.user().adopt_conversation_working_dir("/shared").unwrap();
    assert_eq!(dir("old").as_deref(), Some("/shared"));
    assert_eq!(dir("new").as_deref(), Some("/mine"));
    // A chat made now starts with no folder and isn't given the old one.
    assert_eq!(dir("api").as_deref(), Some(""));

    db.user().set_conversation_working_dir("old", "").unwrap();
    db.user().adopt_conversation_working_dir("/later").unwrap();
    assert_eq!(dir("old").as_deref(), Some(""));
}

#[test]
fn clear_all() {
    let db = test_db();
    db.user().create_conversation("c1", "Chat 1").unwrap();
    db.user().create_conversation("c2", "Chat 2").unwrap();
    db.user()
        .save_message("c1", "user", "msg", None, None, None)
        .unwrap();

    db.user().clear_all_conversations().unwrap();

    assert_eq!(db.user().list_conversations().unwrap().len(), 0);
}

#[test]
fn clear_all_keeps_a_notebooks_own_chat() {
    let db = test_db();
    let user = db.user();
    user.create_conversation("c1", "Chat 1").unwrap();
    user.save_message("c1", "user", "msg", None, None, None)
        .unwrap();
    let notebook = user.notebook_create("Trip", &[]).unwrap();
    let kept = user.conversation_for_notebook(&notebook.id).unwrap();
    user.save_message(&kept, "user", "plan it", None, None, None)
        .unwrap();

    user.clear_all_conversations().unwrap();

    assert!(user.get_conversation("c1").is_err());
    assert_eq!(user.get_conversation(&kept).unwrap().messages.len(), 1);
}

#[test]
fn a_summary_goes_in_before_a_message_and_moves_the_memory_watermark() {
    let db = test_db();
    let user = db.user();
    user.create_conversation("c1", "Chat").unwrap();
    let ids: Vec<i64> = ["q1", "a1", "q2", "a2"]
        .into_iter()
        .map(|text| {
            user.save_message("c1", "user", text, None, None, Some("[1]"))
                .unwrap()
        })
        .collect();
    let mark = || user.get_memory_cursor("c1").unwrap().memory_extracted_to;

    // Read up to a1, which the summary goes after: nothing to move.
    user.set_memory_extracted_to("c1", 2).unwrap();
    user.insert_summary_before("c1", ids[2], "summary").unwrap();
    assert_eq!(mark(), 2);
    assert_eq!(contents(&db, "c1"), ["q1", "a1", "summary", "q2", "a2"]);

    // Read to the end: still is, and the next message is not.
    user.set_memory_extracted_to("c1", 5).unwrap();
    user.insert_summary_before("c1", ids[3], "again").unwrap();
    assert_eq!(mark(), 6);
    let saved = user.get_conversation("c1").unwrap().messages;
    assert_eq!(
        saved.iter().map(|m| m.sort_order).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6]
    );
    assert_eq!(saved[0].steps.as_deref(), Some("[1]"));
    assert_eq!(saved[2].role, "system");

    // A message that is gone (Edit, Retry) takes no summary.
    user.truncate_messages("c1", 1).unwrap();
    assert!(user.insert_summary_before("c1", ids[3], "late").is_err());
    assert_eq!(contents(&db, "c1"), ["q1"]);
}

#[test]
fn chat_search_finds_what_was_said_not_tool_results() {
    let db = test_db();
    db.user().create_conversation("soup", "Dinner").unwrap();
    db.user().create_conversation("bike", "Repairs").unwrap();
    db.user()
        .save_message("soup", "user", "Ideas for a lentil soup?", None, None, None)
        .unwrap();
    db.user()
        .save_message(
            "soup",
            "assistant",
            "Try red lentils with cumin.",
            None,
            None,
            None,
        )
        .unwrap();
    db.user()
        .save_message("bike", "user", "My chain skips", None, None, None)
        .unwrap();
    db.user()
        .save_message(
            "bike",
            "tool",
            "lentil soup recipe page",
            None,
            Some("t1"),
            None,
        )
        .unwrap();

    // A prefix of each word; every word must match.
    assert_eq!(db.user().search_conversations("lent").unwrap(), ["soup"]);
    assert_eq!(
        db.user().search_conversations("red cumin").unwrap(),
        ["soup"]
    );
    assert!(db
        .user()
        .search_conversations("red chain")
        .unwrap()
        .is_empty());
    // Quotes and stars are only separators, never FTS syntax.
    assert_eq!(
        db.user().search_conversations("\"chain*\"").unwrap(),
        ["bike"]
    );
    assert!(db.user().search_conversations("  ").unwrap().is_empty());

    db.user().delete_conversation("soup").unwrap();
    assert!(db.user().search_conversations("lentil").unwrap().is_empty());
    db.user().clear_all_conversations().unwrap();
    assert!(db.user().search_conversations("chain").unwrap().is_empty());
}

#[test]
fn chat_search_indexes_chats_saved_before_it_existed() {
    let db = test_db();
    db.user().create_conversation("old", "Old chat").unwrap();
    db.user()
        .save_message("old", "user", "kayak routes", None, None, None)
        .unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute("DELETE FROM messages_fts", []).unwrap();
    }
    assert!(db.user().search_conversations("kayak").unwrap().is_empty());
    db.migrate().unwrap();
    assert_eq!(db.user().search_conversations("kayak").unwrap(), ["old"]);
}

/// A message with a picture, as chats store it.
fn with_picture(text: &str) -> String {
    let picture = "data:image/png;base64,iVBORw0KGgo=".to_string();
    crate::agent::stored::encode_stored_message_content(text, &[picture])
}

#[test]
fn chat_search_reads_only_the_words_of_a_message_with_a_picture() {
    let db = test_db();
    let user = db.user();
    user.create_conversation("c1", "Chat").unwrap();
    user.save_message(
        "c1",
        "user",
        &with_picture("What \"plant\" is this?\nGrowing by the shed"),
        None,
        None,
        None,
    )
    .unwrap();
    // Only a picture, a stored form that isn't JSON, and parts that aren't
    // objects are all saved.
    for odd in [
        with_picture(""),
        "\u{0}MM\u{0}[broken".to_string(),
        "\u{0}MM\u{0}[\"loose\", 3, null]".to_string(),
    ] {
        user.save_message("c1", "user", &odd, None, None, None)
            .unwrap();
    }
    for said in ["plant", "growing", "shed"] {
        assert_eq!(user.search_conversations(said).unwrap(), ["c1"], "{said}");
    }
    for unsaid in ["image", "text", "type", "url", "base64", "ngrowing"] {
        assert!(
            user.search_conversations(unsaid).unwrap().is_empty(),
            "{unsaid}"
        );
    }
}

#[test]
fn an_older_databases_chat_search_is_put_right_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("haruspex.db");
    {
        // As schema 8 left it: the trigger indexed the stored form.
        let db = InstanceDb::open(&path).unwrap();
        db.conn()
            .execute_batch(
                "DROP TRIGGER messages_fts_insert;
                 CREATE TRIGGER messages_fts_insert
                 AFTER INSERT ON messages WHEN new.role IN ('user', 'assistant') BEGIN
                     INSERT INTO messages_fts(rowid, content, conversation_id)
                     VALUES (new.id, new.content, new.conversation_id);
                 END;
                 DROP TABLE image_urls;
                 PRAGMA user_version = 8;",
            )
            .unwrap();
        let user = db.user();
        for (id, role, text) in [
            ("picture", "user", with_picture("Look\nGrowing by the shed")),
            ("plain", "user", "a kayak route".to_string()),
            ("tool", "tool", with_picture("a secret page")),
        ] {
            user.create_conversation(id, id).unwrap();
            user.save_message(id, role, &text, None, None, None)
                .unwrap();
        }
        assert_eq!(user.search_conversations("base64").unwrap(), ["picture"]);
        assert!(user.search_conversations("growing").unwrap().is_empty());
    }
    for _ in 0..2 {
        let db = InstanceDb::open(&path).unwrap();
        let user = db.user();
        assert_eq!(user.search_conversations("growing").unwrap(), ["picture"]);
        assert_eq!(user.search_conversations("kayak").unwrap(), ["plain"]);
        assert!(user.search_conversations("base64").unwrap().is_empty());
        assert!(user.search_conversations("secret").unwrap().is_empty());
        let indexed: i64 = db
            .conn()
            .query_row("SELECT count(*) FROM messages_fts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(indexed, 2);
        // Deleting a chat still takes its words out.
        assert_eq!(user.list_conversations().unwrap().len(), 3);
    }
    let db = InstanceDb::open(&path).unwrap();
    db.user().delete_conversation("picture").unwrap();
    assert!(db
        .user()
        .search_conversations("growing")
        .unwrap()
        .is_empty());
}

#[test]
fn stats_upsert_creates_row_then_accumulates() {
    let db = test_db();
    let now = 1_700_000_000_000_i64;

    // First success: row didn't exist, gets created and counters bumped.
    db.update_engine_stat(
        "duckduckgo",
        &EngineStatDelta {
            attempt: true,
            success: true,
            latency_ms: 250,
            now_ms: now,
            first_choice: true,
            ..Default::default()
        },
    )
    .unwrap();

    // Second success: row exists, counters accumulate.
    db.update_engine_stat(
        "duckduckgo",
        &EngineStatDelta {
            attempt: true,
            success: true,
            latency_ms: 500,
            now_ms: now + 1000,
            fallback: true,
            fallback_success: true,
            ..Default::default()
        },
    )
    .unwrap();

    // Third call: failure (rate-limited).
    db.update_engine_stat(
        "duckduckgo",
        &EngineStatDelta {
            attempt: true,
            failure_column: Some("fail_rate_limited"),
            failure_latency_ms: 15_000,
            now_ms: now + 2000,
            first_choice: true,
            ..Default::default()
        },
    )
    .unwrap();

    let snap = db.lifetime_stats_snapshot().unwrap();
    assert_eq!(snap.engines.len(), 1);
    let e = &snap.engines[0];
    assert_eq!(e.core.engine, "duckduckgo");
    assert_eq!(e.core.attempts, 3);
    assert_eq!(e.core.successes, 2);
    assert_eq!(e.fail_rate_limited, 1);
    assert_eq!(e.fail_http, 0);
    assert_eq!(e.core.total_latency_ms, 750);
    assert_eq!(e.core.max_latency_ms, 500);
    // A failure's time is kept apart, so the success mean stays a success mean.
    assert_eq!(e.core.total_failure_latency_ms, 15_000);
    assert_eq!(e.core.last_success_at, Some(now + 1000));
    assert_eq!(e.core.last_failure_at, Some(now + 2000));
    assert_eq!(e.core.first_choice_attempts, 2);
    assert_eq!(e.core.fallback_attempts, 1);
    assert_eq!(e.core.fallback_successes, 1);
}

/// Every failure kind must survive the whole round trip: `db_column()` ->
/// the whitelist -> the UPDATE's column list -> the snapshot SELECT.
///
/// Those four places are independent hand-written lists, and a kind missing
/// from any of them is invisible — the write is rejected or silently lands on
/// no column, and the engine that earned the failure reads back as flawless.
/// That is the same shape as the bug this kind was added for, so it gets a
/// test that sweeps the enum instead of naming one kind.
#[test]
fn every_failure_kind_round_trips_to_its_own_column() {
    let db = test_db();
    for kind in SearchFailureKind::ALL {
        let engine = format!("engine-{}", kind.db_column());
        db.update_engine_stat(
            &engine,
            &EngineStatDelta {
                attempt: true,
                failure_column: Some(kind.db_column()),
                now_ms: 1_700_000_000_000,
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{} rejected: {e}", kind.db_column()));
    }

    let snap = db.lifetime_stats_snapshot().unwrap();
    assert_eq!(snap.engines.len(), SearchFailureKind::ALL.len());

    for kind in SearchFailureKind::ALL {
        let col = kind.db_column();
        let e = snap
            .engines
            .iter()
            .find(|e| e.core.engine == format!("engine-{col}"))
            .unwrap_or_else(|| panic!("{col} wrote no row"));
        // Exactly one column moved, and it was this one.
        let counts = [
            ("fail_http", e.fail_http),
            ("fail_rate_limited", e.fail_rate_limited),
            ("fail_parse", e.fail_parse),
            ("fail_empty", e.fail_empty),
            ("fail_irrelevant", e.fail_irrelevant),
            ("fail_network", e.fail_network),
            ("fail_timeout", e.fail_timeout),
            ("fail_other", e.fail_other),
        ];
        for (name, count) in counts {
            let expected = u64::from(name == col);
            assert_eq!(
                count, expected,
                "recording {col} left {name} at {count}, expected {expected}"
            );
        }
        assert_eq!(e.core.attempts, 1);
        assert_eq!(e.core.successes, 0);
        assert!(
            e.core.last_failure_at.is_some(),
            "{col} recorded no timestamp"
        );
    }
}

#[test]
fn stats_invalid_failure_column_rejected() {
    let db = test_db();
    let result = db.update_engine_stat(
        "x",
        &EngineStatDelta {
            attempt: true,
            failure_column: Some("fail_drop_tables"),
            ..Default::default()
        },
    );
    assert!(result.is_err());
}

#[test]
fn stats_globals_increment() {
    let db = test_db();
    db.increment_global("cache_hits").unwrap();
    db.increment_global("cache_hits").unwrap();
    db.increment_global("total_queries").unwrap();

    let snap = db.lifetime_stats_snapshot().unwrap();
    assert_eq!(snap.globals.get("cache_hits"), Some(&2));
    assert_eq!(snap.globals.get("total_queries"), Some(&1));
}

#[test]
fn stats_reset_clears_everything() {
    let db = test_db();
    db.update_engine_stat(
        "brave_html",
        &EngineStatDelta {
            attempt: true,
            success: true,
            latency_ms: 100,
            now_ms: 1,
            ..Default::default()
        },
    )
    .unwrap();
    db.increment_global("cache_hits").unwrap();

    db.reset_lifetime_stats().unwrap();

    let snap = db.lifetime_stats_snapshot().unwrap();
    assert!(snap.engines.is_empty());
    assert!(snap.globals.is_empty());
}

fn sample_job_input(name: &str) -> JobInput {
    JobInput {
        name: name.to_string(),
        description: Some("desc".to_string()),
        working_dir: "/tmp/work".to_string(),
        auto_approve_tools: false,
        job_type: "research".to_string(),
        schedule_kind: "manual".to_string(),
        schedule_config: None,
        next_due_at: None,
        type_config: None,
        model_remote_base_url: None,
        model_remote_api_key: None,
        model_remote_api_key_id: None,
        model_remote_model_id: None,
        model_remote_context_size: None,
        model_remote_vision_supported: None,
        model_advanced: None,
        parent_job_id: None,
        parent_run_id: None,
    }
}

fn step(prompt: &str) -> JobStepInput {
    JobStepInput {
        prompt: prompt.to_string(),
        deep_research: false,
    }
}

fn deep_step(prompt: &str) -> JobStepInput {
    JobStepInput {
        prompt: prompt.to_string(),
        deep_research: true,
    }
}

#[test]
fn jobs_migration_creates_tables() {
    let db = test_db();
    let conn = db.conn.lock().unwrap();
    for table in ["jobs", "job_steps", "job_runs", "job_run_steps"] {
        let count: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {}", table), [], |r| r.get(0))
            .unwrap_or_else(|e| panic!("missing table {}: {}", table, e));
        assert_eq!(count, 0);
    }
}

#[test]
fn create_and_list_jobs() {
    let db = test_db();
    let id1 = db
        .user()
        .create_job(&sample_job_input("Morning headlines"))
        .unwrap();
    let id2 = db
        .user()
        .create_job(&sample_job_input("Weekly digest"))
        .unwrap();
    assert_ne!(id1, id2);

    let jobs = db.user().list_jobs().unwrap();
    assert_eq!(jobs.len(), 2);
    let names: Vec<&str> = jobs.iter().map(|j| j.name.as_str()).collect();
    assert!(names.contains(&"Morning headlines"));
    assert!(names.contains(&"Weekly digest"));
    // newly created jobs report zero steps
    assert!(jobs.iter().all(|j| j.step_count == 0));
}

#[test]
fn get_job_returns_ordered_steps() {
    let db = test_db();
    let id = db.user().create_job(&sample_job_input("Job A")).unwrap();
    db.user()
        .replace_job_steps(
            id,
            &[
                step("first prompt"),
                deep_step("second prompt"),
                step("third prompt"),
            ],
        )
        .unwrap();

    let job = db.user().get_job(id).unwrap();
    assert_eq!(job.steps.len(), 3);
    assert_eq!(job.steps[0].ordering, 0);
    assert_eq!(job.steps[0].prompt, "first prompt");
    assert!(!job.steps[0].deep_research);
    assert_eq!(job.steps[1].ordering, 1);
    assert!(job.steps[1].deep_research);
    assert_eq!(job.steps[2].prompt, "third prompt");
    assert!(!job.steps[2].deep_research);
}

#[test]
fn replace_job_steps_overwrites_previous_set() {
    let db = test_db();
    let id = db.user().create_job(&sample_job_input("Job B")).unwrap();
    db.user()
        .replace_job_steps(id, &[step("a"), step("b"), step("c")])
        .unwrap();
    db.user()
        .replace_job_steps(id, &[deep_step("only one")])
        .unwrap();

    let job = db.user().get_job(id).unwrap();
    assert_eq!(job.steps.len(), 1);
    assert_eq!(job.steps[0].ordering, 0);
    assert_eq!(job.steps[0].prompt, "only one");
    assert!(job.steps[0].deep_research);
}

#[test]
fn update_job_changes_fields_and_bumps_timestamp() {
    let db = test_db();
    let id = db.user().create_job(&sample_job_input("Original")).unwrap();
    let before = db.user().get_job(id).unwrap();

    // Wait a millisecond so updated_at can actually advance
    std::thread::sleep(std::time::Duration::from_millis(2));

    db.user()
        .update_job(
            id,
            &JobInput {
                name: "Renamed".to_string(),
                description: None,
                working_dir: "/tmp/other".to_string(),
                auto_approve_tools: true,
                job_type: "research".to_string(),
                schedule_kind: "daily".to_string(),
                schedule_config: Some(r#"{"time":"09:00"}"#.to_string()),
                next_due_at: Some(1234567890),
                type_config: None,
                model_remote_base_url: None,
                model_remote_api_key: None,
                model_remote_api_key_id: None,
                model_remote_model_id: None,
                model_remote_context_size: None,
                model_remote_vision_supported: None,
                model_advanced: None,
                parent_job_id: None,
                parent_run_id: None,
            },
        )
        .unwrap();

    let after = db.user().get_job(id).unwrap();
    assert_eq!(after.name, "Renamed");
    assert_eq!(after.description, None);
    assert_eq!(after.working_dir, "/tmp/other");
    assert!(after.auto_approve_tools);
    assert_eq!(after.schedule_kind, "daily");
    assert_eq!(
        after.schedule_config.as_deref(),
        Some(r#"{"time":"09:00"}"#)
    );
    assert_eq!(after.next_due_at, Some(1234567890));
    assert!(after.updated_at > before.updated_at);
    assert_eq!(after.created_at, before.created_at);
}

#[test]
fn set_job_next_due_at_updates_only_that_column() {
    let db = test_db();
    let id = db.user().create_job(&sample_job_input("A")).unwrap();
    let before = db.user().get_job(id).unwrap();

    db.user().set_job_next_due_at(id, Some(42000)).unwrap();
    let after = db.user().get_job(id).unwrap();
    assert_eq!(after.next_due_at, Some(42000));
    // Other fields are untouched.
    assert_eq!(after.name, before.name);
    assert_eq!(after.schedule_kind, before.schedule_kind);

    db.user().set_job_next_due_at(id, None).unwrap();
    let cleared = db.user().get_job(id).unwrap();
    assert!(cleared.next_due_at.is_none());
}

#[test]
fn set_job_next_due_at_errors_for_missing_job() {
    let db = test_db();
    let result = db.user().set_job_next_due_at(9999, Some(1));
    assert!(result.is_err());
}

#[test]
fn list_due_jobs_returns_only_past_due_non_manual_rows() {
    let db = test_db();

    let mut due_now = sample_job_input("Past due");
    due_now.schedule_kind = "interval".to_string();
    due_now.schedule_config = Some(r#"{"minutes":5}"#.to_string());
    due_now.next_due_at = Some(100);
    let id_past = db.user().create_job(&due_now).unwrap();

    let mut future = sample_job_input("Future");
    future.schedule_kind = "daily".to_string();
    future.schedule_config = Some(r#"{"time":"09:00"}"#.to_string());
    future.next_due_at = Some(10_000);
    let _id_future = db.user().create_job(&future).unwrap();

    // Manual job with a (nonsense) next_due_at — must be excluded
    // because the scheduler should never fire manual jobs.
    let mut manual = sample_job_input("Manual");
    manual.schedule_kind = "manual".to_string();
    manual.next_due_at = Some(0);
    db.user().create_job(&manual).unwrap();

    // Scheduled but next_due_at is NULL — also excluded.
    let mut null_due = sample_job_input("Null");
    null_due.schedule_kind = "hourly".to_string();
    null_due.next_due_at = None;
    db.user().create_job(&null_due).unwrap();

    let due = db.user().list_due_jobs(500).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, id_past);
}

#[test]
fn list_due_jobs_orders_by_next_due_ascending() {
    let db = test_db();
    let mut a = sample_job_input("A");
    a.schedule_kind = "interval".to_string();
    a.schedule_config = Some(r#"{"minutes":1}"#.to_string());
    a.next_due_at = Some(300);
    let id_a = db.user().create_job(&a).unwrap();

    let mut b = sample_job_input("B");
    b.schedule_kind = "interval".to_string();
    b.schedule_config = Some(r#"{"minutes":1}"#.to_string());
    b.next_due_at = Some(100);
    let id_b = db.user().create_job(&b).unwrap();

    let mut c = sample_job_input("C");
    c.schedule_kind = "interval".to_string();
    c.schedule_config = Some(r#"{"minutes":1}"#.to_string());
    c.next_due_at = Some(200);
    let id_c = db.user().create_job(&c).unwrap();

    let due = db.user().list_due_jobs(1_000).unwrap();
    let ids: Vec<i64> = due.iter().map(|j| j.id).collect();
    assert_eq!(ids, vec![id_b, id_c, id_a]);
}

#[test]
fn update_missing_job_errors() {
    let db = test_db();
    let result = db.user().update_job(9999, &sample_job_input("ghost"));
    assert!(result.is_err());
}

#[test]
fn spawned_job_lists_its_parent() {
    let db = test_db();
    let parent = db.user().create_job(&sample_job_input("Plan")).unwrap();
    let child = db
        .user()
        .create_job(&JobInput {
            parent_job_id: Some(parent),
            parent_run_id: Some(42),
            ..sample_job_input("Plan — coding")
        })
        .unwrap();

    let jobs = db.user().list_jobs().unwrap();
    let c = jobs.iter().find(|j| j.id == child).unwrap();
    assert_eq!(c.parent_job_id, Some(parent));
    assert_eq!(c.parent_run_id, Some(42));
    let p = jobs.iter().find(|j| j.id == parent).unwrap();
    assert_eq!(p.parent_job_id, None);

    // An edit sends no parent, and must not drop the one the job has.
    db.user()
        .update_job(child, &sample_job_input("Renamed"))
        .unwrap();
    let c = db
        .user()
        .list_jobs()
        .unwrap()
        .into_iter()
        .find(|j| j.id == child)
        .unwrap();
    assert_eq!(c.parent_job_id, Some(parent));
}

#[test]
fn deleting_a_parent_keeps_its_children() {
    let db = test_db();
    let parent = db.user().create_job(&sample_job_input("Plan")).unwrap();
    let child = db
        .user()
        .create_job(&JobInput {
            parent_job_id: Some(parent),
            parent_run_id: Some(1),
            ..sample_job_input("Plan — assets")
        })
        .unwrap();

    db.user().delete_job(parent).unwrap();

    let jobs = db.user().list_jobs().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].id, child);
    assert_eq!(jobs[0].parent_job_id, None);
    assert_eq!(jobs[0].parent_run_id, None);
}

#[test]
fn archiving_a_job_lists_when_and_a_schedule_unarchives_it() {
    let db = test_db();
    let id = db.user().create_job(&sample_job_input("Old plan")).unwrap();
    assert_eq!(db.user().list_jobs().unwrap()[0].archived_at, None);

    db.user().set_job_archived(id, true).unwrap();
    assert!(db.user().list_jobs().unwrap()[0].archived_at.is_some());

    // A manual edit keeps it archived.
    db.user()
        .update_job(id, &sample_job_input("Old plan, renamed"))
        .unwrap();
    assert!(db.user().list_jobs().unwrap()[0].archived_at.is_some());

    db.user().set_job_archived(id, false).unwrap();
    assert_eq!(db.user().list_jobs().unwrap()[0].archived_at, None);

    db.user().set_job_archived(id, true).unwrap();
    db.user()
        .update_job(
            id,
            &JobInput {
                schedule_kind: "daily".into(),
                ..sample_job_input("Old plan")
            },
        )
        .unwrap();
    assert_eq!(db.user().list_jobs().unwrap()[0].archived_at, None);

    assert!(db.user().set_job_archived(id + 99, true).is_err());
}

#[test]
fn delete_job_cascades_to_steps() {
    let db = test_db();
    let id = db.user().create_job(&sample_job_input("Doomed")).unwrap();
    db.user()
        .replace_job_steps(id, &[step("x"), step("y")])
        .unwrap();

    db.user().delete_job(id).unwrap();

    assert_eq!(db.user().list_jobs().unwrap().len(), 0);
    let conn = db.conn.lock().unwrap();
    let count: i64 = conn
        .query_row("SELECT count(*) FROM job_steps", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn delete_job_cascades_to_runs_and_run_steps() {
    let db = test_db();
    let id = db
        .user()
        .create_job(&sample_job_input("Run-bearing"))
        .unwrap();
    // Insert a synthetic run + run step directly; the runner that
    // populates these lands in a later phase, but FK cascade should
    // already be in place.
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO job_runs (job_id, status, trigger, queued_at)
                 VALUES (?1, 'succeeded', 'manual', 0)",
            params![id],
        )
        .unwrap();
        let run_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO job_run_steps
                    (run_id, ordering, prompt_authored, prompt_rendered, status)
                 VALUES (?1, 0, 'p', 'p', 'succeeded')",
            params![run_id],
        )
        .unwrap();
    }

    db.user().delete_job(id).unwrap();
    let conn = db.conn.lock().unwrap();
    let runs: i64 = conn
        .query_row("SELECT count(*) FROM job_runs", [], |r| r.get(0))
        .unwrap();
    let run_steps: i64 = conn
        .query_row("SELECT count(*) FROM job_run_steps", [], |r| r.get(0))
        .unwrap();
    assert_eq!(runs, 0);
    assert_eq!(run_steps, 0);
}

#[test]
fn delete_job_run_removes_one_and_cascades_steps() {
    let db = test_db();
    let job_id = db.user().create_job(&sample_job_input("rj")).unwrap();
    let mut run_ids = vec![];
    {
        let conn = db.conn.lock().unwrap();
        for _ in 0..2 {
            conn.execute(
                "INSERT INTO job_runs (job_id, status, trigger, queued_at)
                     VALUES (?1, 'succeeded', 'manual', 0)",
                params![job_id],
            )
            .unwrap();
            let run_id = conn.last_insert_rowid();
            run_ids.push(run_id);
            conn.execute(
                "INSERT INTO job_run_steps
                        (run_id, ordering, prompt_authored, prompt_rendered, status)
                     VALUES (?1, 0, 'p', 'p', 'succeeded')",
                params![run_id],
            )
            .unwrap();
        }
    }

    db.user().delete_job_run(run_ids[0]).unwrap();

    let remaining = db.user().list_job_runs(job_id).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, run_ids[1]);

    let conn = db.conn.lock().unwrap();
    let orphan_steps: i64 = conn
        .query_row(
            "SELECT count(*) FROM job_run_steps WHERE run_id = ?1",
            params![run_ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(orphan_steps, 0);
}

#[test]
fn delete_all_job_runs_clears_only_target_job() {
    let db = test_db();
    let keep_id = db.user().create_job(&sample_job_input("keep")).unwrap();
    let wipe_id = db.user().create_job(&sample_job_input("wipe")).unwrap();
    {
        let conn = db.conn.lock().unwrap();
        for jid in [keep_id, wipe_id, wipe_id] {
            conn.execute(
                "INSERT INTO job_runs (job_id, status, trigger, queued_at)
                     VALUES (?1, 'succeeded', 'manual', 0)",
                params![jid],
            )
            .unwrap();
        }
    }

    let n = db.user().delete_all_job_runs(wipe_id).unwrap();
    assert_eq!(n, 2);
    assert_eq!(db.user().list_job_runs(wipe_id).unwrap().len(), 0);
    assert_eq!(db.user().list_job_runs(keep_id).unwrap().len(), 1);
}

#[test]
fn list_jobs_reports_step_count() {
    let db = test_db();
    let id_a = db.user().create_job(&sample_job_input("A")).unwrap();
    let id_b = db.user().create_job(&sample_job_input("B")).unwrap();
    db.user()
        .replace_job_steps(id_a, &[step("s1"), step("s2")])
        .unwrap();
    db.user().replace_job_steps(id_b, &[step("only")]).unwrap();

    let jobs = db.user().list_jobs().unwrap();
    let by_id: HashMap<i64, &JobSummary> = jobs.iter().map(|j| (j.id, j)).collect();
    assert_eq!(by_id[&id_a].step_count, 2);
    assert_eq!(by_id[&id_b].step_count, 1);
}

#[test]
fn schedule_config_round_trips_as_opaque_json() {
    let db = test_db();
    let json = r#"{"day":"mon","time":"09:30"}"#.to_string();
    let id = db
        .user()
        .create_job(&JobInput {
            name: "Weekly".to_string(),
            description: None,
            working_dir: "/x".to_string(),
            auto_approve_tools: false,
            job_type: "research".to_string(),
            schedule_kind: "weekly".to_string(),
            schedule_config: Some(json.clone()),
            next_due_at: None,
            type_config: None,
            model_remote_base_url: None,
            model_remote_api_key: None,
            model_remote_api_key_id: None,
            model_remote_model_id: None,
            model_remote_context_size: None,
            model_remote_vision_supported: None,
            model_advanced: None,
            parent_job_id: None,
            parent_run_id: None,
        })
        .unwrap();
    let job = db.user().get_job(id).unwrap();
    assert_eq!(job.schedule_config, Some(json));
}

#[test]
fn type_config_and_model_override_round_trip() {
    let db = test_db();
    // Rust treats type_config as opaque JSON — this is exactly what the
    // frontend's audit module serializes, but any string must round-trip.
    let cfg = r#"{"num_runs":5,"output_file":"AUDIT.md","max_iterations":250}"#;
    let id = db
        .user()
        .create_job(&JobInput {
            name: "Dup audit".to_string(),
            description: None,
            working_dir: "/repo".to_string(),
            auto_approve_tools: false,
            job_type: "audit".to_string(),
            schedule_kind: "manual".to_string(),
            schedule_config: None,
            next_due_at: None,
            type_config: Some(cfg.to_string()),
            model_remote_base_url: Some("http://compute:3000".to_string()),
            model_remote_api_key: Some("sk-test".to_string()),
            model_remote_api_key_id: None,
            model_remote_model_id: Some("qwen3.5-27b".to_string()),
            model_remote_context_size: Some(131072),
            model_remote_vision_supported: Some(true),
            model_advanced: Some(r#"{"reasoning":"off"}"#.to_string()),
            parent_job_id: None,
            parent_run_id: None,
        })
        .unwrap();
    let job = db.user().get_job(id).unwrap();
    assert_eq!(job.job_type, "audit");
    assert_eq!(job.type_config.as_deref(), Some(cfg));
    assert_eq!(
        job.model_remote_base_url.as_deref(),
        Some("http://compute:3000")
    );
    assert_eq!(job.model_remote_api_key.as_deref(), Some("sk-test"));
    assert_eq!(job.model_remote_model_id.as_deref(), Some("qwen3.5-27b"));
    assert_eq!(job.model_remote_context_size, Some(131072));
    assert_eq!(job.model_remote_vision_supported, Some(true));
    // Opaque to Rust — stored and returned verbatim, like type_config.
    assert_eq!(
        job.model_advanced.as_deref(),
        Some(r#"{"reasoning":"off"}"#)
    );

    // The list view carries the discriminator for badges.
    let summary = db
        .user()
        .list_jobs()
        .unwrap()
        .into_iter()
        .find(|j| j.id == id)
        .unwrap();
    assert_eq!(summary.job_type, "audit");
}

#[test]
fn type_config_migration_folds_legacy_columns() {
    let db = test_db();
    // Simulate pre-migration rows: legacy per-type columns set, type_config
    // NULL (as an old DB would have after the ALTER adds the column).
    {
        let conn = db.conn();
        conn.execute(
            "INSERT INTO jobs (name, working_dir, auto_approve_tools, job_type,
                               schedule_kind, audit_num_runs, audit_output_file,
                               audit_read_only, audit_max_iterations, created_at, updated_at)
             VALUES ('Legacy audit', '/repo', 0, 'audit', 'manual', 5, 'AUDIT.md', 1, 250, 0, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO jobs (name, working_dir, auto_approve_tools, job_type,
                               schedule_kind, initial_description, plan_output_dir,
                               created_at, updated_at)
             VALUES ('Legacy planner', '/repo', 0, 'guided_planning',
                     'manual', 'Build X', 'plan/x/', 0, 0)",
            [],
        )
        .unwrap();
        // Research rows never get a type_config from the migration.
        conn.execute(
            "INSERT INTO jobs (name, working_dir, auto_approve_tools, job_type,
                               schedule_kind, created_at, updated_at)
             VALUES ('Legacy research', '/repo', 0, 'research', 'manual', 0, 0)",
            [],
        )
        .unwrap();
    }

    // Re-running the full migration folds the legacy columns into JSON.
    db.migrate().unwrap();

    let jobs = db.user().list_jobs().unwrap();
    let audit = jobs.iter().find(|j| j.name == "Legacy audit").unwrap();
    let cfg: serde_json::Value = serde_json::from_str(
        db.user()
            .get_job(audit.id)
            .unwrap()
            .type_config
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cfg["num_runs"], 5);
    assert_eq!(cfg["output_file"], "AUDIT.md");
    assert_eq!(cfg["read_only"], true);
    assert_eq!(cfg["max_iterations"], 250);

    let planner = jobs.iter().find(|j| j.name == "Legacy planner").unwrap();
    let cfg: serde_json::Value = serde_json::from_str(
        db.user()
            .get_job(planner.id)
            .unwrap()
            .type_config
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cfg["initial_description"], "Build X");
    assert_eq!(cfg["plan_output_dir"], "plan/x/");

    let research = jobs.iter().find(|j| j.name == "Legacy research").unwrap();
    assert_eq!(db.user().get_job(research.id).unwrap().type_config, None);

    // Idempotent: a second migrate() leaves the folded JSON alone.
    db.migrate().unwrap();
    let again = db.user().get_job(audit.id).unwrap().type_config.unwrap();
    let cfg: serde_json::Value = serde_json::from_str(&again).unwrap();
    assert_eq!(cfg["num_runs"], 5);
}

#[test]
fn existing_jobs_default_to_research_type() {
    let db = test_db();
    let id = db.user().create_job(&sample_job_input("Legacy")).unwrap();
    assert_eq!(db.user().get_job(id).unwrap().job_type, "research");
}

fn job_with_steps(db: &InstanceDb, name: &str, prompts: &[&str]) -> i64 {
    let job_id = db.user().create_job(&sample_job_input(name)).unwrap();
    let steps: Vec<JobStepInput> = prompts.iter().map(|p| step(p)).collect();
    db.user().replace_job_steps(job_id, &steps).unwrap();
    job_id
}

#[test]
fn create_job_run_inserts_run_plus_pending_steps() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Pipelined", &["step a", "step b"]);

    let run_id = db
        .user()
        .create_job_run(
            job_id,
            "manual",
            &["step a".to_string(), "step b".to_string()],
        )
        .unwrap();

    let run = db.user().get_job_run(run_id).unwrap();
    assert_eq!(run.job_id, job_id);
    assert_eq!(run.status, "queued");
    assert_eq!(run.trigger, "manual");
    assert!(run.started_at.is_none());
    assert!(run.finished_at.is_none());
    assert_eq!(run.steps.len(), 2);
    for (i, s) in run.steps.iter().enumerate() {
        assert_eq!(s.ordering, i as i64);
        assert_eq!(s.status, "pending");
        assert_eq!(s.prompt_authored, s.prompt_rendered);
        assert!(s.output.is_none());
        assert!(s.started_at.is_none());
        assert!(s.finished_at.is_none());
    }
}

/// Token totals survive the round trip, and — the part that matters — a step
/// with no totals reads back as `None` rather than as a row of zeros. A
/// checkpoint stage that waits on the user spends nothing and records nothing,
/// and a stats table must be able to tell those apart.
#[test]
fn step_stats_round_trip_and_absence_is_not_zero() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Stats", &["a", "b"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string(), "b".to_string()])
        .unwrap();

    let stats = StepStats {
        tokens_prompt: 186_000,
        tokens_completion: 22_800,
        tokens_reasoning: 14_100,
        tokens_reasoning_exact: true,
        peak_prompt_tokens: 31_700,
        model_calls: 31,
        reasoning_ms: 1_683_000,
        total_ms: 2_712_000,
        turn_stats: Some(r#"{"planning.write":{"calls":5,"tokens_reasoning":9000}}"#.to_string()),
        trim_events: 4,
        pressure_max: Some("forced".into()),
    };
    db.user()
        .mark_run_step_finished(run_id, 0, "succeeded", Some("out"), None, 200, Some(&stats))
        .unwrap();
    // Second step ran no model calls at all.
    db.user()
        .mark_run_step_finished(run_id, 1, "succeeded", Some("out"), None, 300, None)
        .unwrap();

    let run = db.user().get_job_run(run_id).unwrap();
    let recorded = run.steps[0].stats.as_ref().expect("step 0 recorded stats");
    assert_eq!(recorded.tokens_prompt, 186_000);
    assert_eq!(recorded.tokens_completion, 22_800);
    assert_eq!(recorded.tokens_reasoning, 14_100);
    assert!(recorded.tokens_reasoning_exact);
    assert_eq!(recorded.peak_prompt_tokens, 31_700);
    // Opaque to the db layer, so it must survive the round trip byte for byte.
    assert_eq!(
        recorded.turn_stats.as_deref(),
        Some(r#"{"planning.write":{"calls":5,"tokens_reasoning":9000}}"#)
    );
    assert_eq!(recorded.model_calls, 31);
    assert_eq!(recorded.trim_events, 4);
    assert_eq!(recorded.pressure_max.as_deref(), Some("forced"));
    assert_eq!(recorded.reasoning_ms, 1_683_000);
    assert_eq!(recorded.total_ms, 2_712_000);

    assert!(
        run.steps[1].stats.is_none(),
        "a step that ran no model calls must read back as not-recorded, not as zeros"
    );
}

/// The estimate flag is what lets the UI mark a `~`; it has to survive
/// storage, including its false value.
#[test]
fn step_stats_preserve_the_estimated_flag() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Estimated", &["a"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();
    let stats = StepStats {
        tokens_reasoning_exact: false,
        model_calls: 3,
        ..Default::default()
    };
    db.user()
        .mark_run_step_finished(run_id, 0, "succeeded", None, None, 10, Some(&stats))
        .unwrap();

    let run = db.user().get_job_run(run_id).unwrap();
    let recorded = run.steps[0].stats.as_ref().unwrap();
    assert!(!recorded.tokens_reasoning_exact);
    assert_eq!(recorded.model_calls, 3);
}

#[test]
fn run_lifecycle_transitions_persist_correctly() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Two-step", &["a", "b"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string(), "b".to_string()])
        .unwrap();

    db.user().mark_run_started(run_id, 100).unwrap();
    db.user()
        .mark_run_step_started(run_id, 0, 100, "a")
        .unwrap();
    db.user()
        .mark_run_step_finished(run_id, 0, "succeeded", Some("a-output"), None, 200, None)
        .unwrap();
    db.user()
        .mark_run_step_started(run_id, 1, 200, "a-output\n\nb")
        .unwrap();
    db.user()
        .mark_run_step_finished(run_id, 1, "succeeded", Some("b-output"), None, 300, None)
        .unwrap();
    db.user()
        .mark_run_finished(run_id, "succeeded", 300, None)
        .unwrap();

    let run = db.user().get_job_run(run_id).unwrap();
    assert_eq!(run.status, "succeeded");
    assert_eq!(run.started_at, Some(100));
    assert_eq!(run.finished_at, Some(300));
    assert!(run.error.is_none());
    assert_eq!(run.steps[0].status, "succeeded");
    assert_eq!(run.steps[0].output.as_deref(), Some("a-output"));
    assert_eq!(run.steps[1].status, "succeeded");
    assert_eq!(run.steps[1].prompt_rendered, "a-output\n\nb");
    assert_eq!(run.steps[1].output.as_deref(), Some("b-output"));
}

/// The stats card labels a run's tokens with the model that produced them.
/// Reading that off the job at display time would be wrong the moment the job
/// is edited, so it is written to the RUN and must survive a round trip —
/// through both read paths, since the history list and the detail view use
/// different queries.
#[test]
fn run_environment_round_trips_through_both_read_paths() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Planning", &["a"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();

    db.user()
        .set_run_environment(
            run_id,
            Some("Qwen3.6-35B-A3B"),
            Some(true),
            Some("high"),
            Some(32768),
        )
        .unwrap();

    let run = db.user().get_job_run(run_id).unwrap();
    assert_eq!(run.model_id.as_deref(), Some("Qwen3.6-35B-A3B"));
    assert_eq!(run.model_thinking, Some(true));
    assert_eq!(run.model_effort.as_deref(), Some("high"));
    assert_eq!(run.context_size, Some(32768));

    let listed = db.user().list_job_runs(job_id).unwrap();
    assert_eq!(listed[0].model_id.as_deref(), Some("Qwen3.6-35B-A3B"));
    assert_eq!(listed[0].model_thinking, Some(true));
    assert_eq!(listed[0].context_size, Some(32768));
}

/// A run recorded before this existed reads back as NULL, not as a row of
/// defaults — "not recorded" and "ran on an unnamed model with thinking off"
/// are different claims, and only one of them is true.
#[test]
fn run_environment_is_null_when_never_recorded() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Planning", &["a"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();

    let run = db.user().get_job_run(run_id).unwrap();
    assert!(run.model_id.is_none());
    assert!(run.model_thinking.is_none());
    assert!(run.model_effort.is_none());
    assert!(run.context_size.is_none());
}

/// Reasoning off is a recorded fact, not an absence: `Some(false)` must not
/// collapse into `None` on the way through SQLite.
#[test]
fn run_environment_records_thinking_off_distinctly() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Planning", &["a"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();

    db.user()
        .set_run_environment(run_id, Some("gpt-oss-120b"), Some(false), None, Some(8192))
        .unwrap();

    let run = db.user().get_job_run(run_id).unwrap();
    assert_eq!(run.model_thinking, Some(false));
    assert!(run.model_effort.is_none());
}

#[test]
fn failure_path_records_error_on_run_and_step() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Will fail", &["a", "b"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "scheduled", &["a".to_string(), "b".to_string()])
        .unwrap();

    db.user().mark_run_started(run_id, 10).unwrap();
    db.user().mark_run_step_started(run_id, 0, 10, "a").unwrap();
    db.user()
        .mark_run_step_finished(run_id, 0, "succeeded", Some("ok"), None, 20, None)
        .unwrap();
    db.user()
        .mark_run_step_started(run_id, 1, 20, "ok\n\nb")
        .unwrap();
    db.user()
        .mark_run_step_finished(run_id, 1, "failed", None, Some("boom"), 30, None)
        .unwrap();
    db.user()
        .mark_run_finished(run_id, "failed", 30, Some("boom"))
        .unwrap();

    let run = db.user().get_job_run(run_id).unwrap();
    assert_eq!(run.status, "failed");
    assert_eq!(run.trigger, "scheduled");
    assert_eq!(run.error.as_deref(), Some("boom"));
    assert_eq!(run.steps[1].status, "failed");
    assert_eq!(run.steps[1].error.as_deref(), Some("boom"));
}

#[test]
fn list_job_runs_orders_newest_first() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Many runs", &["a"]);

    let r1 = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));
    let r2 = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));
    let r3 = db
        .user()
        .create_job_run(job_id, "scheduled", &["a".to_string()])
        .unwrap();

    let runs = db.user().list_job_runs(job_id).unwrap();
    let ids: Vec<i64> = runs.iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![r3, r2, r1]);
}

#[test]
fn mark_run_started_does_not_overwrite_already_running() {
    // If the runner double-fires (shouldn't happen, but be defensive)
    // mark_run_started must not reset started_at on a row that's
    // already moved past 'queued'.
    let db = test_db();
    let job_id = job_with_steps(&db, "Idempotent", &["a"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();
    db.user().mark_run_started(run_id, 100).unwrap();
    db.user().mark_run_started(run_id, 999).unwrap();
    let run = db.user().get_job_run(run_id).unwrap();
    assert_eq!(run.started_at, Some(100));
}

#[test]
fn delete_job_cascades_runs_and_run_steps() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Doomed pipeline", &["a", "b"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string(), "b".to_string()])
        .unwrap();
    db.user().mark_run_started(run_id, 1).unwrap();
    db.user().mark_run_step_started(run_id, 0, 1, "a").unwrap();

    db.user().delete_job(job_id).unwrap();

    assert!(db.user().list_job_runs(job_id).unwrap().is_empty());
    let conn = db.conn.lock().unwrap();
    let count: i64 = conn
        .query_row("SELECT count(*) FROM job_run_steps", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn recover_orphan_runs_sweeps_running_and_queued() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Will be orphaned", &["a", "b"]);

    // One run that got as far as starting step 0, then the app died.
    let r1 = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string(), "b".to_string()])
        .unwrap();
    db.user().mark_run_started(r1, 100).unwrap();
    db.user().mark_run_step_started(r1, 0, 100, "a").unwrap();

    // One run that never even started (queued only).
    let r2 = db
        .user()
        .create_job_run(job_id, "scheduled", &["a".to_string(), "b".to_string()])
        .unwrap();

    // One previously-completed run that must NOT be touched.
    let r3 = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string(), "b".to_string()])
        .unwrap();
    db.user().mark_run_started(r3, 50).unwrap();
    db.user().mark_run_step_started(r3, 0, 50, "a").unwrap();
    db.user()
        .mark_run_step_finished(r3, 0, "succeeded", Some("out"), None, 60, None)
        .unwrap();
    db.user()
        .mark_run_step_started(r3, 1, 60, "out\n\nb")
        .unwrap();
    db.user()
        .mark_run_step_finished(r3, 1, "succeeded", Some("done"), None, 70, None)
        .unwrap();
    db.user()
        .mark_run_finished(r3, "succeeded", 70, None)
        .unwrap();

    let swept = db.user().recover_orphan_runs().unwrap();
    assert_eq!(swept, 2);

    let run1 = db.user().get_job_run(r1).unwrap();
    assert_eq!(run1.status, "interrupted");
    assert!(run1.finished_at.is_some());
    assert!(run1.error.as_deref().unwrap_or("").contains("closed"));
    // Step 0 was 'running' → swept to 'cancelled'. Step 1 was 'pending'
    // → untouched.
    assert_eq!(run1.steps[0].status, "cancelled");
    assert!(run1.steps[0]
        .error
        .as_deref()
        .unwrap_or("")
        .contains("closed"));
    assert_eq!(run1.steps[1].status, "pending");

    let run2 = db.user().get_job_run(r2).unwrap();
    assert_eq!(run2.status, "interrupted");
    assert_eq!(run2.steps[0].status, "pending");

    let run3 = db.user().get_job_run(r3).unwrap();
    assert_eq!(run3.status, "succeeded");
    assert_eq!(run3.finished_at, Some(70));
}

#[test]
fn recover_orphan_runs_is_idempotent() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Orphan", &["a"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();
    db.user().mark_run_started(run_id, 1).unwrap();

    let first = db.user().recover_orphan_runs().unwrap();
    let second = db.user().recover_orphan_runs().unwrap();
    assert_eq!(first, 1);
    assert_eq!(second, 0);

    let run = db.user().get_job_run(run_id).unwrap();
    assert_eq!(run.status, "interrupted");
}

#[test]
fn recover_orphan_runs_preserves_existing_finished_at() {
    // Edge case: a run row that's stuck at 'running' but somehow has
    // a finished_at already (shouldn't happen, but be defensive). The
    // sweep must not stomp the existing timestamp.
    let db = test_db();
    let job_id = job_with_steps(&db, "Edge", &["a"]);
    let run_id = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE job_runs SET status = 'running', started_at = 10, finished_at = 999
                 WHERE id = ?1",
            params![run_id],
        )
        .unwrap();
    }
    db.user().recover_orphan_runs().unwrap();
    let run = db.user().get_job_run(run_id).unwrap();
    assert_eq!(run.status, "interrupted");
    assert_eq!(run.finished_at, Some(999));
}

#[test]
fn save_message_with_tool_calls() {
    let db = test_db();
    db.user().create_conversation("c1", "Test").unwrap();
    db.user().save_message(
            "c1",
            "assistant",
            "",
            Some(r#"[{"id":"call_1","type":"function","function":{"name":"web_search","arguments":"{\"query\":\"test\"}"}}]"#),
            None,
            None,
        )
        .unwrap();
    db.user()
        .save_message(
            "c1",
            "tool",
            "search results here",
            None,
            Some("call_1"),
            None,
        )
        .unwrap();

    let conv = db.user().get_conversation("c1").unwrap();
    assert_eq!(conv.messages.len(), 2);
    assert!(conv.messages[0].tool_calls.is_some());
    assert_eq!(conv.messages[1].tool_call_id.as_deref(), Some("call_1"));
}

#[test]
fn prompt_catalog_crud() {
    let db = test_db();
    let id = db
        .user()
        .create_prompt(&SavedPromptInput {
            name: "My dup audit".to_string(),
            scope: "audit".to_string(),
            prompt: "look for duplication".to_string(),
        })
        .unwrap();
    let all = db.user().list_prompts().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].id, id);
    assert_eq!(all[0].name, "My dup audit");
    assert_eq!(all[0].scope, "audit");
    assert_eq!(all[0].prompt, "look for duplication");

    db.user().delete_prompt(id).unwrap();
    assert!(db.user().list_prompts().unwrap().is_empty());
}

#[test]
fn guided_planning_config_and_run_state_round_trip() {
    let db = test_db();
    let cfg = r#"{"initial_description":"Build a guided planning feature","plan_output_dir":"plan/guided-planning"}"#;
    let id = db
        .user()
        .create_job(&JobInput {
            job_type: "guided_planning".to_string(),
            type_config: Some(cfg.to_string()),
            ..sample_job_input("Planner")
        })
        .unwrap();

    let job = db.user().get_job(id).unwrap();
    assert_eq!(job.job_type, "guided_planning");
    assert_eq!(job.type_config.as_deref(), Some(cfg));

    let run_id = db
        .user()
        .create_job_run(id, "manual", &["go".to_string()])
        .unwrap();

    // New runs start with no planning state.
    assert_eq!(db.user().get_job_run(run_id).unwrap().planning_state, None);

    // Persist a milestone blob and read it back via both run accessors.
    let blob = r#"{"stage":"planning","milestone":"overview_written"}"#;
    db.user()
        .set_run_planning_state(run_id, Some(blob))
        .unwrap();
    assert_eq!(
        db.user()
            .get_job_run(run_id)
            .unwrap()
            .planning_state
            .as_deref(),
        Some(blob)
    );
    assert_eq!(
        db.user().list_job_runs(id).unwrap()[0]
            .planning_state
            .as_deref(),
        Some(blob)
    );

    // Parking as needs_input is a non-terminal status change.
    db.user().set_run_status(run_id, "needs_input").unwrap();
    assert_eq!(db.user().get_job_run(run_id).unwrap().status, "needs_input");
}

// ---------------------------------------------------------------------------
// Agentic memory (plan/archive/agentic-memory/phase-01-rust-memory-core.md)
//
// Synthetic vectors throughout: these assert the storage, ranking and cursor
// logic, none of which should depend on a 65 MB ONNX model being present.
// The embedder has its own tests, and the one that needs real weights is
// #[ignore]d.
// ---------------------------------------------------------------------------

const MODEL: &str = "test-model";

/// A unit vector pointing along `axis` — orthogonal to every other axis, so
/// cosine between two of them is exactly 0 and against itself exactly 1.
fn axis_vector(axis: usize) -> Vec<f32> {
    let mut v = vec![0.0; 8];
    v[axis] = 1.0;
    v
}

/// A vector `t` of the way from axis 0 toward axis 1 — for graded similarity.
fn blend(t: f32) -> Vec<f32> {
    let mut v = vec![0.0; 8];
    v[0] = 1.0 - t;
    v[1] = t;
    v
}

#[test]
fn memory_insert_and_list_round_trips() {
    let db = test_db();
    let id = db
        .user()
        .insert_memory(
            "Prefers tabs over spaces",
            "preference",
            &axis_vector(0),
            MODEL,
            Some("conv-1"),
            "extracted",
            1_000,
        )
        .unwrap();

    let rows = db.user().list_memories(0, 10, None).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].content, "Prefers tabs over spaces");
    assert_eq!(rows[0].category, "preference");
    assert_eq!(rows[0].source_conversation_id.as_deref(), Some("conv-1"));
    // A new memory is as fresh as it will ever be.
    assert_eq!(rows[0].created_at, rows[0].last_seen_at);
    assert_eq!(rows[0].use_count, 0);
    assert_eq!(db.user().count_memories().unwrap(), 1);
}

/// The memory must outlive its source conversation — deleting a chat cannot
/// delete what was learned from it. That is what incognito is for. Hence no
/// foreign key on source_conversation_id.
#[test]
fn deleting_the_source_conversation_keeps_the_memory() {
    let db = test_db();
    db.user().create_conversation("conv-1", "Chat").unwrap();
    db.user()
        .insert_memory(
            "Lives in Toronto",
            "fact",
            &axis_vector(0),
            MODEL,
            Some("conv-1"),
            "extracted",
            1_000,
        )
        .unwrap();

    db.user().delete_conversation("conv-1").unwrap();

    assert_eq!(db.user().count_memories().unwrap(), 1);
    assert_eq!(
        db.user().list_memories(0, 10, None).unwrap()[0]
            .source_conversation_id
            .as_deref(),
        Some("conv-1")
    );
}

#[test]
fn search_ranks_by_similarity_and_returns_top_k() {
    let db = test_db();
    db.user()
        .insert_memory(
            "exact",
            "fact",
            &blend(0.0),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();
    db.user()
        .insert_memory(
            "close",
            "fact",
            &blend(0.25),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();
    db.user()
        .insert_memory("far", "fact", &blend(0.9), MODEL, None, "extracted", 1_000)
        .unwrap();

    let hits = db
        .user()
        .search_memories(&blend(0.0), MODEL, 2, 0.0, 1_000)
        .unwrap();

    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].memory.content, "exact");
    assert_eq!(hits[1].memory.content, "close");
    assert!(hits[0].similarity > hits[1].similarity);
}

#[test]
fn search_applies_the_minimum_similarity() {
    let db = test_db();
    db.user()
        .insert_memory(
            "same",
            "fact",
            &axis_vector(0),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();
    db.user()
        .insert_memory(
            "orthogonal",
            "fact",
            &axis_vector(1),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();

    let hits = db
        .user()
        .search_memories(&axis_vector(0), MODEL, 10, 0.5, 1_000)
        .unwrap();

    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.content, "same");
}

/// Cosine between vectors from two different embedding spaces is a number
/// with no meaning. Acting on it would be worse than recalling nothing, so
/// rows from another model are skipped rather than scored.
#[test]
fn search_ignores_rows_embedded_by_another_model() {
    let db = test_db();
    db.user()
        .insert_memory(
            "current",
            "fact",
            &axis_vector(0),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();
    db.user()
        .insert_memory(
            "legacy",
            "fact",
            &axis_vector(0),
            "older-model",
            None,
            "extracted",
            1_000,
        )
        .unwrap();

    let hits = db
        .user()
        .search_memories(&axis_vector(0), MODEL, 10, 0.0, 1_000)
        .unwrap();

    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.content, "current");
}

/// Recency breaks ties; it must not bury an old-but-true fact under a recent
/// irrelevant one. The floor of 0.5 is the exact guarantee: an ancient exact
/// match still beats anything less than half as similar. It does NOT beat a
/// fresh 0.83-similar one — that is the deliberate cost of letting recency
/// mean anything at all, and this test pins the line where it falls.
#[test]
fn recency_breaks_ties_without_overturning_relevance() {
    let db = test_db();
    let year_ms = 365i64 * 86_400_000;
    let now = 10 * year_ms;

    db.user()
        .insert_memory(
            "old but exact",
            "fact",
            &blend(0.0),
            MODEL,
            None,
            "extracted",
            now - 5 * year_ms,
        )
        .unwrap();
    // blend(0.75) is ~0.32 similar to blend(0.0) — under the floor, so no
    // amount of freshness can lift it past a five-year-old exact match.
    db.user()
        .insert_memory(
            "fresh but far weaker",
            "fact",
            &blend(0.75),
            MODEL,
            None,
            "extracted",
            now,
        )
        .unwrap();
    let hits = db
        .user()
        .search_memories(&blend(0.0), MODEL, 10, 0.0, now)
        .unwrap();
    assert_eq!(hits[0].memory.content, "old but exact");

    // Same similarity, different age → the fresher one wins.
    let db2 = test_db();
    db2.user()
        .insert_memory(
            "stale",
            "fact",
            &blend(0.0),
            MODEL,
            None,
            "extracted",
            now - 5 * year_ms,
        )
        .unwrap();
    db2.user()
        .insert_memory("recent", "fact", &blend(0.0), MODEL, None, "extracted", now)
        .unwrap();
    let hits2 = db2
        .user()
        .search_memories(&blend(0.0), MODEL, 10, 0.0, now)
        .unwrap();
    assert_eq!(hits2[0].memory.content, "recent");
}

#[test]
fn search_bumps_usage_on_the_rows_it_returns() {
    let db = test_db();
    db.user()
        .insert_memory(
            "used",
            "fact",
            &axis_vector(0),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();
    db.user()
        .insert_memory(
            "unused",
            "fact",
            &axis_vector(1),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();

    db.user()
        .search_memories(&axis_vector(0), MODEL, 10, 0.5, 5_000)
        .unwrap();

    let rows = db.user().list_memories(0, 10, None).unwrap();
    let used = rows.iter().find(|m| m.content == "used").unwrap();
    let unused = rows.iter().find(|m| m.content == "unused").unwrap();
    assert_eq!(used.use_count, 1);
    assert_eq!(used.last_seen_at, 5_000);
    assert_eq!(unused.use_count, 0);
    assert_eq!(unused.last_seen_at, 1_000);
}

/// Deciding not to store a duplicate is not the memory being used — counting
/// it would inflate the usage figures the manager UI reports.
#[test]
fn find_similar_returns_the_best_match_without_bumping_usage() {
    let db = test_db();
    db.user()
        .insert_memory(
            "near duplicate",
            "fact",
            &blend(0.05),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();
    db.user()
        .insert_memory(
            "unrelated",
            "fact",
            &axis_vector(4),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();

    let hit = db
        .user()
        .find_similar(&blend(0.0), MODEL, 0.9, 2_000)
        .unwrap()
        .expect("a near-duplicate should match");
    assert_eq!(hit.memory.content, "near duplicate");

    assert!(db
        .user()
        .list_memories(0, 10, None)
        .unwrap()
        .iter()
        .all(|m| m.use_count == 0));
}

#[test]
fn find_similar_is_none_below_the_threshold() {
    let db = test_db();
    db.user()
        .insert_memory(
            "unrelated",
            "fact",
            &axis_vector(4),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();
    assert!(db
        .user()
        .find_similar(&axis_vector(0), MODEL, 0.9, 2_000)
        .unwrap()
        .is_none());
}

/// Content and embedding are two representations of one fact. A row whose
/// text says one thing while its vector says another is recalled for the
/// wrong query and then shown as the wrong answer.
#[test]
fn updating_content_replaces_the_vector_too() {
    let db = test_db();
    let id = db
        .user()
        .insert_memory(
            "old wording",
            "fact",
            &axis_vector(0),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();

    assert!(db
        .user()
        .update_memory_content(&id, "new wording", &axis_vector(3), MODEL)
        .unwrap());

    assert!(db
        .user()
        .search_memories(&axis_vector(0), MODEL, 10, 0.5, 2_000)
        .unwrap()
        .is_empty());
    let hits = db
        .user()
        .search_memories(&axis_vector(3), MODEL, 10, 0.5, 2_000)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.content, "new wording");
}

#[test]
fn delete_and_clear_report_what_they_removed() {
    let db = test_db();
    let id = db
        .user()
        .insert_memory(
            "a",
            "fact",
            &axis_vector(0),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();
    db.user()
        .insert_memory(
            "b",
            "fact",
            &axis_vector(1),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();

    assert!(db.user().delete_memory(&id).unwrap());
    assert!(
        !db.user().delete_memory(&id).unwrap(),
        "second delete removes nothing"
    );
    assert_eq!(db.user().delete_all_memories().unwrap(), 1);
    assert_eq!(db.user().count_memories().unwrap(), 0);
}

#[test]
fn list_filters_by_content_substring() {
    let db = test_db();
    db.user()
        .insert_memory(
            "prefers dark mode",
            "preference",
            &axis_vector(0),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();
    db.user()
        .insert_memory(
            "lives in Toronto",
            "fact",
            &axis_vector(1),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();

    let hits = db.user().list_memories(0, 10, Some("Toronto")).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].content, "lives in Toronto");
}

/// The manager shows where a memory came from. A LEFT JOIN, so a memory
/// whose source chat was deleted still lists — it outlives its source by
/// design, and a row vanishing from the manager would leave the user unable
/// to delete something still being recalled.
#[test]
fn list_resolves_the_source_conversation_title() {
    let db = test_db();
    db.user()
        .create_conversation("conv-1", "Editor preferences")
        .unwrap();
    db.user()
        .insert_memory(
            "Prefers tabs.",
            "preference",
            &axis_vector(0),
            MODEL,
            Some("conv-1"),
            "extracted",
            1_000,
        )
        .unwrap();

    let rows = db.user().list_memories(0, 10, None).unwrap();
    assert_eq!(rows[0].source_title.as_deref(), Some("Editor preferences"));

    db.user().delete_conversation("conv-1").unwrap();
    let after = db.user().list_memories(0, 10, None).unwrap();
    assert_eq!(
        after.len(),
        1,
        "the memory outlives its source conversation"
    );
    assert!(after[0].source_title.is_none());
}

/// Search does not join for provenance — nothing in the recall path needs a
/// conversation title, and paying for the join per query would be waste.
#[test]
fn search_leaves_the_source_title_unresolved() {
    let db = test_db();
    db.user()
        .create_conversation("conv-1", "Editor preferences")
        .unwrap();
    db.user()
        .insert_memory(
            "Prefers tabs.",
            "preference",
            &axis_vector(0),
            MODEL,
            Some("conv-1"),
            "extracted",
            1_000,
        )
        .unwrap();

    let hits = db
        .user()
        .search_memories(&axis_vector(0), MODEL, 5, 0.5, 2_000)
        .unwrap();
    assert!(hits[0].memory.source_title.is_none());
    assert_eq!(
        hits[0].memory.source_conversation_id.as_deref(),
        Some("conv-1")
    );
}

#[test]
fn memory_cursor_defaults_to_enabled_and_unextracted() {
    let db = test_db();
    db.user().create_conversation("conv-1", "Chat").unwrap();

    let cursor = db.user().get_memory_cursor("conv-1").unwrap();
    assert!(cursor.memory_enabled);
    // -1, because sort_order starts at 0 and 0 would mean "the first message
    // is already done".
    assert_eq!(cursor.memory_extracted_to, -1);
}

/// The extraction scheduler races conversation deletion. "Process this chat
/// that no longer exists" is the wrong default for a privacy feature.
#[test]
fn memory_cursor_of_a_missing_conversation_reads_as_disabled() {
    let db = test_db();
    let cursor = db.user().get_memory_cursor("never-existed").unwrap();
    assert!(!cursor.memory_enabled);
    assert_eq!(cursor.memory_extracted_to, -1);
}

#[test]
fn a_chat_that_is_incognito_or_gone_stores_no_memory() {
    let db = test_db();
    let user = db.user();
    user.create_conversation("conv-1", "Chat").unwrap();
    let vector = blend(0.0);
    let learned = || Learned::New {
        content: "Speaks French.",
        category: "fact",
        embedding: &vector,
    };
    let store = |id: &str| user.store_from_chat(id, learned(), MODEL, 1_000).unwrap();

    user.set_memory_enabled("conv-1", false).unwrap();
    assert!(!store("conv-1"));
    assert!(!store("conv-gone"));
    assert_eq!(user.count_memories().unwrap(), 0);

    user.set_memory_enabled("conv-1", true).unwrap();
    assert!(store("conv-1"));
    let all = user.list_memories(0, 10, None).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].source_conversation_id.as_deref(), Some("conv-1"));
    assert_eq!(all[0].origin, "extracted");
}

#[test]
fn memory_enabled_flag_persists_both_ways() {
    let db = test_db();
    db.user().create_conversation("conv-1", "Chat").unwrap();

    db.user().set_memory_enabled("conv-1", false).unwrap();
    assert!(
        !db.user()
            .get_memory_cursor("conv-1")
            .unwrap()
            .memory_enabled
    );

    db.user().set_memory_enabled("conv-1", true).unwrap();
    assert!(
        db.user()
            .get_memory_cursor("conv-1")
            .unwrap()
            .memory_enabled
    );
}

/// Two extraction passes can overlap — an idle timer firing as the user
/// switches away — and the later-finishing one may hold the older cursor.
/// Taking the max stops a stale writer re-distilling turns already done.
#[test]
fn the_watermark_advances_but_never_retreats() {
    let db = test_db();
    let user = db.user();
    user.create_conversation("conv-1", "Chat").unwrap();
    for text in ["q1", "a1", "q2"] {
        user.save_message("conv-1", "user", text, None, None, None)
            .unwrap();
    }
    let ids: Vec<i64> = user
        .get_conversation("conv-1")
        .unwrap()
        .messages
        .iter()
        .map(|m| m.id)
        .collect();
    let mark = || {
        user.get_memory_cursor("conv-1")
            .unwrap()
            .memory_extracted_to
    };

    assert!(user.mark_memory_read("conv-1", ids[1]).unwrap());
    assert_eq!(mark(), 2);
    assert!(user.mark_memory_read("conv-1", ids[0]).unwrap());
    assert_eq!(mark(), 2);
    assert!(user.mark_memory_read("conv-1", ids[2]).unwrap());
    assert_eq!(mark(), 3);

    // Cut while a pass was reading it: the new message has the old one's
    // place, and is still to be read.
    user.truncate_messages("conv-1", 2).unwrap();
    user.save_message("conv-1", "user", "q2 again", None, None, None)
        .unwrap();
    assert!(!user.mark_memory_read("conv-1", ids[2]).unwrap());
    assert_eq!(mark(), 2);
}

#[test]
fn the_memory_filter_finds_percent_signs_and_underscores_as_typed() {
    let db = test_db();
    for (i, text) in [
        "Wants 100% test coverage",
        "Weighs 1000 g parcels",
        "Writes snake_case names",
        "Keeps a snakeskin",
        "Shares C:\\work with Bob",
    ]
    .iter()
    .enumerate()
    {
        db.user()
            .insert_memory(text, "fact", &[1.0], "m", None, "explicit", i as i64)
            .unwrap();
    }
    let found = |filter: &str| -> Vec<String> {
        let all = db.user().list_memories(0, 50, Some(filter)).unwrap();
        all.into_iter().map(|m| m.content).collect()
    };
    assert_eq!(found("100%"), ["Wants 100% test coverage"]);
    assert_eq!(found("snake_"), ["Writes snake_case names"]);
    assert_eq!(found(" c:\\ "), ["Shares C:\\work with Bob"]);
    assert_eq!(found("%").len(), 1);
    assert_eq!(found("  ").len(), 5);
}

// ---------------------------------------------------------------------------
// Cached images
// ---------------------------------------------------------------------------

/// A row with plausible values; `hash` and `source_url` are what the tests
/// actually vary, and `bytes` drives the eviction maths.
fn img(hash: &str, url: &str, bytes: i64) -> ImageRow {
    ImageRow {
        hash: hash.to_string(),
        source_url: url.to_string(),
        source: "commons".to_string(),
        mime: "image/jpeg".to_string(),
        width: 800,
        height: 600,
        bytes,
        license: Some("cc-by-sa-4.0".to_string()),
        attribution: Some("A Photographer".to_string()),
        description_url: Some("https://commons.wikimedia.org/wiki/File:X.jpg".to_string()),
        embeddable: true,
        created_at: 0,
        last_used_at: 0,
    }
}

/// Force a known `last_used_at` so eviction order is deterministic rather than
/// dependent on how fast the test machine inserts rows.
fn set_used_at(db: &InstanceDb, hash: &str, at: i64) {
    let conn = db.conn.lock().unwrap();
    conn.execute(
        "UPDATE images SET last_used_at = ?1 WHERE hash = ?2",
        params![at, hash],
    )
    .unwrap();
}

#[test]
fn a_picture_is_found_at_every_address_it_was_seen_at() {
    let db = test_db();
    let user = db.user();
    let hash = "a".repeat(64);
    let mut first = img(&hash, "https://e.com/a.png?w=800", 100);
    first.attribution = Some("Ann".into());
    user.insert_image(&first).unwrap();
    user.insert_image(&img(&hash, "https://e.com/a.png", 100))
        .unwrap();
    for url in ["https://e.com/a.png?w=800", "https://e.com/a.png"] {
        let row = user.image_by_source_url(url).unwrap().unwrap();
        assert_eq!(row.hash, hash);
        // Callers match rows to a message by the address they asked for.
        assert_eq!(row.source_url, url);
        assert_eq!(row.attribution.as_deref(), Some("Ann"));
    }
    user.delete_images(std::slice::from_ref(&hash)).unwrap();
    assert!(user
        .image_by_source_url("https://e.com/a.png")
        .unwrap()
        .is_none());
}

#[test]
fn image_round_trips_by_source_url() {
    let db = test_db();
    db.user()
        .insert_image(&img("a".repeat(64).as_str(), "https://e.com/a.jpg", 100))
        .unwrap();

    let found = db
        .user()
        .image_by_source_url("https://e.com/a.jpg")
        .unwrap();
    let found = found.expect("inserted image should be found");
    assert_eq!(found.hash, "a".repeat(64));
    assert!(found.embeddable);
    assert_eq!(found.attribution.as_deref(), Some("A Photographer"));

    assert!(db
        .user()
        .image_by_source_url("https://e.com/missing.jpg")
        .unwrap()
        .is_none());
}

#[test]
fn reinserting_the_same_bytes_keeps_the_first_provenance() {
    let db = test_db();
    let hash = "b".repeat(64);
    db.user()
        .insert_image(&img(&hash, "https://e.com/first.jpg", 100))
        .unwrap();

    // Same bytes arriving again from a scrape with no licence must not
    // downgrade the record we already have.
    let mut poorer = img(&hash, "https://e.com/second.jpg", 100);
    poorer.source = "page_og".to_string();
    poorer.license = Some("unknown".to_string());
    poorer.attribution = None;
    poorer.embeddable = false;
    db.user().insert_image(&poorer).unwrap();

    let kept = db
        .user()
        .image_by_source_url("https://e.com/first.jpg")
        .unwrap()
        .expect("first row survives");
    assert_eq!(kept.license.as_deref(), Some("cc-by-sa-4.0"));
    assert!(kept.embeddable, "the richer provenance must win");
}

#[test]
fn deleting_a_conversation_orphans_only_its_own_images() {
    let db = test_db();
    db.user().create_conversation("c1", "One").unwrap();
    db.user().create_conversation("c2", "Two").unwrap();

    let solo = "c".repeat(64);
    let shared = "d".repeat(64);
    db.user()
        .insert_image(&img(&solo, "https://e.com/solo.jpg", 10))
        .unwrap();
    db.user()
        .insert_image(&img(&shared, "https://e.com/shared.jpg", 10))
        .unwrap();

    db.user().link_image("c1", &solo).unwrap();
    db.user().link_image("c1", &shared).unwrap();
    db.user().link_image("c2", &shared).unwrap();

    assert!(db.user().unreferenced_image_hashes().unwrap().is_empty());

    db.user().delete_conversation("c1").unwrap();

    // The cascade unlinked c1's rows; only the image nothing else references
    // is now collectable.
    let orphans = db.user().unreferenced_image_hashes().unwrap();
    assert_eq!(orphans, vec![solo.clone()]);

    db.user().delete_images(&orphans).unwrap();
    assert!(db
        .user()
        .image_by_source_url("https://e.com/solo.jpg")
        .unwrap()
        .is_none());
    assert!(
        db.user()
            .image_by_source_url("https://e.com/shared.jpg")
            .unwrap()
            .is_some(),
        "an image another conversation still uses must survive"
    );
}

#[test]
fn linking_the_same_image_twice_is_a_no_op() {
    let db = test_db();
    db.user().create_conversation("c1", "One").unwrap();
    let hash = "e".repeat(64);
    db.user()
        .insert_image(&img(&hash, "https://e.com/x.jpg", 10))
        .unwrap();

    db.user().link_image("c1", &hash).unwrap();
    db.user().link_image("c1", &hash).unwrap();

    db.user().delete_conversation("c1").unwrap();
    assert_eq!(db.user().unreferenced_image_hashes().unwrap(), vec![hash]);
}

#[test]
fn eviction_takes_least_recently_used_until_under_cap() {
    let db = test_db();
    let (old, mid, new) = ("1".repeat(64), "2".repeat(64), "3".repeat(64));
    db.user()
        .insert_image(&img(&old, "https://e.com/old.jpg", 100))
        .unwrap();
    db.user()
        .insert_image(&img(&mid, "https://e.com/mid.jpg", 100))
        .unwrap();
    db.user()
        .insert_image(&img(&new, "https://e.com/new.jpg", 100))
        .unwrap();
    set_used_at(&db, &old, 1);
    set_used_at(&db, &mid, 2);
    set_used_at(&db, &new, 3);

    assert_eq!(db.user().images_total_bytes().unwrap(), 300);

    // Under the cap: nothing goes.
    assert!(db.user().images_to_evict(300).unwrap().is_empty());

    // Needs 100 freed → the oldest alone.
    assert_eq!(db.user().images_to_evict(200).unwrap(), vec![old.clone()]);

    // Needs 200 freed → the two oldest, in order.
    assert_eq!(db.user().images_to_evict(100).unwrap(), vec![old, mid]);
}

#[test]
fn eviction_ignores_whether_an_image_is_referenced() {
    let db = test_db();
    db.user().create_conversation("c1", "One").unwrap();
    let hash = "f".repeat(64);
    db.user()
        .insert_image(&img(&hash, "https://e.com/x.jpg", 100))
        .unwrap();
    db.user().link_image("c1", &hash).unwrap();

    // The cap is a disk limit, not a retention promise: a live conversation's
    // image is still evictable, and rehydration will simply not find it.
    assert_eq!(db.user().images_to_evict(10).unwrap(), vec![hash]);
}

#[test]
fn displaying_an_image_moves_it_out_of_the_eviction_line() {
    let db = test_db();
    let (stale, viewed) = ("7".repeat(64), "8".repeat(64));
    db.user()
        .insert_image(&img(&stale, "https://e.com/stale.jpg", 100))
        .unwrap();
    db.user()
        .insert_image(&img(&viewed, "https://e.com/viewed.jpg", 100))
        .unwrap();
    set_used_at(&db, &stale, 1);
    set_used_at(&db, &viewed, 2);

    // Before any display, the older fetch is first in line.
    assert_eq!(db.user().images_to_evict(100).unwrap(), vec![stale.clone()]);

    // Serving the older one over the protocol counts as use, which is the
    // whole reason touch_images exists: an image fetched long ago but looked
    // at daily should outlive one fetched recently and never viewed.
    db.user()
        .touch_images(std::slice::from_ref(&viewed))
        .unwrap();
    db.user()
        .touch_images(std::slice::from_ref(&stale))
        .unwrap();
    set_used_at(&db, &viewed, 10);
    set_used_at(&db, &stale, 20);

    assert_eq!(db.user().images_to_evict(100).unwrap(), vec![viewed]);
}

#[test]
fn image_lookup_by_hash_matches_lookup_by_url() {
    let db = test_db();
    let hash = "9".repeat(64);
    db.user()
        .insert_image(&img(&hash, "https://e.com/x.jpg", 10))
        .unwrap();

    let by_hash = db
        .user()
        .image_by_hash(&hash)
        .unwrap()
        .expect("found by hash");
    let by_url = db
        .user()
        .image_by_source_url("https://e.com/x.jpg")
        .unwrap()
        .expect("found by url");
    assert_eq!(by_hash.hash, by_url.hash);
    assert_eq!(by_hash.mime, by_url.mime);

    assert!(db.user().image_by_hash(&"0".repeat(64)).unwrap().is_none());
}

#[test]
fn touching_nothing_is_not_an_error() {
    let db = test_db();
    db.user().touch_images(&[]).unwrap();
}

/// The rehydration contract, at the layer that enforces it: a URL with no
/// cached row yields nothing. `image_resolve`'s `lookup_only` path returns
/// exactly what this lookup finds and fetches nothing, so an evicted image
/// stops rendering rather than becoming a request nobody can vouch for.
#[test]
fn a_lookup_miss_yields_nothing_to_rehydrate_from() {
    let db = test_db();
    db.user().create_conversation("c1", "One").unwrap();
    let hash = "a1".repeat(32);
    db.user()
        .insert_image(&img(&hash, "https://e.com/known.jpg", 10))
        .unwrap();
    db.user().link_image("c1", &hash).unwrap();

    assert!(db
        .user()
        .image_by_source_url("https://e.com/known.jpg")
        .unwrap()
        .is_some());
    assert!(db
        .user()
        .image_by_source_url("https://e.com/evicted.jpg")
        .unwrap()
        .is_none());
}

// --- The old Shell Code-mode table ----------------------------------------

#[test]
fn the_old_shell_code_sessions_table_is_dropped() {
    let db = test_db();
    {
        // A database from before: the table, with a saved thread in it.
        let conn = db.conn.lock().unwrap();
        conn.execute_batch(
            "CREATE TABLE shell_code_sessions (
                cwd TEXT PRIMARY KEY, thread TEXT NOT NULL, updated_at INTEGER NOT NULL
            );
            INSERT INTO shell_code_sessions VALUES ('/work', '{}', 1);",
        )
        .unwrap();
    }
    db.migrate().unwrap();
    let conn = db.conn.lock().unwrap();
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'shell_code_sessions'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 0);
}

#[test]
fn a_jobs_inline_key_becomes_a_reference_and_nothing_else_changes() {
    let db = test_db();
    let mut input = sample_job_input("Remote job");
    input.model_remote_base_url = Some("https://api.example.com".into());
    input.model_remote_api_key = Some("sk-inline".into());
    input.model_remote_model_id = Some("m".into());
    let id = db.user().create_job(&input).unwrap();

    db.user().set_job_api_key_ref(id, "key_1").unwrap();

    let job = db.user().get_job(id).unwrap();
    assert_eq!(job.model_remote_api_key, None);
    assert_eq!(job.model_remote_api_key_id.as_deref(), Some("key_1"));
    assert_eq!(
        job.model_remote_base_url.as_deref(),
        Some("https://api.example.com")
    );
    assert_eq!(job.model_remote_model_id.as_deref(), Some("m"));
    assert!(db.user().set_job_api_key_ref(id + 999, "key_1").is_err());
}

#[test]
fn neighbors_are_the_closest_first_and_dont_count_as_used() {
    let db = test_db();
    let near = db
        .user()
        .insert_memory("near", "fact", &blend(0.1), MODEL, None, "extracted", 1_000)
        .unwrap();
    db.user()
        .insert_memory("mid", "fact", &blend(0.4), MODEL, None, "extracted", 1_000)
        .unwrap();
    db.user()
        .insert_memory(
            "far",
            "fact",
            &axis_vector(2),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap();
    let hits = db
        .user()
        .neighbors(&blend(0.0), MODEL, 5, 0.5, 2_000)
        .unwrap();
    let names: Vec<&str> = hits.iter().map(|h| h.memory.content.as_str()).collect();
    assert_eq!(names, ["near", "mid"]);
    assert_eq!(
        db.user()
            .neighbors(&blend(0.0), MODEL, 1, 0.5, 2_000)
            .unwrap()
            .len(),
        1
    );
    let listed = db.user().list_memories(0, 10, None).unwrap();
    let near_row = listed.iter().find(|m| m.id == near).unwrap();
    assert_eq!(near_row.use_count, 0);
}

#[test]
fn similar_pairs_find_lookalikes_most_alike_first() {
    let db = test_db();
    for (name, v) in [
        ("a", blend(0.0)),
        ("a2", blend(0.05)),
        ("a3", blend(0.3)),
        ("other", axis_vector(3)),
    ] {
        db.user()
            .insert_memory(name, "fact", &v, MODEL, None, "extracted", 1_000)
            .unwrap();
    }
    let pairs = db.user().similar_pairs(MODEL, 0.8, 10).unwrap();
    let named: Vec<(String, String)> = pairs
        .iter()
        .map(|p| (p.a.content.clone(), p.b.content.clone()))
        .collect();
    assert_eq!(named[0], ("a".into(), "a2".into()));
    assert!(named.iter().all(|(x, y)| x != "other" && y != "other"));
    assert!(pairs.windows(2).all(|w| w[0].similarity >= w[1].similarity));
    assert_eq!(db.user().similar_pairs(MODEL, 0.8, 1).unwrap().len(), 1);
}

#[test]
fn daily_stats_count_each_outcome_against_its_day() {
    let db = test_db();
    let now = chrono::Local::now().timestamp_millis();
    let yesterday = now - 24 * 60 * 60 * 1000;
    let attempt = |ms: i64, success: bool, failure: Option<&'static str>| EngineStatDelta {
        attempt: true,
        success,
        failure_column: failure,
        now_ms: ms,
        ..Default::default()
    };
    db.update_engine_stat("yahoo/browser", &attempt(now, true, None))
        .unwrap();
    db.update_engine_stat("yahoo/browser", &attempt(now, false, Some("fail_empty")))
        .unwrap();
    db.update_engine_stat(
        "brave_html/browser",
        &attempt(now, false, Some("fail_rate_limited")),
    )
    .unwrap();
    db.update_engine_stat("yahoo/browser", &attempt(now, false, Some("fail_http")))
        .unwrap();
    db.update_engine_stat("yahoo/browser", &attempt(yesterday, true, None))
        .unwrap();
    db.increment_global("total_queries").unwrap();

    let snap = db.daily_stats_snapshot(14).unwrap();
    assert_eq!(snap.engines.len(), 3);
    let today = &snap.engines[0].day;
    assert!(snap.engines[2].day < *today, "newest day first");
    let yahoo = snap
        .engines
        .iter()
        .find(|e| e.engine == "yahoo/browser" && e.day == *today)
        .unwrap();
    assert_eq!(
        (
            yahoo.attempts,
            yahoo.successes,
            yahoo.fail_empty,
            yahoo.fail_other
        ),
        (3, 1, 1, 1)
    );
    let brave = snap
        .engines
        .iter()
        .find(|e| e.engine == "brave_html/browser")
        .unwrap();
    assert_eq!(brave.fail_rate_limited, 1);
    assert_eq!(snap.globals.len(), 1);
    assert_eq!(snap.globals[0].value, 1);
    // A one-day window holds only today.
    assert!(db
        .daily_stats_snapshot(1)
        .unwrap()
        .engines
        .iter()
        .all(|e| e.day == *today));
    // The lifetime totals are unchanged by any of this.
    let life = db.lifetime_stats_snapshot().unwrap();
    let yahoo_life = life
        .engines
        .iter()
        .find(|e| e.core.engine == "yahoo/browser")
        .unwrap();
    assert_eq!(yahoo_life.core.attempts, 4);

    db.reset_lifetime_stats().unwrap();
    let after = db.daily_stats_snapshot(14).unwrap();
    assert!(after.engines.is_empty() && after.globals.is_empty());
}

// --- Code-tab sessions ---------------------------------------------------

/// A fresh, empty directory under the system temp dir, removed on drop.
/// A folder as a session stores it: canonical, without `\\?\` on Windows.
fn stored(path: &str) -> String {
    crate::file_util::strip_verbatim(&std::fs::canonicalize(path).unwrap())
        .to_string_lossy()
        .into_owned()
}

/// A scratch folder whose path the code-session APIs take as a `&str`.
struct TempDir {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("haruspex_code_session_{tag}_"))
            .tempdir()
            .unwrap();
        let path = crate::file_util::strip_verbatim(&dir.path().canonicalize().unwrap());
        TempDir { _dir: dir, path }
    }
    fn path(&self) -> &str {
        self.path.to_str().unwrap()
    }
}

/// A version-1 snapshot of `n` messages, with a sidecar entry on every
/// message in every index-keyed map.
fn snapshot(n: usize) -> String {
    let messages: Vec<serde_json::Value> = (0..n)
        .map(|i| serde_json::json!({ "role": "user", "content": format!("m{i}") }))
        .collect();
    let map = |v: serde_json::Value| -> serde_json::Value {
        (0..n)
            .map(|i| (i.to_string(), v.clone()))
            .collect::<serde_json::Map<_, _>>()
            .into()
    };
    serde_json::json!({
        "version": 1,
        "savedAt": 42,
        "messages": messages,
        "messageSteps": map(serde_json::json!([{ "name": "run_command" }])),
        "messageStats": map(serde_json::json!({ "durationMs": 1 })),
        "messageStops": map(serde_json::json!("turn-limit")),
        "messageHistorySent": map(serde_json::json!(["a"]))
    })
    .to_string()
}

fn sidecar_keys(snap: &serde_json::Value, field: &str) -> Vec<usize> {
    let mut k: Vec<usize> = snap[field]
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.parse().unwrap())
        .collect();
    k.sort();
    k
}

const SIDECARS: [&str; 4] = [
    "messageSteps",
    "messageStats",
    "messageStops",
    "messageHistorySent",
];

#[test]
fn code_session_create_list_load_save_delete_round_trip() {
    let db = test_db();
    let dir = TempDir::new("roundtrip");
    let created = db
        .user()
        .create_code_session(dir.path(), Some("{\"baseUrl\":\"x\"}"), Some("low"))
        .unwrap();
    assert_eq!(created.id.len(), 36);
    assert_eq!(&created.id[14..15], "4", "v4 uuid");
    assert_eq!(created.title, "");
    assert_eq!(created.root, stored(dir.path()));
    assert_eq!(created.forked_from, None);
    // A fresh session's thread is a valid, empty snapshot.
    let empty: serde_json::Value = serde_json::from_str(&created.thread).unwrap();
    assert_eq!(empty["version"], 1);
    assert_eq!(empty["messages"].as_array().unwrap().len(), 0);

    assert_eq!(db.user().load_code_session(&created.id).unwrap(), created);

    let list = db.user().list_code_sessions().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, created.id);
    assert_eq!(list[0].root, created.root);

    db.user()
        .save_code_session(&created.id, &snapshot(2), Some("Add tests"))
        .unwrap();
    let saved = db.user().load_code_session(&created.id).unwrap();
    assert_eq!(saved.thread, snapshot(2));
    assert_eq!(saved.title, "Add tests");
    assert!(saved.updated_at >= created.updated_at);

    // A save without a title keeps the one the session has.
    db.user()
        .save_code_session(&created.id, &snapshot(3), None)
        .unwrap();
    assert_eq!(
        db.user().load_code_session(&created.id).unwrap().title,
        "Add tests"
    );

    db.user().delete_code_session(&created.id).unwrap();
    assert!(db.user().load_code_session(&created.id).is_err());
    assert!(db.user().list_code_sessions().unwrap().is_empty());
    // Deleting again is not an error; saving a deleted session is.
    db.user().delete_code_session(&created.id).unwrap();
    assert!(db
        .user()
        .save_code_session(&created.id, "{}", None)
        .is_err());
}

#[test]
fn code_session_create_rejects_a_missing_folder_and_a_file() {
    let db = test_db();
    let dir = TempDir::new("reject");
    assert!(db
        .user()
        .create_code_session(&format!("{}/nope", dir.path()), None, None)
        .is_err());
    let file = format!("{}/file.txt", dir.path());
    std::fs::write(&file, "x").unwrap();
    assert!(db.user().create_code_session(&file, None, None).is_err());
    assert!(db.user().list_code_sessions().unwrap().is_empty());
}

#[test]
fn code_session_create_canonicalizes_the_root() {
    let db = test_db();
    let dir = TempDir::new("canon");
    std::fs::create_dir(format!("{}/sub", dir.path())).unwrap();
    let a = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    let b = db
        .user()
        .create_code_session(&format!("{}/sub/..", dir.path()), None, None)
        .unwrap();
    assert_eq!(a.root, b.root);
    assert_ne!(a.id, b.id, "two sessions may share a folder");
}

#[test]
fn code_session_meta_patch_sets_clears_and_leaves_alone() {
    let db = test_db();
    let dir = TempDir::new("meta");
    let s = db
        .user()
        .create_code_session(dir.path(), Some("B"), Some("high"))
        .unwrap();

    // Absent fields are left alone.
    let patch: CodeSessionMetaPatch = serde_json::from_str(r#"{"title":"Renamed"}"#).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    let row = db.user().load_code_session(&s.id).unwrap();
    assert_eq!(row.title, "Renamed");
    assert_eq!(row.backend.as_deref(), Some("B"));
    assert_eq!(row.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(row.thread, s.thread);

    // null clears back to the global setting; a value sets.
    let patch: CodeSessionMetaPatch =
        serde_json::from_str(r#"{"backend":null,"effort":"low"}"#).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    let row = db.user().load_code_session(&s.id).unwrap();
    assert_eq!(row.title, "Renamed");
    assert_eq!(row.backend, None);
    assert_eq!(row.reasoning_effort.as_deref(), Some("low"));

    assert!(db
        .user()
        .update_code_session_meta("missing", &CodeSessionMetaPatch::default())
        .is_err());
}

#[test]
fn code_session_dead_specialists_column_is_left_alone() {
    let db = test_db();
    let dir = TempDir::new("dead-column");
    let s = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    // A database from before specialists were removed still has the column
    // and its data; sessions read, patch and fork round it.
    db.conn()
        .execute(
            "UPDATE code_sessions SET specialists = '[\"a\"]' WHERE id = ?1",
            params![s.id],
        )
        .unwrap();
    let patch: CodeSessionMetaPatch =
        serde_json::from_str(r#"{"specialists":null,"title":"Assets"}"#).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    let row = db.user().load_code_session(&s.id).unwrap();
    assert_eq!(row.title, "Assets");
    let fork = db.user().fork_code_session(&s.id, 0).unwrap();
    assert_eq!(fork.root, row.root);
    let kept: Option<String> = db
        .conn()
        .query_row(
            "SELECT specialists FROM code_sessions WHERE id = ?1",
            params![s.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kept.as_deref(), Some(r#"["a"]"#));
}

#[test]
fn code_session_helpers_start_unset_are_patched_apart_and_follow_a_fork() {
    let db = test_db();
    let dir = TempDir::new("helpers");
    let s = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    // Unset: the ones switched on in Settings.
    assert_eq!(s.helpers, None);

    let patch: CodeSessionMetaPatch = serde_json::from_str(r#"{"helpers":"[\"three\"]"}"#).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    let row = db.user().load_code_session(&s.id).unwrap();
    assert_eq!(row.helpers.as_deref(), Some(r#"["three"]"#));

    let fork = db.user().fork_code_session(&s.id, 0).unwrap();
    assert_eq!(fork.helpers.as_deref(), Some(r#"["three"]"#));

    let patch: CodeSessionMetaPatch = serde_json::from_str(r#"{"helpers":null}"#).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    assert_eq!(db.user().load_code_session(&s.id).unwrap().helpers, None);
}

#[test]
fn code_session_helper_config_is_patched_apart_and_follows_a_fork() {
    let db = test_db();
    let dir = TempDir::new("helper-config");
    let s = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    // Unset: Settings → Code → Helpers.
    assert_eq!(s.helper_config, None);

    let config = r#"{"3d":{"backend":null}}"#;
    let patch: CodeSessionMetaPatch =
        serde_json::from_value(serde_json::json!({ "helperConfig": config })).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    let row = db.user().load_code_session(&s.id).unwrap();
    assert_eq!(row.helper_config.as_deref(), Some(config));
    // The helper list is left alone.
    assert_eq!(row.helpers, None);

    let fork = db.user().fork_code_session(&s.id, 0).unwrap();
    assert_eq!(fork.helper_config.as_deref(), Some(config));

    let patch: CodeSessionMetaPatch = serde_json::from_str(r#"{"helperConfig":null}"#).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    assert_eq!(
        db.user().load_code_session(&s.id).unwrap().helper_config,
        None
    );
}

#[test]
fn code_session_mcp_servers_is_patched_apart_and_follows_a_fork() {
    let db = test_db();
    let dir = TempDir::new("mcp-servers");
    let s = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    // Unset: Settings → MCP servers Code defaults.
    assert_eq!(s.mcp_servers, None);

    let servers = r#"["mcp-github","mcp-blender"]"#;
    let patch: CodeSessionMetaPatch =
        serde_json::from_value(serde_json::json!({ "mcpServers": servers })).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    let row = db.user().load_code_session(&s.id).unwrap();
    assert_eq!(row.mcp_servers.as_deref(), Some(servers));
    // Helpers and helper_config are left alone.
    assert_eq!(row.helpers, None);
    assert_eq!(row.helper_config, None);

    let fork = db.user().fork_code_session(&s.id, 0).unwrap();
    assert_eq!(fork.mcp_servers.as_deref(), Some(servers));

    let patch: CodeSessionMetaPatch = serde_json::from_str(r#"{"mcpServers":null}"#).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    assert_eq!(
        db.user().load_code_session(&s.id).unwrap().mcp_servers,
        None
    );
}

#[test]
fn code_session_outside_folder_is_patched_apart_and_follows_a_fork() {
    let db = test_db();
    let dir = TempDir::new("outside-folder");
    let s = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    // Unset: Settings → Code decides.
    assert_eq!(s.outside_folder, None);

    let patch: CodeSessionMetaPatch =
        serde_json::from_value(serde_json::json!({ "outsideFolder": true })).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    let row = db.user().load_code_session(&s.id).unwrap();
    assert_eq!(row.outside_folder, Some(true));
    assert_eq!(row.mcp_servers, None);

    let fork = db.user().fork_code_session(&s.id, 0).unwrap();
    assert_eq!(fork.outside_folder, Some(true));

    // A patch that names something else leaves it alone.
    let patch: CodeSessionMetaPatch =
        serde_json::from_value(serde_json::json!({ "title": "x" })).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    assert_eq!(
        db.user().load_code_session(&s.id).unwrap().outside_folder,
        Some(true)
    );

    let patch: CodeSessionMetaPatch = serde_json::from_str(r#"{"outsideFolder":null}"#).unwrap();
    db.user().update_code_session_meta(&s.id, &patch).unwrap();
    assert_eq!(
        db.user().load_code_session(&s.id).unwrap().outside_folder,
        None
    );
}

#[test]
fn fork_thread_drops_the_usage_count() {
    let thread = serde_json::json!({
        "version": 1,
        "savedAt": 1,
        "messages": [{"role":"user"},{"role":"assistant"}],
        "usage": { "promptTokens": 10, "completionTokens": 5, "calls": 1 }
    })
    .to_string();
    let fork: serde_json::Value =
        serde_json::from_str(&code_sessions::fork_thread(&thread, 2).unwrap()).unwrap();
    assert!(fork.get("usage").is_none());
}

#[test]
fn code_session_fork_cuts_messages_and_sidecars_at_the_fork_point() {
    let db = test_db();
    let dir = TempDir::new("fork");
    let src = db
        .user()
        .create_code_session(dir.path(), Some("B"), Some("low"))
        .unwrap();
    db.user()
        .save_code_session(&src.id, &snapshot(4), Some("Refactor"))
        .unwrap();

    for at in [0usize, 2, 4] {
        let fork = db.user().fork_code_session(&src.id, at).unwrap();
        assert_ne!(fork.id, src.id);
        assert_eq!(fork.title, "Refactor (fork)");
        assert_eq!(fork.root, src.root);
        assert_eq!(fork.backend.as_deref(), Some("B"));
        assert_eq!(fork.reasoning_effort.as_deref(), Some("low"));
        assert_eq!(fork.forked_from.as_deref(), Some(src.id.as_str()));
        assert_eq!(fork.forked_at, Some(at as i64));

        let snap: serde_json::Value = serde_json::from_str(&fork.thread).unwrap();
        assert_eq!(snap["version"], 1);
        assert_eq!(
            snap["savedAt"], 42,
            "fields fork does not know pass through"
        );
        let msgs = snap["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), at);
        if at > 0 {
            assert_eq!(msgs[at - 1]["content"], format!("m{}", at - 1));
        }
        let expected: Vec<usize> = (0..at).collect();
        for field in SIDECARS {
            assert_eq!(sidecar_keys(&snap, field), expected, "{field} at {at}");
        }
    }

    // The source is untouched, and a fork survives its source's deletion.
    assert_eq!(
        db.user().load_code_session(&src.id).unwrap().thread,
        snapshot(4)
    );
    let fork = db.user().fork_code_session(&src.id, 1).unwrap();
    db.user().delete_code_session(&src.id).unwrap();
    assert!(db.user().load_code_session(&fork.id).is_ok());
}

#[test]
fn code_session_forks_are_read_only_in_place_or_writable_in_a_worktree() {
    let db = test_db();
    let dir = TempDir::new("fork-kinds");
    let wt = TempDir::new("fork-kinds-wt");
    let src = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    assert!(!src.read_only);
    assert_eq!(src.worktree, None);

    let ro = db.user().fork_code_session(&src.id, 0).unwrap();
    assert!(ro.read_only);
    assert_eq!(ro.root, src.root);
    assert_eq!(ro.worktree, None);

    let w = db
        .user()
        .fork_code_session_into(&src.id, 0, Some((wt.path(), wt.path())))
        .unwrap();
    assert!(!w.read_only);
    assert_eq!(w.root, wt.path());
    assert_eq!(w.worktree.as_deref(), Some(wt.path()));
    assert_eq!(db.user().load_code_session(&w.id).unwrap(), w);

    let list = db.user().list_code_sessions().unwrap();
    let row = |id: &str| list.iter().find(|s| s.id == id).unwrap().clone();
    assert!(row(&ro.id).read_only);
    assert_eq!(row(&w.id).worktree.as_deref(), Some(wt.path()));
}

#[test]
fn a_new_code_session_can_start_in_a_worktree() {
    let db = test_db();
    let wt = TempDir::new("new-in-wt");
    let location = crate::db::types::CodeLocation {
        wsl_distro: None,
        root: wt.path().to_string(),
    };
    let row = db
        .user()
        .create_code_session_in(&location, Some(wt.path()), None, None)
        .unwrap();
    assert!(!row.read_only);
    assert_eq!(row.forked_from, None);
    assert_eq!(row.worktree.as_deref(), Some(wt.path()));
    assert_eq!(db.user().load_code_session(&row.id).unwrap(), row);
}

#[test]
fn code_session_fork_rejects_a_point_past_the_end_and_a_missing_source() {
    let db = test_db();
    let dir = TempDir::new("fork-end");
    let src = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    db.user()
        .save_code_session(&src.id, &snapshot(2), None)
        .unwrap();
    assert!(db.user().fork_code_session(&src.id, 3).is_err());
    assert!(db.user().fork_code_session("missing", 0).is_err());
    assert_eq!(db.user().list_code_sessions().unwrap().len(), 1);
}

#[test]
fn code_session_fork_of_an_unnamed_session_has_no_leading_space() {
    let db = test_db();
    let dir = TempDir::new("fork-title");
    let src = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    assert_eq!(
        db.user().fork_code_session(&src.id, 0).unwrap().title,
        "(fork)"
    );
}

#[test]
fn fork_thread_drops_sidecars_past_the_cut_even_when_sparse() {
    // Sidecars exist for only some indices, including ones past the cut and
    // a stray non-numeric key; only numeric keys below the cut survive, and
    // a null or absent map comes back as an empty one.
    let thread = serde_json::json!({
        "version": 1,
        "savedAt": 1,
        "messages": [{"role":"user"},{"role":"assistant"},{"role":"user"},{"role":"assistant"}],
        "messageSteps": { "1": [], "3": [], "junk": [] },
        "messageStats": { "3": {} },
        "messageStops": null
    })
    .to_string();
    let out: serde_json::Value =
        serde_json::from_str(&code_sessions::fork_thread(&thread, 2).unwrap()).unwrap();
    assert_eq!(sidecar_keys(&out, "messageSteps"), vec![1]);
    for field in &SIDECARS[1..] {
        assert_eq!(sidecar_keys(&out, field), Vec::<usize>::new(), "{field}");
    }
}

#[test]
fn fork_thread_keeps_the_compaction_only_while_it_covers_a_prefix() {
    let thread = |compaction: serde_json::Value| {
        serde_json::json!({
            "version": 1,
            "savedAt": 1,
            "messages": [{"role":"user"},{"role":"assistant"},{"role":"user"},{"role":"assistant"}],
            "compaction": compaction
        })
        .to_string()
    };
    let fork = |thread: &str, at: usize| -> serde_json::Value {
        serde_json::from_str(&code_sessions::fork_thread(thread, at).unwrap()).unwrap()
    };
    let cut = serde_json::json!({ "at": 2, "summary": "s", "summarizedAt": 1 });
    let compacted = thread(cut.clone());
    // After the cut, and exactly at it: the summary still covers a prefix.
    assert_eq!(fork(&compacted, 4)["compaction"], cut);
    assert_eq!(fork(&compacted, 2)["compaction"], cut);
    // Inside the summarised span: it would describe messages the fork lacks.
    assert!(fork(&compacted, 1).get("compaction").is_none());
    // None, null or malformed: nothing to keep.
    assert!(fork(&thread(serde_json::Value::Null), 4)
        .get("compaction")
        .is_none());
    assert!(fork(&thread(serde_json::json!({ "at": "2" })), 4)
        .get("compaction")
        .is_none());
}

#[test]
fn fork_thread_rejects_another_version_and_malformed_threads() {
    for bad in [
        r#"{"version":2,"messages":[]}"#,
        r#"{"messages":[]}"#,
        r#"{"version":1}"#,
        r#"{"version":1,"messages":{}}"#,
        "[]",
        "not json",
    ] {
        assert!(
            code_sessions::fork_thread(bad, 0).is_err(),
            "accepted {bad}"
        );
    }
}

// --- Code sessions: what the agent was told, and a new folder ---------------

#[test]
fn code_session_remembers_what_its_agent_was_told() {
    let db = test_db();
    let dir = TempDir::new("seen");
    let s = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    assert_eq!(s.notices_seen_at, None);
    assert_eq!(s.agent_branch, None);

    db.user()
        .set_code_session_seen(&s.id, Some(1234), Some("main"))
        .unwrap();
    let row = db.user().load_code_session(&s.id).unwrap();
    assert_eq!(row.notices_seen_at, Some(1234));
    assert_eq!(row.agent_branch.as_deref(), Some("main"));

    // Absent leaves a column alone; '' is "told there is no branch".
    db.user()
        .set_code_session_seen(&s.id, None, Some(""))
        .unwrap();
    let row = db.user().load_code_session(&s.id).unwrap();
    assert_eq!(row.notices_seen_at, Some(1234));
    assert_eq!(row.agent_branch.as_deref(), Some(""));

    // A fork starts afresh.
    let fork = db.user().fork_code_session(&s.id, 0).unwrap();
    assert_eq!(fork.notices_seen_at, None);
    assert_eq!(fork.agent_branch, None);
}

#[test]
fn code_session_seen_marks_fall_back_to_the_last_saved_turn() {
    let db = test_db();
    let dir = TempDir::new("marks");
    let s = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    let mark = |db: &InstanceDb| db.user().code_session_seen_marks().unwrap()[0].seen;
    assert_eq!(mark(&db), s.updated_at);
    db.user()
        .set_code_session_seen(&s.id, Some(7), None)
        .unwrap();
    assert_eq!(mark(&db), 7);
}

fn wsl(distro: &str, root: &str) -> crate::db::types::CodeLocation {
    crate::db::types::CodeLocation {
        wsl_distro: Some(distro.to_string()),
        root: root.to_string(),
    }
}

#[test]
fn a_wsl_session_keeps_its_distro_and_linux_root() {
    let db = test_db();
    // Already canonical (inside the distro): stored as given, never stat'd here.
    let s = db
        .user()
        .create_code_session_at(&wsl("Ubuntu", "/home/tim/proj"), None, None)
        .unwrap();
    assert_eq!(s.wsl_distro.as_deref(), Some("Ubuntu"));
    assert_eq!(s.root, "/home/tim/proj");
    assert_eq!(db.user().load_code_session(&s.id).unwrap(), s);
    let listed = db.user().list_code_sessions().unwrap();
    assert_eq!(listed[0].wsl_distro.as_deref(), Some("Ubuntu"));

    // A fork stays in the distro.
    let f = db.user().fork_code_session(&s.id, 0).unwrap();
    assert_eq!(f.wsl_distro.as_deref(), Some("Ubuntu"));
    assert_eq!(f.root, s.root);

    // Only a Linux path.
    assert!(db
        .user()
        .create_code_session_at(&wsl("Ubuntu", "C:\\x"), None, None)
        .is_err());
}

#[test]
fn a_wsl_worktree_session_moved_keeps_its_worktree_only_inside_it() {
    let db = test_db();
    let s = db
        .user()
        .create_code_session_at(&wsl("Ubuntu", "/home/tim/proj"), None, None)
        .unwrap();
    let w = db
        .user()
        .fork_code_session_into(&s.id, 0, Some(("/home/tim/proj-fix", "/home/tim/proj-fix")))
        .unwrap();
    let moved = db
        .user()
        .set_code_session_location(&w.id, &wsl("Ubuntu", "/home/tim/proj-fix/sub"))
        .unwrap();
    assert_eq!(moved.worktree.as_deref(), Some("/home/tim/proj-fix"));
    // A sibling that only shares a prefix is not inside it.
    let moved = db
        .user()
        .set_code_session_location(&w.id, &wsl("Ubuntu", "/home/tim/proj-fixed"))
        .unwrap();
    assert_eq!(moved.worktree, None);

    // The same path in another distro is another folder.
    let w = db
        .user()
        .fork_code_session_into(&s.id, 0, Some(("/home/tim/proj-fix", "/home/tim/proj-fix")))
        .unwrap();
    let moved = db
        .user()
        .set_code_session_location(&w.id, &wsl("Debian", "/home/tim/proj-fix"))
        .unwrap();
    assert_eq!(moved.wsl_distro.as_deref(), Some("Debian"));
    assert_eq!(moved.worktree, None);
}

#[test]
fn code_session_root_can_be_pointed_at_another_folder() {
    let db = test_db();
    let gone = TempDir::new("root-gone");
    let next = TempDir::new("root-next");
    let s = db
        .user()
        .create_code_session(gone.path(), None, None)
        .unwrap();
    let w = db
        .user()
        .fork_code_session_into(&s.id, 0, Some((gone.path(), gone.path())))
        .unwrap();

    let moved = db.user().set_code_session_root(&s.id, next.path()).unwrap();
    assert_eq!(moved.root, stored(next.path()));
    assert_eq!(moved.updated_at, s.updated_at);
    assert_eq!(db.user().load_code_session(&s.id).unwrap(), moved);

    // A worktree session moved out of its worktree forgets it.
    let moved = db.user().set_code_session_root(&w.id, next.path()).unwrap();
    assert_eq!(moved.worktree, None);

    // Only an existing folder, and only an existing session.
    let missing = format!("{}/nope", next.path());
    assert!(db.user().set_code_session_root(&s.id, &missing).is_err());
    let file = format!("{}/f.txt", next.path());
    std::fs::write(&file, "x").unwrap();
    assert!(db.user().set_code_session_root(&s.id, &file).is_err());
    assert!(db
        .user()
        .set_code_session_root("missing", next.path())
        .is_err());
}

#[test]
fn an_older_code_sessions_table_gains_the_seen_columns_and_the_notice_table() {
    let conn = Connection::open_in_memory().unwrap();
    // As phase 1 left it: no read_only, worktree, or seen columns.
    conn.execute_batch(
        "CREATE TABLE code_sessions (
            id TEXT PRIMARY KEY, title TEXT NOT NULL, root TEXT NOT NULL,
            backend TEXT, reasoning_effort TEXT, thread TEXT NOT NULL,
            forked_from TEXT, forked_at INTEGER,
            created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
        );
        INSERT INTO code_sessions VALUES ('old', 't', '/r', NULL, NULL, '{}', NULL, NULL, 1, 5);",
    )
    .unwrap();
    let db = InstanceDb {
        conn: Arc::new(Mutex::new(conn)),
    };
    db.migrate().unwrap();
    // Twice: the migration is idempotent.
    db.migrate().unwrap();
    let row = db.user().load_code_session("old").unwrap();
    assert_eq!(row.notices_seen_at, None);
    assert_eq!(row.agent_branch, None);
    assert_eq!(row.wsl_distro, None);
    assert_eq!(db.user().code_session_seen_marks().unwrap()[0].seen, 5);
    db.user()
        .insert_code_notice("/r", "other", "T", &["/r/a".to_string()], 9)
        .unwrap();
    let stored = db.user().code_notices().unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].files, vec!["/r/a".to_string()]);
    db.user().delete_code_notices(&[stored[0].id]).unwrap();
    assert!(db.user().code_notices().unwrap().is_empty());
}

fn message(role: &str, content: &str) -> MessageInput {
    MessageInput {
        role: role.into(),
        content: content.into(),
        tool_calls: None,
        tool_call_id: None,
        steps: None,
    }
}

fn contents(db: &InstanceDb, id: &str) -> Vec<String> {
    db.user()
        .get_conversation(id)
        .unwrap()
        .messages
        .into_iter()
        .map(|m| m.content)
        .collect()
}

#[test]
fn replace_messages_swaps_the_whole_list_in_order() {
    let db = test_db();
    db.user().create_conversation("c1", "Chat").unwrap();
    db.user().create_conversation("c2", "Other").unwrap();
    db.user()
        .save_message("c1", "user", "old", None, None, None)
        .unwrap();
    db.user()
        .save_message("c2", "user", "untouched", None, None, None)
        .unwrap();

    let mut tool = message("tool", "result");
    tool.tool_call_id = Some("call-1".into());
    tool.steps = Some("[1]".into());
    db.user()
        .replace_messages("c1", &[message("user", "new"), tool])
        .unwrap();

    let conv = db.user().get_conversation("c1").unwrap();
    assert_eq!(conv.messages.len(), 2);
    assert_eq!(conv.messages[0].content, "new");
    assert_eq!(conv.messages[0].sort_order, 1);
    assert_eq!(conv.messages[1].role, "tool");
    assert_eq!(conv.messages[1].tool_call_id.as_deref(), Some("call-1"));
    assert_eq!(conv.messages[1].steps.as_deref(), Some("[1]"));
    assert_eq!(conv.messages[1].sort_order, 2);
    assert_eq!(contents(&db, "c2"), ["untouched"]);
}

#[test]
fn replace_messages_moves_the_memory_watermark_to_the_new_numbers() {
    let db = test_db();
    db.user().create_conversation("c1", "Chat").unwrap();
    for text in ["q1", "a1", "q2", "a2", "q3", "a3"] {
        db.user()
            .save_message("c1", "user", text, None, None, None)
            .unwrap();
    }
    let input = |text: &str| message("user", text);

    // Fully extracted: compacted to three messages, still fully extracted,
    // and the next message (sort_order 4) is read.
    db.user().set_memory_extracted_to("c1", 6).unwrap();
    db.user()
        .replace_messages("c1", &[input("summary"), input("q3"), input("a3")])
        .unwrap();
    assert_eq!(
        db.user()
            .get_memory_cursor("c1")
            .unwrap()
            .memory_extracted_to,
        3
    );
    db.user()
        .save_message("c1", "user", "q4", None, None, None)
        .unwrap();
    assert_eq!(
        db.user().get_conversation("c1").unwrap().messages[3].sort_order,
        4
    );

    // Partly extracted: every kept message is offered again.
    db.user()
        .replace_messages("c1", &[input("summary"), input("q4")])
        .unwrap();
    assert_eq!(
        db.user()
            .get_memory_cursor("c1")
            .unwrap()
            .memory_extracted_to,
        -1
    );
}

#[test]
fn truncate_messages_keeps_the_first_n_and_lowers_the_memory_watermark() {
    let db = test_db();
    db.user().create_conversation("c1", "Chat").unwrap();
    db.user().create_conversation("c2", "Other").unwrap();
    for text in ["q1", "a1", "q2", "a2"] {
        db.user()
            .save_message("c1", "user", text, None, None, None)
            .unwrap();
    }
    db.user()
        .save_message("c2", "user", "untouched", None, None, None)
        .unwrap();
    db.user().set_memory_extracted_to("c1", 4).unwrap();

    db.user().truncate_messages("c1", 2).unwrap();
    assert_eq!(contents(&db, "c1"), ["q1", "a1"]);
    assert_eq!(contents(&db, "c2"), ["untouched"]);
    assert_eq!(
        db.user()
            .get_memory_cursor("c1")
            .unwrap()
            .memory_extracted_to,
        2
    );

    // The next message takes sort_order 3: above the watermark, so memory
    // still reads it.
    db.user()
        .save_message("c1", "user", "q2 again", None, None, None)
        .unwrap();
    let conv = db.user().get_conversation("c1").unwrap();
    assert_eq!(conv.messages[2].sort_order, 3);

    // A watermark already below the cut stays where it is.
    db.user().truncate_messages("c1", 3).unwrap();
    assert_eq!(
        db.user()
            .get_memory_cursor("c1")
            .unwrap()
            .memory_extracted_to,
        2
    );

    db.user().truncate_messages("c1", 0).unwrap();
    assert!(contents(&db, "c1").is_empty());
    assert_eq!(
        db.user()
            .get_memory_cursor("c1")
            .unwrap()
            .memory_extracted_to,
        0
    );

    db.user().replace_messages("c1", &[]).unwrap();
    assert!(contents(&db, "c1").is_empty());
}

#[test]
fn a_failed_insert_leaves_the_old_messages() {
    let db = test_db();
    db.user().create_conversation("c1", "Chat").unwrap();
    db.user()
        .save_message("c1", "user", "first", None, None, None)
        .unwrap();
    db.user()
        .save_message("c1", "assistant", "second", None, None, None)
        .unwrap();
    db.conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TEMP TRIGGER refuse_boom BEFORE INSERT ON messages
             WHEN NEW.content = 'boom' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();

    let err = db
        .user()
        .replace_messages(
            "c1",
            &[message("user", "fine"), message("assistant", "boom")],
        )
        .unwrap_err();
    assert!(err.contains("Insert failed"), "{err}");
    assert_eq!(contents(&db, "c1"), ["first", "second"]);
}

#[test]
fn update_last_message_steps_touches_only_the_newest_message_of_that_conversation() {
    let db = test_db();
    db.user().create_conversation("c1", "Chat").unwrap();
    db.user().create_conversation("c2", "Other").unwrap();
    db.user()
        .save_message("c1", "user", "q", None, None, None)
        .unwrap();
    db.user()
        .save_message("c1", "assistant", "a", None, None, None)
        .unwrap();
    db.user()
        .save_message("c2", "assistant", "other", None, None, None)
        .unwrap();

    db.user()
        .update_last_message_steps("c1", Some(r#"[{"kind":"image"}]"#))
        .unwrap();
    let steps = |id: &str| -> Vec<Option<String>> {
        db.user()
            .get_conversation(id)
            .unwrap()
            .messages
            .into_iter()
            .map(|m| m.steps)
            .collect()
    };
    assert_eq!(steps("c1"), [None, Some(r#"[{"kind":"image"}]"#.into())]);
    assert_eq!(steps("c2"), [None]);

    db.user().update_last_message_steps("c1", None).unwrap();
    assert_eq!(steps("c1"), [None, None]);
    // A conversation with no messages is not an error.
    db.user().create_conversation("c3", "Empty").unwrap();
    db.user()
        .update_last_message_steps("c3", Some("[]"))
        .unwrap();
}

fn memory(db: &InstanceDb, content: &str, axis: usize) -> String {
    db.user()
        .insert_memory(
            content,
            "fact",
            &axis_vector(axis),
            MODEL,
            None,
            "extracted",
            1_000,
        )
        .unwrap()
}

fn memory_contents(db: &InstanceDb) -> Vec<String> {
    let mut all: Vec<String> = db
        .user()
        .list_memories(0, 100, None)
        .unwrap()
        .into_iter()
        .map(|m| m.content)
        .collect();
    all.sort();
    all
}

#[test]
fn merge_memories_keeps_one_with_the_new_text_and_deletes_the_rest() {
    let db = test_db();
    let a = memory(&db, "likes tea", 0);
    let b = memory(&db, "drinks tea", 1);
    let c = memory(&db, "tea person", 2);
    memory(&db, "unrelated", 4);

    db.user()
        .merge_memories(&a, &[b, c], "Drinks tea daily", &axis_vector(3), MODEL)
        .unwrap();
    assert_eq!(memory_contents(&db), ["Drinks tea daily", "unrelated"]);
    // Re-embedded with the merged text's vector.
    let hits = db
        .user()
        .search_memories(&axis_vector(3), MODEL, 10, 0.5, 2_000)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.id, a);
}

#[test]
fn merge_memories_refuses_to_delete_the_one_it_keeps() {
    let db = test_db();
    let a = memory(&db, "likes tea", 0);
    let b = memory(&db, "drinks tea", 1);
    let err = db
        .user()
        .merge_memories(&a, &[b, a.clone()], "merged", &axis_vector(3), MODEL)
        .unwrap_err();
    assert!(err.contains("can't also be deleted"), "{err}");
    assert_eq!(memory_contents(&db), ["drinks tea", "likes tea"]);
}

#[test]
fn merge_memories_into_a_missing_memory_deletes_nothing() {
    let db = test_db();
    let b = memory(&db, "drinks tea", 1);
    let err = db
        .user()
        .merge_memories("mem-gone", &[b], "merged", &axis_vector(3), MODEL)
        .unwrap_err();
    assert!(err.contains("no longer exists"), "{err}");
    assert_eq!(memory_contents(&db), ["drinks tea"]);
}

#[test]
fn a_failed_delete_rolls_the_whole_merge_back() {
    let db = test_db();
    let a = memory(&db, "likes tea", 0);
    let b = memory(&db, "drinks tea", 1);
    let c = memory(&db, "tea person", 2);
    db.conn
        .lock()
        .unwrap()
        .execute(
            &format!(
                "CREATE TEMP TRIGGER refuse_delete BEFORE DELETE ON memories
                 WHEN OLD.id = '{c}' BEGIN SELECT RAISE(ABORT, 'refused'); END;"
            ),
            [],
        )
        .unwrap();

    let err = db
        .user()
        .merge_memories(&a, &[b, c], "merged", &axis_vector(3), MODEL)
        .unwrap_err();
    assert!(err.contains("Memory delete failed"), "{err}");
    assert_eq!(
        memory_contents(&db),
        ["drinks tea", "likes tea", "tea person"]
    );
}

fn card_ids(db: &InstanceDb) -> Vec<String> {
    db.user()
        .list_home_cards()
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect()
}

#[test]
fn home_cards_are_added_at_the_end_and_reordered() {
    let db = test_db();
    for id in ["a", "b", "c"] {
        db.user()
            .create_home_card(id, "jobs", None, "normal", "{}")
            .unwrap();
    }
    assert_eq!(card_ids(&db), ["a", "b", "c"]);

    db.user()
        .reorder_home_cards(&["c".into(), "a".into(), "b".into()])
        .unwrap();
    assert_eq!(card_ids(&db), ["c", "a", "b"]);

    // A card left out keeps its place after the listed ones.
    db.user().reorder_home_cards(&["b".into()]).unwrap();
    assert_eq!(card_ids(&db), ["b", "c", "a"]);

    db.user().delete_home_card("c").unwrap();
    assert_eq!(card_ids(&db), ["b", "a"]);
    let d = db
        .user()
        .create_home_card("d", "jobs", None, "wide", "{}")
        .unwrap();
    assert_eq!(d.size, "wide");
    assert_eq!(card_ids(&db), ["b", "a", "d"]);
}

#[test]
fn home_card_update_changes_only_the_fields_given() {
    let db = test_db();
    db.user()
        .create_home_card("a", "jobs", None, "normal", "{\"x\":1}")
        .unwrap();
    db.user()
        .update_home_card("a", Some("wide"), None, None)
        .unwrap();
    db.user()
        .update_home_card("a", None, None, Some(true))
        .unwrap();
    let card = &db.user().list_home_cards().unwrap()[0];
    assert_eq!(card.size, "wide");
    assert_eq!(card.config, "{\"x\":1}");
    assert!(card.notify);
    db.user()
        .update_home_card("a", None, Some("{}"), Some(false))
        .unwrap();
    let card = &db.user().list_home_cards().unwrap()[0];
    assert_eq!(card.size, "wide");
    assert_eq!(card.config, "{}");
    assert!(!card.notify);
}

#[test]
fn deleting_a_job_clears_its_home_card_job_id() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("Carded")).unwrap();
    db.user()
        .create_home_card("a", "pinned_job", Some(job), "normal", "{}")
        .unwrap();
    assert_eq!(db.user().list_home_cards().unwrap()[0].job_id, Some(job));
    db.user().delete_job(job).unwrap();
    let cards = db.user().list_home_cards().unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].job_id, None);
}

#[test]
fn recent_runs_are_newest_first_across_jobs() {
    let db = test_db();
    let a = db.user().create_job(&sample_job_input("A")).unwrap();
    let b = db.user().create_job(&sample_job_input("B")).unwrap();
    {
        let conn = db.conn.lock().unwrap();
        // (job, queued, started, finished): ordered by the latest of the three.
        for (job, q, s, f) in [
            (a, 10, Some(20), Some(100)),
            (b, 30, Some(40), None),
            (a, 50, None, None),
            (b, 5, Some(6), Some(7)),
        ] {
            conn.execute(
                "INSERT INTO job_runs (job_id, status, trigger, queued_at, started_at, finished_at)
                 VALUES (?1, 'succeeded', 'manual', ?2, ?3, ?4)",
                params![job, q, s, f],
            )
            .unwrap();
        }
    }
    let runs = db.user().list_recent_runs(3).unwrap();
    let keys: Vec<(String, i64)> = runs
        .iter()
        .map(|r| (r.job_name.clone(), r.queued_at))
        .collect();
    assert_eq!(keys, [("A".into(), 10), ("A".into(), 50), ("B".into(), 30)]);
    assert_eq!(runs[0].job_type, "research");
}

#[test]
fn a_run_result_is_stored_and_read_back() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("Carded")).unwrap();
    let run = db
        .user()
        .create_job_run(job, "manual", &["p".into()])
        .unwrap();
    assert_eq!(db.user().get_job_run(run).unwrap().result_json, None);

    db.user().set_run_result(run, r#"{"items":[]}"#).unwrap();
    assert_eq!(
        db.user().get_job_run(run).unwrap().result_json.as_deref(),
        Some(r#"{"items":[]}"#)
    );
    assert_eq!(
        db.user().list_job_runs(job).unwrap()[0]
            .result_json
            .as_deref(),
        Some(r#"{"items":[]}"#)
    );
}

#[test]
fn a_fetched_card_keeps_its_result_and_when_it_was_fetched() {
    let db = test_db();
    db.user()
        .create_home_card("w", "weather", None, "normal", "{}")
        .unwrap();
    assert_eq!(db.user().list_home_cards().unwrap()[0].last_result, None);
    db.user()
        .set_home_card_result("w", r#"{"now":{}}"#, 1234)
        .unwrap();
    let card = &db.user().list_home_cards().unwrap()[0];
    assert_eq!(card.last_result.as_deref(), Some(r#"{"now":{}}"#));
    assert_eq!(card.updated_at, Some(1234));
}

#[test]
fn peer_lists_round_trip_and_replace() {
    let db = test_db();
    assert_eq!(db.get_peer_lists("p").unwrap(), None);
    let sessions = serde_json::json!([{ "id": "s", "title": "T", "root": "/r", "updatedAt": 1 }]);
    let chats = serde_json::json!([{ "id": "c", "title": "C", "updatedAt": 2 }]);
    db.save_peer_lists("p", &sessions, &chats, 10).unwrap();
    let got = db.get_peer_lists("p").unwrap().unwrap();
    assert_eq!(
        (got.sessions, got.chats, got.updated_at),
        (sessions, chats.clone(), 10)
    );
    db.save_peer_lists("p", &serde_json::json!([]), &chats, 20)
        .unwrap();
    let got = db.get_peer_lists("p").unwrap().unwrap();
    assert_eq!((got.sessions, got.updated_at), (serde_json::json!([]), 20));
}

#[test]
fn peer_lists_refuse_what_is_not_a_short_array() {
    let db = test_db();
    let empty = serde_json::json!([]);
    assert!(db
        .save_peer_lists("p", &serde_json::json!({}), &empty, 1)
        .is_err());
    let many = serde_json::Value::Array(vec![serde_json::json!(1); 2_001]);
    assert!(db.save_peer_lists("p", &many, &empty, 1).is_err());
    let big = serde_json::json!(["x".repeat(1024 * 1024)]);
    assert!(db.save_peer_lists("p", &big, &empty, 1).is_err());
    assert_eq!(db.get_peer_lists("p").unwrap(), None);
}

#[test]
fn peer_lists_of_removed_peers_go() {
    let db = test_db();
    let empty = serde_json::json!([]);
    db.save_peer_lists("keep", &empty, &empty, 1).unwrap();
    db.save_peer_lists("gone", &empty, &empty, 1).unwrap();
    db.retain_peer_lists(&["keep".to_string()]).unwrap();
    assert!(db.get_peer_lists("keep").unwrap().is_some());
    assert_eq!(db.get_peer_lists("gone").unwrap(), None);
}

fn email_request(job_id: i64, message_id: &str, thread_id: &str) -> NewEmailRequest {
    NewEmailRequest {
        job_id,
        message_id: message_id.into(),
        thread_id: thread_id.into(),
        references: vec!["older@mail.example".into()],
        subject: "ask haruspex: e-bikes".into(),
        state: "waiting_sent".into(),
        reason: None,
        auth: Some(crate::db::types::AuthResults::ABSENT),
        run_id: Some(7),
    }
}

fn set_email_request_times(db: &InstanceDb, id: i64, at: i64) {
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE email_requests SET first_seen_at = ?2, updated_at = ?2 WHERE id = ?1",
            params![id, at],
        )
        .unwrap();
}

#[test]
fn an_email_request_is_recorded_once() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("Email")).unwrap();
    assert!(db
        .user()
        .email_request_insert(&email_request(job, "a@x.example", "a@x.example"))
        .unwrap());
    assert!(!db
        .user()
        .email_request_insert(&email_request(job, "a@x.example", "a@x.example"))
        .unwrap());
    let row = db
        .user()
        .email_request_get(job, "a@x.example")
        .unwrap()
        .unwrap();
    assert_eq!(row.references, vec!["older@mail.example"]);
    assert_eq!(row.auth, Some(crate::db::types::AuthResults::ABSENT));
    assert_eq!(row.state, "waiting_sent");
    assert_eq!(row.run_id, Some(7));
    assert!(db
        .user()
        .email_request_get(job, "b@x.example")
        .unwrap()
        .is_none());
    // A state or reason outside the list is refused.
    let mut bad = email_request(job, "c@x.example", "c@x.example");
    bad.state = "done".into();
    assert!(db.user().email_request_insert(&bad).is_err());
}

#[test]
fn an_email_request_patch_leaves_omitted_fields_and_clears_reason() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("Email")).unwrap();
    let mut new = email_request(job, "a@x.example", "a@x.example");
    new.state = "ignored".into();
    new.reason = Some("no_sent_copy".into());
    db.user().email_request_insert(&new).unwrap();
    let id = db
        .user()
        .email_request_get(job, "a@x.example")
        .unwrap()
        .unwrap()
        .id;

    db.user()
        .email_request_update(
            id,
            &EmailRequestPatch {
                question: Some("Which e-bike?".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let row = db
        .user()
        .email_request_get(job, "a@x.example")
        .unwrap()
        .unwrap();
    assert_eq!(row.question.as_deref(), Some("Which e-bike?"));
    assert_eq!(row.state, "ignored");
    assert_eq!(row.reason.as_deref(), Some("no_sent_copy"));

    db.user()
        .email_request_update(
            id,
            &EmailRequestPatch {
                state: Some("researching".into()),
                reason: Some(String::new()),
                claimed_at: Some(1000),
                attempts: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    let row = db
        .user()
        .email_request_get(job, "a@x.example")
        .unwrap()
        .unwrap();
    assert_eq!(row.state, "researching");
    assert_eq!(row.reason, None);
    assert_eq!(row.claimed_at, Some(1000));
    assert_eq!(row.attempts, 1);
    assert_eq!(row.question.as_deref(), Some("Which e-bike?"));

    let bad = EmailRequestPatch {
        reply_kind: Some("other".into()),
        ..Default::default()
    };
    assert!(db.user().email_request_update(id, &bad).is_err());
}

#[test]
fn email_requests_list_open_and_thread_in_order() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("Email")).unwrap();
    for (n, (mid, state)) in [
        ("root@x.example", "answered"),
        ("follow@x.example", "sending"),
        ("other@x.example", "ignored"),
        ("late@x.example", "waiting_sent"),
    ]
    .iter()
    .enumerate()
    {
        let thread = if *mid == "follow@x.example" {
            "root@x.example"
        } else {
            mid
        };
        let mut new = email_request(job, mid, thread);
        new.state = state.to_string();
        db.user().email_request_insert(&new).unwrap();
        let id = db.user().email_request_get(job, mid).unwrap().unwrap().id;
        set_email_request_times(&db, id, 1000 + n as i64);
    }
    let ids = |rows: Vec<EmailRequestRow>| -> Vec<String> {
        rows.into_iter().map(|r| r.message_id).collect()
    };
    assert_eq!(
        ids(db.user().email_requests_list(job, 3).unwrap()),
        vec!["late@x.example", "other@x.example", "follow@x.example"]
    );
    assert_eq!(
        ids(db.user().email_requests_open(job).unwrap()),
        vec!["follow@x.example", "late@x.example"]
    );
    assert_eq!(
        ids(db
            .user()
            .email_requests_thread(job, "root@x.example")
            .unwrap()),
        vec!["root@x.example", "follow@x.example"]
    );
}

#[test]
fn email_requests_count_by_claim_time_and_reply_ids_cross_jobs() {
    let db = test_db();
    let a = db.user().create_job(&sample_job_input("A")).unwrap();
    let b = db.user().create_job(&sample_job_input("B")).unwrap();
    for (mid, claimed) in [
        ("one@x.example", Some(500)),
        ("two@x.example", Some(1500)),
        ("three@x.example", None),
    ] {
        db.user()
            .email_request_insert(&email_request(a, mid, mid))
            .unwrap();
        let id = db.user().email_request_get(a, mid).unwrap().unwrap().id;
        db.user()
            .email_request_update(
                id,
                &EmailRequestPatch {
                    claimed_at: claimed,
                    reply_message_id: Some(format!("reply-{mid}")),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    assert_eq!(db.user().email_requests_count_since(a, 1000).unwrap(), 1);
    assert_eq!(db.user().email_requests_count_since(a, 0).unwrap(), 2);
    assert_eq!(db.user().email_requests_count_since(b, 0).unwrap(), 0);
    // One another computer took is not this computer's claim.
    let two = db
        .user()
        .email_request_get(a, "two@x.example")
        .unwrap()
        .unwrap()
        .id;
    db.user()
        .email_request_update(
            two,
            &EmailRequestPatch {
                state: Some("ignored".into()),
                reason: Some("claimed_elsewhere".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(db.user().email_requests_count_since(a, 0).unwrap(), 1);
    let hit = db
        .user()
        .email_request_by_reply_id("reply-two@x.example")
        .unwrap()
        .unwrap();
    assert_eq!(hit.job_id, a);
    assert!(db
        .user()
        .email_request_by_reply_id("nope")
        .unwrap()
        .is_none());
}

#[test]
fn deleting_the_job_deletes_its_email_requests() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("Email")).unwrap();
    db.user()
        .email_request_insert(&email_request(job, "a@x.example", "a@x.example"))
        .unwrap();
    db.user().delete_job(job).unwrap();
    assert!(db.user().email_requests_list(job, 10).unwrap().is_empty());
}

#[test]
fn pruning_email_requests_keeps_open_and_young_rows() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("Email")).unwrap();
    let day = 24 * 60 * 60 * 1000_i64;
    let now = 1_000 * day;
    for (mid, state, age_days) in [
        ("ignored-old@x.example", "ignored", 31),
        ("ignored-young@x.example", "ignored", 20),
        ("answered-mid@x.example", "answered", 100),
        ("answered-old@x.example", "answered", 181),
        ("failed-old@x.example", "failed", 200),
        ("open-old@x.example", "researching", 400),
        ("waiting-old@x.example", "waiting_sent", 400),
    ] {
        let mut new = email_request(job, mid, mid);
        new.state = state.into();
        db.user().email_request_insert(&new).unwrap();
        let id = db.user().email_request_get(job, mid).unwrap().unwrap().id;
        set_email_request_times(&db, id, now - age_days * day);
    }
    assert_eq!(db.user().email_requests_prune_at(job, now).unwrap(), 3);
    let mut left: Vec<String> = db
        .user()
        .email_requests_list(job, 50)
        .unwrap()
        .into_iter()
        .map(|r| r.message_id)
        .collect();
    left.sort();
    assert_eq!(
        left,
        vec![
            "answered-mid@x.example",
            "ignored-young@x.example",
            "open-old@x.example",
            "waiting-old@x.example"
        ]
    );
    // Nothing under 7 days old goes, whatever its state.
    let other = db.user().create_job(&sample_job_input("Other")).unwrap();
    let mut new = email_request(other, "fresh@x.example", "fresh@x.example");
    new.state = "ignored".into();
    db.user().email_request_insert(&new).unwrap();
    assert_eq!(db.user().email_requests_prune(other).unwrap(), 0);
}

#[test]
fn a_code_session_keeps_its_step_images_through_forks_until_both_go() {
    let db = test_db();
    let dir = TempDir::new("step-images");
    let s = db
        .user()
        .create_code_session(dir.path(), None, None)
        .unwrap();
    let sheet = "f".repeat(64);
    db.user()
        .insert_image(&img(&sheet, "haruspex-generated:sheet", 10))
        .unwrap();
    db.user().link_code_session_image(&s.id, &sheet).unwrap();
    db.user().link_code_session_image(&s.id, &sheet).unwrap();
    assert!(db.user().unreferenced_image_hashes().unwrap().is_empty());

    let fork = db.user().fork_code_session(&s.id, 0).unwrap();
    db.user().delete_code_session(&s.id).unwrap();
    assert!(
        db.user().unreferenced_image_hashes().unwrap().is_empty(),
        "the fork shows the same steps, so it keeps the sheet"
    );

    db.user().delete_code_session(&fork.id).unwrap();
    assert_eq!(db.user().unreferenced_image_hashes().unwrap(), vec![sheet]);
}

fn github_request(job_id: i64, comment_id: i64, state: &str) -> NewGitHubRequest {
    NewGitHubRequest {
        job_id,
        repo: "octo/widgets".into(),
        issue_number: 12,
        comment_id,
        comment_url: format!("https://github.com/octo/widgets/issues/12#issuecomment-{comment_id}"),
        verb: "investigate".into(),
        notes: "look at the parser".into(),
        state: state.into(),
        reason: None,
        run_id: Some(3),
    }
}

fn set_github_request_times(db: &InstanceDb, id: i64, at: i64) {
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE github_requests SET created_at = ?2, updated_at = ?2 WHERE id = ?1",
            params![id, at],
        )
        .unwrap();
}

#[test]
fn a_github_request_is_recorded_once_per_comment() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("GitHub")).unwrap();
    let id = db
        .user()
        .github_request_insert(&github_request(job, 101, "queued"))
        .unwrap()
        .unwrap();
    assert_eq!(
        db.user()
            .github_request_insert(&github_request(job, 101, "queued"))
            .unwrap(),
        None
    );
    let row = db.user().github_request_get(id).unwrap().unwrap();
    assert_eq!(row.repo, "octo/widgets");
    assert_eq!(row.comment_id, 101);
    assert_eq!(row.state, "queued");
    assert_eq!(row.attempts, 0);
    assert_eq!(row.state_at, row.created_at);
    assert_eq!(
        db.user()
            .github_request_by_comment(job, 101)
            .unwrap()
            .unwrap()
            .id,
        id
    );
    assert!(db
        .user()
        .github_request_by_comment(job, 102)
        .unwrap()
        .is_none());

    // Another job may record the same comment.
    let other = db.user().create_job(&sample_job_input("Other")).unwrap();
    assert!(db
        .user()
        .github_request_insert(&github_request(other, 101, "queued"))
        .unwrap()
        .is_some());
}

#[test]
fn a_github_request_with_a_bad_state_or_reason_is_refused() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("GitHub")).unwrap();
    assert!(db
        .user()
        .github_request_insert(&github_request(job, 1, "answered"))
        .is_err());
    let mut bad = github_request(job, 2, "ignored");
    bad.reason = Some("no_sent_copy".into());
    assert!(db.user().github_request_insert(&bad).is_err());

    let id = db
        .user()
        .github_request_insert(&github_request(job, 3, "queued"))
        .unwrap()
        .unwrap();
    let state = GitHubRequestPatch {
        state: Some("done".into()),
        ..Default::default()
    };
    assert!(db.user().github_request_update(id, &state).is_err());
    let reason = GitHubRequestPatch {
        reason: Some("nope".into()),
        ..Default::default()
    };
    assert!(db.user().github_request_update(id, &reason).is_err());
}

#[test]
fn a_github_request_patch_keeps_omitted_fields_clears_empty_text_and_stamps_state_at() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("GitHub")).unwrap();
    let id = db
        .user()
        .github_request_insert(&github_request(job, 1, "queued"))
        .unwrap()
        .unwrap();
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE github_requests SET state_at = 5 WHERE id = ?1",
            params![id],
        )
        .unwrap();

    db.user()
        .github_request_update(
            id,
            &GitHubRequestPatch {
                state: Some("claiming".into()),
                claim_nonce: Some("n-1".into()),
                worktree: Some("/tmp/wt".into()),
                reason: Some("post_failed".into()),
                attempts: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    let row = db.user().github_request_get(id).unwrap().unwrap();
    assert_eq!(row.state, "claiming");
    assert!(row.state_at > 5);
    assert_eq!(row.claim_nonce.as_deref(), Some("n-1"));
    assert_eq!(row.worktree.as_deref(), Some("/tmp/wt"));
    assert_eq!(row.reason.as_deref(), Some("post_failed"));
    assert_eq!(row.notes, "look at the parser");

    // The same state again leaves state_at alone.
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE github_requests SET state_at = 5 WHERE id = ?1",
            params![id],
        )
        .unwrap();
    db.user()
        .github_request_update(
            id,
            &GitHubRequestPatch {
                state: Some("claiming".into()),
                claim_nonce: Some(String::new()),
                worktree: Some(String::new()),
                reason: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
    let row = db.user().github_request_get(id).unwrap().unwrap();
    assert_eq!(row.state_at, 5);
    assert_eq!(row.claim_nonce, None);
    assert_eq!(row.worktree, None);
    assert_eq!(row.reason, None);
    assert_eq!(row.attempts, 1);
}

#[test]
fn github_requests_count_queued_rows_and_skip_ignored_ones() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("GitHub")).unwrap();
    let old = db
        .user()
        .github_request_insert(&github_request(job, 1, "posted"))
        .unwrap()
        .unwrap();
    set_github_request_times(&db, old, 1_000);
    db.user()
        .github_request_insert(&github_request(job, 2, "queued"))
        .unwrap();
    db.user()
        .github_request_insert(&github_request(job, 3, "failed"))
        .unwrap();
    let mut ignored = github_request(job, 4, "ignored");
    ignored.reason = Some("claimed_elsewhere".into());
    db.user().github_request_insert(&ignored).unwrap();
    assert_eq!(
        db.user().github_requests_count_since(job, 2_000).unwrap(),
        2
    );
    assert_eq!(db.user().github_requests_count_since(job, 0).unwrap(), 3);
}

#[test]
fn a_github_request_keeps_its_issue_active_until_it_finishes() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("GitHub")).unwrap();
    assert!(!db
        .user()
        .github_requests_active_for_issue(job, "octo/widgets", 12)
        .unwrap());
    let id = db
        .user()
        .github_request_insert(&github_request(job, 1, "queued"))
        .unwrap()
        .unwrap();
    assert!(db
        .user()
        .github_requests_active_for_issue(job, "octo/widgets", 12)
        .unwrap());
    assert!(!db
        .user()
        .github_requests_active_for_issue(job, "octo/widgets", 13)
        .unwrap());
    assert_eq!(db.user().github_requests_open(job).unwrap().len(), 1);
    db.user()
        .github_request_update(
            id,
            &GitHubRequestPatch {
                state: Some("posted".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!db
        .user()
        .github_requests_active_for_issue(job, "octo/widgets", 12)
        .unwrap());
    assert!(db.user().github_requests_open(job).unwrap().is_empty());
    assert_eq!(
        db.user()
            .github_requests_issue(job, "octo/widgets", 12)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn github_requests_prune_returns_what_it_deleted_outside_the_table() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("GitHub")).unwrap();
    let day = 24 * 60 * 60 * 1000_i64;
    let now = 400 * day;
    let add = |comment: i64, state: &str, age_days: i64, chained: Option<i64>, wt: Option<&str>| {
        let mut new = github_request(job, comment, state);
        if state == "ignored" {
            new.reason = Some("not_owner".into());
        }
        let id = db.user().github_request_insert(&new).unwrap().unwrap();
        db.user()
            .github_request_update(
                id,
                &GitHubRequestPatch {
                    chained_job_id: chained,
                    worktree: wt.map(String::from),
                    ..Default::default()
                },
            )
            .unwrap();
        set_github_request_times(&db, id, now - age_days * day);
        id
    };
    add(1, "ignored", 31, None, None); // pruned
    let young_ignored = add(2, "ignored", 6, None, None);
    add(3, "failed", 181, Some(77), Some("/wt/a")); // pruned
    add(4, "pr_opened", 200, Some(78), None); // pruned
    let recent_failed = add(5, "failed", 100, Some(79), Some("/wt/b"));
    let open = add(6, "fixing", 300, Some(80), Some("/wt/c"));

    let pruned = db.user().github_requests_prune_at(job, now).unwrap();
    assert_eq!(
        pruned,
        GitHubRequestPruned {
            chained_job_ids: vec![77, 78],
            worktrees: vec!["/wt/a".into()],
        }
    );
    let left: Vec<i64> = db
        .user()
        .github_requests_list(job, 100)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(left.len(), 3);
    for id in [young_ignored, recent_failed, open] {
        assert!(left.contains(&id));
    }
}

#[test]
fn a_github_request_cursor_round_trips_and_goes_with_its_job() {
    let db = test_db();
    let job = db.user().create_job(&sample_job_input("GitHub")).unwrap();
    assert_eq!(
        db.user()
            .github_request_cursor_get(job, "octo/widgets")
            .unwrap(),
        None
    );
    db.user()
        .github_request_cursor_set(job, "octo/widgets", 10)
        .unwrap();
    db.user()
        .github_request_cursor_set(job, "octo/widgets", 20)
        .unwrap();
    db.user()
        .github_request_cursor_set(job, "octo/other", 5)
        .unwrap();
    assert_eq!(
        db.user()
            .github_request_cursor_get(job, "octo/widgets")
            .unwrap(),
        Some(20)
    );
    db.user()
        .github_request_insert(&github_request(job, 1, "queued"))
        .unwrap();
    db.user().delete_job(job).unwrap();
    assert_eq!(
        db.user()
            .github_request_cursor_get(job, "octo/widgets")
            .unwrap(),
        None
    );
    assert_eq!(
        db.user()
            .github_request_cursor_get(job, "octo/other")
            .unwrap(),
        None
    );
    assert!(db.user().github_requests_list(job, 10).unwrap().is_empty());
}

// ── deploy_targets ──────────────────────────────────────────────────────

#[test]
fn a_repository_has_one_deploy_target_in_each_place() {
    let db = UserDb::open_in_memory();
    let target = |id: &str, distro: Option<&str>, app: &str| crate::db::DeployTarget {
        id: id.into(),
        repo_dir: "/home/tim/game/.git".into(),
        wsl_distro: distro.map(str::to_string),
        server_id: "mcp-1".into(),
        app: app.into(),
        template: "static".into(),
        git_url: format!("http://localhost:8080/git/{app}.git"),
        preview_url: Some("http://p".into()),
        live_url: None,
        branch: "main".into(),
        created_at: "2026-12-29T00:00:00Z".into(),
        toolchest_id: distro.map(|_| "srv-1".to_string()),
    };
    let (host, wsl) = (
        target("a", None, "game"),
        target("b", Some("Ubuntu"), "game"),
    );
    db.put_deploy_target(&host).unwrap();
    db.put_deploy_target(&wsl).unwrap();
    let get = |distro| db.deploy_target("/home/tim/game/.git", distro).unwrap();
    assert_eq!((get(None), get(Some("Ubuntu"))), (Some(host), Some(wsl)));
    assert_eq!(get(Some("Debian")), None);

    // Another app for the same repository replaces the first.
    let other = target("c", None, "other");
    db.put_deploy_target(&other).unwrap();
    assert_eq!(get(None), Some(other));
    db.delete_deploy_target("b").unwrap();
    let left: Vec<String> = db
        .deploy_targets()
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(left, ["c"]);
}

/// Schema 11 had targets, whose server had no id of its own, and users
/// nobody had let deploy.
#[test]
fn a_version_11_database_keeps_its_targets_and_lets_no_one_new_deploy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("haruspex.db");
    let snapshot = include_str!("schema/v11.sql");
    let conn = rusqlite::Connection::open(&path).unwrap();
    for table in ["deploy_targets", "users"] {
        let start = format!("table {table}: ");
        let sql = snapshot.lines().find_map(|l| l.strip_prefix(&start));
        conn.execute_batch(sql.unwrap()).unwrap();
    }
    conn.execute_batch(
        "INSERT INTO deploy_targets
             (id, repo_dir, server_id, app, template, git_url, created_at)
         VALUES ('t', '/p/.git', 'mcp-1', 'game', 'static', 'http://h/git/game.git', 'then');
         INSERT INTO users (id, name, password_hash, created_at, password_changed_at)
         VALUES ('u', 'bob', 'h', 1, 1);
         PRAGMA user_version = 11;",
    )
    .unwrap();
    drop(conn);

    let db = InstanceDb::open(&path).unwrap();
    let target = db.user().deploy_target("/p/.git", None).unwrap().unwrap();
    assert_eq!((target.app.as_str(), target.toolchest_id), ("game", None));
    assert!(!db.get_user("u").unwrap().unwrap().may_deploy);
    assert!(db.deploy_owners("srv-1").unwrap().is_empty());
}

// ── code_session_prs ────────────────────────────────────────────────────

fn pr_row(session_id: &str, number: u64) -> CodeSessionPr {
    use crate::db::types::{Mergeable, PrRef, PrSnapshot, PrState, PrVia};
    let snapshot = PrSnapshot {
        pr: PrRef {
            repo: "tmac1973/haruspex".into(),
            number,
        },
        node_id: "PR_x".into(),
        url: format!("https://github.com/tmac1973/haruspex/pull/{number}"),
        title: "A change".into(),
        state: PrState::Open,
        head_branch: "feature".into(),
        head_sha: "abc".into(),
        base_branch: "main".into(),
        mergeable: Mergeable::Clean,
        checks: vec![],
        comments: vec![],
        auto_merge_enabled: false,
        is_merge_queue: false,
        merge_queue_base: false,
        author: "tmac1973".into(),
        fetched_at: "2026-11-28T00:00:00Z".into(),
    };
    CodeSessionPr::new(
        session_id,
        snapshot,
        PrVia::Mcp,
        Some("server-1".into()),
        "tmac1973".into(),
        true,
        "2026-11-28T00:00:00Z".into(),
    )
}

fn pr_session(db: &InstanceDb) -> String {
    db.user()
        .create_code_session(std::env::temp_dir().to_str().unwrap(), None, None)
        .unwrap()
        .id
}

#[test]
fn code_session_pr_round_trips() {
    let db = test_db();
    let id = pr_session(&db);
    assert_eq!(db.user().code_session_pr(&id).unwrap(), None);
    let row = pr_row(&id, 7);
    db.user().put_code_session_pr(&row).unwrap();
    let back = db.user().code_session_pr(&id).unwrap().unwrap();
    assert_eq!(back, row);
    assert_eq!(back.via, crate::db::types::PrVia::Mcp);
    assert!(back.is_open());
}

#[test]
fn code_session_pr_one_per_session() {
    let db = test_db();
    let id = pr_session(&db);
    db.user().put_code_session_pr(&pr_row(&id, 7)).unwrap();
    db.user().put_code_session_pr(&pr_row(&id, 8)).unwrap();
    assert_eq!(db.user().code_session_pr(&id).unwrap().unwrap().number, 8);
    let count: i64 = db
        .conn()
        .query_row("SELECT COUNT(*) FROM code_session_prs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn code_session_pr_unlinks_and_cascades() {
    let db = test_db();
    let a = pr_session(&db);
    let b = pr_session(&db);
    db.user().put_code_session_pr(&pr_row(&a, 7)).unwrap();
    db.user().put_code_session_pr(&pr_row(&b, 8)).unwrap();
    db.user().delete_code_session_pr(&a).unwrap();
    assert_eq!(db.user().code_session_pr(&a).unwrap(), None);
    db.user().delete_code_session(&b).unwrap();
    assert_eq!(
        db.user().code_session_pr(&b).unwrap(),
        None,
        "deleting the session drops its PR"
    );
}

#[test]
fn code_session_pr_survives_bad_json() {
    let db = test_db();
    let id = pr_session(&db);
    db.user().put_code_session_pr(&pr_row(&id, 7)).unwrap();
    db.conn()
        .execute(
            "UPDATE code_session_prs SET snapshot = 'nope', pending = '[' WHERE session_id = ?1",
            params![id],
        )
        .unwrap();
    let row = db.user().code_session_pr(&id).unwrap().unwrap();
    assert_eq!(row.snapshot, None);
    assert!(row.pending.is_empty());
    assert!(row.is_open(), "an unread PR counts as open");
}

#[test]
fn open_code_session_prs_skips_merged_and_closed() {
    use crate::db::types::PrState;
    let db = test_db();
    let open = pr_session(&db);
    let unread = pr_session(&db);
    let merged = pr_session(&db);
    db.user().put_code_session_pr(&pr_row(&open, 1)).unwrap();
    let mut row = pr_row(&unread, 2);
    row.snapshot = None;
    db.user().put_code_session_pr(&row).unwrap();
    let mut row = pr_row(&merged, 3);
    row.snapshot.as_mut().unwrap().state = PrState::Merged;
    db.user().put_code_session_pr(&row).unwrap();
    let mut numbers: Vec<u64> = db
        .user()
        .open_code_session_prs()
        .unwrap()
        .iter()
        .map(|r| r.number)
        .collect();
    numbers.sort();
    assert_eq!(numbers, [1, 2]);
}

#[test]
fn patch_code_session_pr_changes_only_what_it_names() {
    use crate::db::types::PrVia;
    let db = test_db();
    let id = pr_session(&db);
    let mut row = pr_row(&id, 7);
    row.next_poll_at = Some("2026-11-28T12:00:00Z".into());
    db.user().put_code_session_pr(&row).unwrap();

    let patch = CodeSessionPrPatch {
        via: Some(PrVia::Gh),
        auto_fix: Some(true),
        seen: Some(serde_json::json!({ "started": true })),
        quiet_since: Some(Some("2026-11-28T11:00:00Z".into())),
        next_poll_at: Some(None),
        ..Default::default()
    };
    let back = db
        .user()
        .patch_code_session_pr(&id, &patch)
        .unwrap()
        .unwrap();
    assert_eq!(back.via, PrVia::Gh);
    assert!(back.auto_fix && !back.auto_merge);
    assert_eq!(back.seen, serde_json::json!({ "started": true }));
    assert_eq!(back.quiet_since.as_deref(), Some("2026-11-28T11:00:00Z"));
    assert_eq!(back.next_poll_at, None, "Some(None) clears it");
    assert_eq!(back.snapshot, row.snapshot, "untouched");
    assert_eq!(back.pending, row.pending);

    let empty = db
        .user()
        .patch_code_session_pr(&id, &CodeSessionPrPatch::default())
        .unwrap()
        .unwrap();
    assert_eq!(empty, back, "an empty patch changes nothing");
    assert_eq!(
        db.user()
            .patch_code_session_pr("no-such-session", &patch)
            .unwrap(),
        None
    );
}

#[test]
fn api_key_references_list_remote_jobs_and_sessions() {
    let db = test_db();
    let dir = TempDir::new("keyrefs");
    let root = dir.path();

    let mut own_key = sample_job_input("Own key");
    own_key.model_remote_base_url = Some("http://box:3000".into());
    own_key.model_remote_api_key_id = Some("k1".into());
    let own_key_id = db.user().create_job(&own_key).unwrap();
    let mut follows = sample_job_input("Follows server");
    follows.model_remote_base_url = Some("http://box:3000".into());
    let follows_id = db.user().create_job(&follows).unwrap();
    db.user()
        .create_job(&sample_job_input("Settings model"))
        .unwrap();

    let session = db
        .user()
        .create_code_session(
            root,
            Some(r#"{"baseUrl":"http://rig:8080","apiKeyId":"k2"}"#),
            None,
        )
        .unwrap();
    db.user().create_code_session(root, None, None).unwrap();

    let refs = db.user().api_key_references().unwrap();
    assert_eq!(
        refs,
        vec![
            ApiKeyReference {
                kind: "job".into(),
                id: own_key_id.to_string(),
                name: "Own key".into(),
                base_url: "http://box:3000".into(),
                api_key_id: Some("k1".into()),
            },
            ApiKeyReference {
                kind: "job".into(),
                id: follows_id.to_string(),
                name: "Follows server".into(),
                base_url: "http://box:3000".into(),
                api_key_id: None,
            },
            ApiKeyReference {
                kind: "code_session".into(),
                id: session.id.clone(),
                name: session.title.clone(),
                base_url: "http://rig:8080".into(),
                api_key_id: Some("k2".into()),
            },
        ]
    );
}

#[test]
fn an_older_database_learns_the_chart_card_kind_and_keeps_its_cards() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys=ON;
         CREATE TABLE notebooks (
             id TEXT PRIMARY KEY, title TEXT NOT NULL, pinned INTEGER NOT NULL DEFAULT 0,
             created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
             deleted_at INTEGER NULL, links_checked_at INTEGER NULL
         );
         CREATE TABLE notebook_cards (
             id TEXT PRIMARY KEY,
             notebook_id TEXT NOT NULL REFERENCES notebooks(id) ON DELETE CASCADE,
             position REAL NOT NULL,
             kind TEXT NOT NULL CHECK (kind IN
                 ('text','table','checklist','python','attachment','image')),
             title TEXT NOT NULL DEFAULT '', body TEXT NOT NULL DEFAULT '',
             meta TEXT NOT NULL DEFAULT '{}', version INTEGER NOT NULL DEFAULT 1,
             source TEXT NOT NULL DEFAULT '{\"kind\":\"user\"}',
             created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, deleted_at INTEGER NULL
         );
         CREATE TABLE notebook_rows (
             id TEXT PRIMARY KEY,
             card_id TEXT NOT NULL REFERENCES notebook_cards(id) ON DELETE CASCADE,
             position REAL NOT NULL, cells TEXT NOT NULL
         );
         INSERT INTO notebooks (id, title, created_at, updated_at) VALUES ('n', 'N', 1, 1);
         INSERT INTO notebook_cards (id, notebook_id, position, kind, created_at, updated_at)
             VALUES ('t', 'n', 1, 'table', 1, 1);
         INSERT INTO notebook_rows (id, card_id, position, cells) VALUES ('r', 't', 1, '{}');",
    )
    .unwrap();
    let db = InstanceDb {
        conn: Arc::new(Mutex::new(conn)),
    };
    db.migrate().unwrap();
    db.migrate().unwrap();

    let chart = crate::db::notebooks::NewCard {
        kind: "chart".into(),
        title: String::new(),
        body: String::new(),
        meta: "{}".into(),
        rows: None,
    };
    db.user()
        .notebook_card_add("n", None, &chart, r#"{"kind":"user"}"#)
        .unwrap();
    let nb = db.user().notebook_get("n").unwrap();
    assert_eq!(nb.cards.len(), 2);
    assert_eq!(nb.cards[0].row_count, 1, "the table kept its row");

    let conn = db.conn.lock().unwrap();
    let fk: bool = conn
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert!(fk, "foreign keys are back on");
    conn.execute("DELETE FROM notebook_cards WHERE id = 't'", [])
        .unwrap();
    let rows: i64 = conn
        .query_row("SELECT count(*) FROM notebook_rows", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0, "deleting a card still deletes its rows");
}

#[test]
fn a_backups_own_run_is_settled_in_its_copy_and_left_alone_elsewhere() {
    let db = test_db();
    let job_id = job_with_steps(&db, "Back up", &["a"]);
    let own = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();
    db.user().mark_run_started(own, 100).unwrap();
    db.user().mark_run_step_started(own, 0, 100, "a").unwrap();
    let done = db
        .user()
        .create_job_run(job_id, "manual", &["a".to_string()])
        .unwrap();
    db.user()
        .mark_run_finished(done, "failed", 90, Some("no"))
        .unwrap();

    settle_copied_run(&db.user().conn(), own).unwrap();
    settle_copied_run(&db.user().conn(), done).unwrap();

    assert_eq!(db.user().recover_orphan_runs().unwrap(), 0);
    let run = db.user().get_job_run(own).unwrap();
    assert_eq!(run.status, "succeeded");
    assert!(run.result_json.unwrap().contains(COPIED_RUN_NOTE));
    assert_eq!(run.steps[0].status, "succeeded");
    assert_eq!(run.steps[0].output.as_deref(), Some(COPIED_RUN_NOTE));
    // A run that had already ended keeps what it said.
    let other = db.user().get_job_run(done).unwrap();
    assert_eq!(other.status, "failed");
    assert_eq!(other.error.as_deref(), Some("no"));
}

/// A session open in two places: the one that saves second, from the thread
/// as it was before the first one's turn, is refused.
#[test]
fn a_code_session_save_from_an_older_version_is_refused() {
    let db = test_db();
    let dir = TempDir::new("save-base");
    let user = db.user();
    let row = user.create_code_session(dir.path(), None, None).unwrap();
    let save = |n, base| {
        user.save_code_session_from(&row.id, &snapshot(n), None, base)
            .unwrap()
    };

    let first = save(2, Some(row.updated_at));
    assert!(first.saved);
    assert!(first.updated_at > row.updated_at, "also within one ms");

    let stale = save(1, Some(row.updated_at));
    assert!(!stale.saved);
    assert_eq!(stale.updated_at, first.updated_at);
    let kept = user.load_code_session(&row.id).unwrap();
    assert_eq!(kept.thread, snapshot(2));
    assert_eq!(kept.updated_at, first.updated_at);

    assert!(save(3, Some(first.updated_at)).saved);
    assert!(save(4, None).saved, "no version given: written as before");
    assert!(user
        .save_code_session_from("gone", "{}", None, Some(1))
        .is_err());
}

/// A session with two songs, the second made after message 1.
fn session_with_songs(db: &InstanceDb, dir: &TempDir) -> String {
    let user = db.user();
    let id = user.create_code_session(dir.path(), None, None).unwrap().id;
    for hash in ["song-one", "song-two"] {
        user.insert_audio(&AudioRow {
            hash: hash.into(),
            mime: "audio/mpeg".into(),
            bytes: 1,
            duration_ms: None,
            title: None,
            source: "generated".into(),
            created_at: 0,
            last_used_at: 0,
        })
        .unwrap();
        user.link_audio_to_code_session(&id, hash).unwrap();
    }
    let answer = |hash: &str| {
        let content = format!("![s](haruspex-audio://localhost/{hash})");
        serde_json::json!({ "role": "assistant", "content": content })
    };
    let thread = serde_json::json!({
        "version": 1,
        "messages": [answer("song-one"), answer("song-two")]
    });
    user.save_code_session(&id, &thread.to_string(), None)
        .unwrap();
    id
}

#[test]
fn a_fork_keeps_the_songs_it_shows_when_its_source_is_deleted() {
    let db = test_db();
    let dir = TempDir::new("fork-songs");
    let id = session_with_songs(&db, &dir);
    let user = db.user();
    let fork = user.fork_code_session(&id, 1).unwrap().id;
    user.delete_code_session(&id).unwrap();
    assert_eq!(user.unlinked_audio_before(i64::MAX).unwrap(), ["song-two"]);
    user.delete_code_session(&fork).unwrap();
    assert_eq!(user.unlinked_audio_before(i64::MAX).unwrap().len(), 2);
}

/// A fork made by a version that didn't copy the links.
#[test]
fn an_older_forks_songs_are_kept_when_its_source_is_deleted() {
    let db = test_db();
    let dir = TempDir::new("old-fork-songs");
    let id = session_with_songs(&db, &dir);
    let user = db.user();
    let fork = user.fork_code_session(&id, 2).unwrap().id;
    user.conn()
        .execute(
            "DELETE FROM code_session_audio WHERE code_session_id = ?1",
            params![fork],
        )
        .unwrap();
    user.delete_code_session(&id).unwrap();
    assert!(user.unlinked_audio_before(i64::MAX).unwrap().is_empty());
    user.delete_code_session(&fork).unwrap();
    assert_eq!(user.unlinked_audio_before(i64::MAX).unwrap().len(), 2);
}
