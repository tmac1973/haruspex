//! `notebook_refresh` in the Rust runner, held to what
//! `src/lib/agent/jobs/types/notebook-refresh/pipeline.ts` does: one turn
//! with the notebook and web tools, told the notebook as it is; changes
//! stamped with the job and the run, so a card's History can undo them; and
//! a result that names the cards the run changed.

mod common;

use serde_json::{json, Value};

use haruspex_core::db::{Database, NewCard};
use haruspex_core::jobs::pipelines::notebook_refresh::REFRESH_TOOLS;

use common::{harness_with, make_job, result_of, run_job, Harness, Reply};

async fn harness(script: Vec<Reply>) -> Harness {
    harness_with(
        script,
        Reply::Text("Nothing needed changing.".into()),
        0,
        |_| {},
    )
    .await
}

/// A notebook "Speakers" with a table; returns (notebook id, card id, first row id).
fn seed(db: &Database) -> (String, String, String) {
    let nb = db.notebook_create("Speakers", &[]).unwrap();
    let card = db
        .notebook_card_add(
            &nb.id,
            None,
            &NewCard {
                kind: "table".into(),
                title: "Shortlist".into(),
                body: String::new(),
                meta: json!({ "columns": [
                    { "id": "name", "name": "Name", "type": "text" },
                    { "id": "price", "name": "Price", "type": "currency" }
                ] })
                .to_string(),
                rows: Some(vec![
                    json!({ "name": "Kali LP-6", "price": 149 }).to_string(),
                    json!({ "name": "JBL 305", "price": 129 }).to_string(),
                ]),
            },
            r#"{"kind":"user"}"#,
        )
        .unwrap();
    let row = card.rows[0].id.clone();
    (nb.id, card.id, row)
}

fn refresh_job(db: &Database, notebook_id: &str) -> i64 {
    let config =
        json!({ "notebookId": notebook_id, "instruction": "Update the prices in Shortlist." });
    make_job(db, "notebook_refresh", None, Some(config), &[])
}

fn price(db: &Database, card: &str) -> Value {
    let rows = db.notebook_rows_get(card, 0, 1).unwrap();
    serde_json::from_str::<Value>(&rows[0].cells).unwrap()["price"].clone()
}

#[tokio::test]
async fn runs_one_turn_with_the_notebook_and_web_tools_and_records_what_changed() {
    // The script needs the ids, so it is pushed after the notebook is made.
    let h = harness(vec![]).await;
    let (nb, card, row) = seed(&h.db);
    h.llm.script.lock().unwrap().extend([
        Reply::ToolCall(
            "notebook_table_rows",
            json!({ "card": card, "update": format!("{row}: Price=99.50") }).to_string(),
        ),
        Reply::Text("Kali LP-6 is now $99.50.".into()),
    ]);
    let job_id = refresh_job(&h.db, &nb);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        h.llm.request_count(),
        2,
        "one turn: the tool round, then the answer"
    );

    // The model was offered the notebook and web tools and no others.
    let offered = h.llm.tool_names(0);
    for name in &offered {
        assert!(REFRESH_TOOLS.contains(&name.as_str()), "{name} is offered");
    }
    for name in [
        "notebook_read",
        "notebook_table_rows",
        "notebook_table_columns",
    ] {
        assert!(offered.iter().any(|n| n == name), "{name} is missing");
    }

    // It was told the notebook as it is, and how to use the tools.
    let prompt = h.llm.prompt(0);
    assert!(prompt.starts_with(&format!(
        "Notebook \"Speakers\" (id {nb}):\n\n[{card}] table \"Shortlist\" — 2 rows\nrow_id,Name:text,Price:currency\n{row},Kali LP-6,149\n"
    )));
    assert!(prompt.ends_with("\n\nInstruction: Update the prices in Shortlist."));
    let system = h.llm.system_prompt(0);
    assert!(system.contains("You keep one of the user's notebooks up to date"));
    assert!(system.contains("Notebooks: read a notebook (notebook_read) before changing it."));

    // The row changed, and nothing else did.
    assert_eq!(price(&h.db, &card), json!(99.5));
    assert_eq!(h.db.notebook_card_get(&card).unwrap().row_count, 2);

    // The result names the card; the step shows the same summary.
    let summary = "Kali LP-6 is now $99.50.\nChanged 1 card.";
    assert_eq!(
        result_of(&run),
        json!({ "notebookId": nb, "cards": [card], "summary": summary })
    );
    assert_eq!(run.steps.len(), 1);
    assert_eq!(run.steps[0].prompt_authored, "Refresh");
    assert_eq!(run.steps[0].status, "succeeded");
    assert_eq!(run.steps[0].output.as_deref(), Some(summary));
}

#[tokio::test]
async fn stamps_its_changes_with_the_run_so_history_can_undo_them() {
    let h = harness(vec![]).await;
    let (nb, card, row) = seed(&h.db);
    h.llm.script.lock().unwrap().extend([
        Reply::ToolCall(
            "notebook_table_rows",
            json!({ "card": card, "update": format!("{row}: Price=1") }).to_string(),
        ),
        Reply::Text("Done.".into()),
    ]);
    let job_id = refresh_job(&h.db, &nb);

    let run = run_job(&h, job_id).await;
    assert_eq!(run.status, "succeeded", "{:?}", run.error);

    // "From Jobs: <job>", with the run to open.
    let stamp = json!({
        "kind": "job",
        "ref": format!("{job_id}:{}", run.id),
        "label": "notebook_refresh"
    });
    let source: Value =
        serde_json::from_str(&h.db.notebook_card_get(&card).unwrap().source).unwrap();
    assert_eq!(source, stamp);

    // History holds the card as it was before the run, under the run's name.
    let history = h.db.notebook_card_history(&card).unwrap();
    let entry = history
        .iter()
        .find(|e| serde_json::from_str::<Value>(&e.source).unwrap() == stamp)
        .expect("a revision for the run");
    h.db.notebook_card_rollback(&card, entry.id, r#"{"kind":"user"}"#)
        .unwrap();
    assert_eq!(price(&h.db, &card), json!(149));
}

#[tokio::test]
async fn says_so_when_nothing_changed() {
    let h = harness(vec![]).await;
    let (nb, _, _) = seed(&h.db);
    let job_id = refresh_job(&h.db, &nb);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        result_of(&run),
        json!({ "notebookId": nb, "cards": [], "summary": "Nothing needed changing." })
    );
}

#[tokio::test]
async fn fails_when_its_notebook_is_gone_or_in_trash() {
    let h = harness(vec![]).await;
    let (nb, _, _) = seed(&h.db);
    h.db.notebook_set_deleted(&nb, true).unwrap();

    for notebook in [nb.as_str(), "no-such-notebook"] {
        let run = run_job(&h, refresh_job(&h.db, notebook)).await;
        assert_eq!(run.status, "failed");
        assert_eq!(
            run.error.as_deref(),
            Some("The notebook is in Trash or gone.")
        );
    }
    assert_eq!(
        h.llm.request_count(),
        0,
        "no model call for a notebook that is gone"
    );
}
