//! The notebook tools against a real database, and the formats they read and
//! write. The cases mirror `src/lib/agent/tools/notebook.test.ts`.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use super::table::*;
use super::*;
use crate::db::notebooks::NotebookRow;
use crate::events::EventBus;
use crate::secrets::SecretRedactor;
use crate::tools::{HeadlessInteractionDelegate, NoopScreenCaptureService};

fn ctx_for(db: &Arc<InstanceDb>, session: &str, profile: ToolModeProfile) -> ToolExecContext {
    ToolExecContext {
        descriptor: None,
        user_images: Vec::new(),
        user_audio: Vec::new(),
        skills: None,
        session_id: session.into(),
        turn_id: "t1".into(),
        profile,
        pty_session: None,
        deep_research: false,
        read_only: false,
        workdir: None,
        interaction: Arc::new(HeadlessInteractionDelegate),
        external: None,
        screen: Arc::new(NoopScreenCaptureService),
        db: Some(db.clone()),
        user_db: Some(db.user()),
        // A folder no test shares.
        user_paths: Some(crate::scope::UserPaths {
            root: std::env::temp_dir().join(format!(
                "haruspex-nb-user-{}",
                crate::hash_util::random_hex(6).unwrap()
            )),
        }),
        bus: EventBus::default(),
        redactor: SecretRedactor::new(),
        cancel: CancellationToken::new(),
    }
}

/// A Python sandbox that answers every run with `stdout`, and keeps the
/// scripts it was given.
struct FakePython {
    stdout: String,
    scripts: std::sync::Mutex<Vec<(String, String)>>,
}

impl FakePython {
    fn answering(stdout: &str) -> Arc<Self> {
        Arc::new(Self {
            stdout: stdout.into(),
            scripts: Default::default(),
        })
    }
}

#[async_trait::async_trait]
impl crate::tools::native::python::PythonSandboxRunner for FakePython {
    async fn run(
        &self,
        req: crate::tools::native::python::PythonExecutionRequest,
        _: &SecretRedactor,
        _: CancellationToken,
    ) -> Result<crate::tools::native::python::PythonExecutionResult, String> {
        self.scripts
            .lock()
            .unwrap()
            .push((req.session_id, req.code));
        Ok(crate::tools::native::python::PythonExecutionResult {
            ok: true,
            stdout: self.stdout.clone(),
            stderr: String::new(),
            exit_code: 0,
            created_files: Vec::new(),
            image_data_urls: vec!["data:image/png;base64,AAAA".into()],
        })
    }

    async fn reset_session(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// `notebook_add_card`, keeping files in the turn's user's folder.
fn add_tool() -> NotebookAddCardTool {
    NotebookAddCardTool::new(FakePython::answering(""))
}

/// `notebook_edit_card` with a Python sandbox that prints nothing.
fn edit_tool() -> NotebookEditCardTool {
    NotebookEditCardTool::new(FakePython::answering(""))
}

/// `notebook_search` with no embedder: keyword search only.
fn search_tool() -> NotebookSearchTool {
    NotebookSearchTool::new(Default::default())
}

fn chat(db: &Arc<InstanceDb>) -> ToolExecContext {
    ctx_for(db, "conv-1", ToolModeProfile::Chat)
}

fn card(kind: &str, meta: &str, rows: Vec<NotebookRow>) -> NotebookCard {
    NotebookCard {
        id: "c1".into(),
        notebook_id: "n1".into(),
        position: 1.0,
        kind: kind.into(),
        title: "Speakers".into(),
        body: String::new(),
        meta: meta.into(),
        version: 1,
        source: "{}".into(),
        created_at: 0,
        updated_at: 0,
        deleted_at: None,
        row_count: rows.len() as i64,
        rows,
    }
}

fn row(id: &str, cells: Value) -> NotebookRow {
    NotebookRow {
        id: id.into(),
        position: 1.0,
        cells: cells.to_string(),
    }
}

const META: &str = r#"{"columns":[{"id":"name","name":"Name","type":"text"},{"id":"price","name":"Price","type":"currency","currency":"USD"},{"id":"stock","name":"In stock","type":"checkbox"}]}"#;

fn cols() -> Vec<Column> {
    columns_of(META)
}

fn current() -> HashMap<String, Map<String, Value>> {
    let mut map = HashMap::new();
    for (id, cells) in [
        ("r1", json!({"name": "Kali LP-6", "price": 149})),
        ("r2", json!({"name": "JBL 305"})),
    ] {
        map.insert(id.to_string(), cells.as_object().cloned().unwrap());
    }
    map
}

fn cells_in(op: &RowOp) -> Value {
    match op {
        RowOp::Update { cells, .. } | RowOp::Add { cells, .. } => {
            serde_json::from_str(cells).unwrap()
        }
        _ => Value::Null,
    }
}

// ── The formats ──────────────────────────────────────────────────────────

#[test]
fn writes_rows_as_csv_with_row_ids_and_typed_headers() {
    let rows = vec![row(
        "r1",
        json!({"name": "Kali, LP-6", "price": 149.5, "stock": true}),
    )];
    let c = card("table", META, rows.clone());
    assert_eq!(
        rows_to_csv(&c, &rows),
        "row_id,Name:text,Price:currency,In stock:checkbox\nr1,\"Kali, LP-6\",149.5,true"
    );
}

#[test]
fn says_how_to_read_the_rest_of_a_long_text_card() {
    let mut long = card("text", "{}", Vec::new());
    long.body = "x".repeat(400);
    let out = card_outline(&long);
    assert!(out.contains("…100 more characters; notebook_read with card=\"c1\" for all"));
    let mut short = card("text", "{}", Vec::new());
    short.body = "Short.".into();
    assert_eq!(card_outline(&short), "[c1] text \"Speakers\"\nShort.");
}

#[test]
fn merges_updates_into_the_current_cells_typed_by_column() {
    let mut cur = current();
    let ops = parse_updates(
        &json!("r1: Price=$1,299.50; In stock=yes"),
        &cols(),
        &mut cur,
    )
    .unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(
        cells_in(&ops[0]),
        json!({"name": "Kali LP-6", "price": 1299.5, "stock": true})
    );
}

#[test]
fn names_the_real_columns_when_one_is_unknown() {
    let err = parse_updates(&json!("r1: Cost=5"), &cols(), &mut current()).unwrap_err();
    assert_eq!(
        err,
        "No column \"Cost\". Columns: Name, Price, In stock. Add one with notebook_table_columns."
    );
    let err = parse_updates(&json!("r9: Price=5"), &cols(), &mut current()).unwrap_err();
    assert_eq!(err, "No row r9 in this card.");
}

#[test]
fn keeps_semicolons_and_equals_inside_a_value_unless_a_column_name_follows() {
    let ops = parse_updates(
        &json!("r1: Name=cd /tmp; FOO=1 make -j4; Price=5"),
        &cols(),
        &mut current(),
    );
    // "FOO" could be a column the model meant: refuse rather than guess.
    assert!(ops.unwrap_err().contains("is no column"));
    let ops = parse_updates(
        &json!("r1: Name=a; b | x==y; Price=5"),
        &cols(),
        &mut current(),
    )
    .unwrap();
    assert_eq!(
        cells_in(&ops[0]),
        json!({"name": "a; b | x==y", "price": 5})
    );
}

#[test]
fn splits_rows_joined_on_one_line() {
    let ops = parse_updates(
        &json!("r1: Price=1; r2: Price=2; In stock=no"),
        &cols(),
        &mut current(),
    )
    .unwrap();
    assert_eq!(ops.len(), 2);
    assert_eq!(cells_in(&ops[0])["price"], json!(1));
    assert_eq!(
        cells_in(&ops[1]),
        json!({"name": "JBL 305", "price": 2, "stock": false})
    );
}

#[test]
fn refuses_an_unknown_column_after_a_semicolon_and_points_at_json() {
    let err =
        parse_updates(&json!("r1: Price=1; Colour=red"), &cols(), &mut current()).unwrap_err();
    assert!(err.contains("\"Colour\" after a \";\" is no column"));
    assert!(err.contains("pass update as JSON"));
}

#[test]
fn takes_updates_as_json() {
    let text = json!(r#"{"r1": {"Name": "a; b=c", "Price": 12}}"#);
    let object = json!({"r1": {"Name": "a; b=c", "Price": 12}});
    for update in [text, object] {
        let ops = parse_updates(&update, &cols(), &mut current()).unwrap();
        assert_eq!(cells_in(&ops[0]), json!({"name": "a; b=c", "price": 12}));
    }
}

#[test]
fn refuses_csv_rows_wider_than_the_header() {
    let parsed = parse_csv("City,Country\nParis, France,FR\nRome,IT,\n");
    let err = check_csv_widths(&parsed[0], &parsed[1..]).unwrap_err();
    assert_eq!(
        err,
        "The header has 2 columns, but row 1 has 3 fields. A value with a comma needs quotes: \"Paris, France\". Nothing was changed."
    );
}

#[test]
fn reads_checklist_items_with_done_marks() {
    let rows: Vec<Value> = checklist_rows("- [x] Book venue\n[ ] Send invites\n\nOrder cake")
        .iter()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect();
    assert_eq!(
        rows,
        vec![
            json!({"text": "Book venue", "done": true}),
            json!({"text": "Send invites", "done": false}),
            json!({"text": "Order cake", "done": false})
        ]
    );
}

#[test]
fn makes_a_typed_table_from_csv() {
    let (meta, rows) = table_from_csv(
        "Name,Price:currency,Link,Count,When\nKali,$149.00,https://a.example,3,2026-01-02\nJBL,\"$1,299\",www.b.example,4,2026-02-03",
    )
    .unwrap();
    let kinds: Vec<(String, String)> = columns_of(&meta)
        .into_iter()
        .map(|c| (c.id, c.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("name", "text"),
            ("price", "currency"),
            ("link", "url"),
            ("count", "number"),
            ("when", "date")
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()))
    );
    let second: Value = serde_json::from_str(&rows[1]).unwrap();
    assert_eq!(
        second,
        json!({"name": "JBL", "price": 1299, "link": "https://www.b.example", "count": 4, "when": "2026-02-03"})
    );
    assert_eq!(
        table_from_csv("").unwrap_err(),
        "The CSV needs a header row."
    );
}

/// The same lists are in the window's `columns.test.ts`.
#[test]
fn numbers_are_read_only_when_nothing_is_lost() {
    let number = Column::new("n", "N", "number");
    for kept in [
        "02134",
        "-007",
        "INV001",
        "SKU 12",
        "555 010 1234",
        "12345678901234567891",
        "1234,567",
        "0,123",
        ".",
        "%",
        "USD",
    ] {
        assert_eq!(parse_cell(&number, kept), json!(kept));
    }
    for (raw, n) in [
        ("0", 0.0),
        ("0.5", 0.5),
        (".5", 0.5),
        ("5.", 5.0),
        ("+5", 5.0),
        ("-1,234,567.89", -1234567.89),
        ("1 234 567", 1234567.0),
        ("1\u{202f}234", 1234.0),
        ("12%", 12.0),
        ("12 %", 12.0),
        ("1e-05", 0.00001),
        ("1.5E3", 1500.0),
        ("123456789012345", 123456789012345.0),
        ("0.30000000000000004", 0.30000000000000004),
        ("-$5", -5.0),
        ("$ -5", -5.0),
        ("5 €", 5.0),
        ("€1 234", 1234.0),
        ("usd 12", 12.0),
        ("EUR12.50", 12.5),
        ("USD $5", 5.0),
    ] {
        assert_eq!(parse_cell(&number, raw).as_f64(), Some(n), "{raw}");
    }
}

#[test]
fn a_guessed_column_type_changes_no_value() {
    let columns = |values: [&str; 2]| {
        let (meta, _) = table_from_csv(&format!("A\n{}\n{}", values[0], values[1])).unwrap();
        columns_of(&meta).remove(0)
    };
    for codes in [
        ["02134", "10001"],
        ["INV001", "INV002"],
        ["555 010", "555 011"],
        ["+15550101234", "+15550109876"],
        ["12E4", "7E2"],
        ["$5", "€7"],
    ] {
        assert_eq!(columns(codes).kind, "text", "{codes:?}");
    }
    assert_eq!(columns(["5", "7.5"]).kind, "number");
    for (prices, code) in [
        (["$5", "7"], "USD"),
        (["5 €", "7 €"], "EUR"),
        (["GBP 5", "£7"], "GBP"),
    ] {
        let column = columns(prices);
        assert_eq!(column.kind, "currency", "{prices:?}");
        assert_eq!(column.rest["currency"], json!(code));
    }
}

// ── The tools ────────────────────────────────────────────────────────────

async fn run(tool: &dyn NativeTool, args: Value, ctx: &ToolExecContext) -> ToolOutput {
    tool.execute(args, ctx).await
}

/// A notebook "Speakers" with a table card; returns (notebook id, card id, row ids).
async fn seeded(db: &Arc<InstanceDb>) -> (String, String, Vec<String>) {
    let nb = db
        .user()
        .notebook_create("Speakers", &["audio".to_string()])
        .unwrap();
    let out = run(
        &add_tool(),
        json!({"notebook": "speakers", "kind": "table", "title": "Shortlist",
               "csv": "Name,Price:currency,In stock:checkbox\nKali LP-6,149,yes\nJBL 305,129,no"}),
        &chat(db),
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    let card = db.user().notebook_get(&nb.id).unwrap().cards.remove(0);
    let rows = card.rows.iter().map(|r| r.id.clone()).collect();
    (nb.id, card.id, rows)
}

#[tokio::test]
async fn the_tools_work_on_the_turns_users_notebooks() {
    let instance = Arc::new(InstanceDb::open_in_memory());
    let ann = crate::db::UserDb::open_in_memory();
    let mut ctx = ctx_for(&instance, "c1", ToolModeProfile::Chat);
    ctx.user_db = Some(ann.clone());
    let made = run(&NotebookCreateTool, json!({"title": "Ann's notes"}), &ctx).await;
    assert!(!made.is_error, "{}", made.content);
    assert_eq!(ann.notebook_list(false).unwrap()[0].title, "Ann's notes");
    assert!(instance.user().notebook_list(false).unwrap().is_empty());

    ctx.user_db = None;
    let refused = run(&NotebookCreateTool, json!({"title": "Nobody's"}), &ctx).await;
    assert!(refused.is_error);
    assert_eq!(refused.content, "Notebooks are not available here.");
}

#[tokio::test]
async fn finds_a_notebook_by_id_or_exact_title() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let a = db.user().notebook_create("Trip", &[]).unwrap();
    assert_eq!(resolve_notebook(&db.user(), &a.id).unwrap().id, a.id);
    assert_eq!(resolve_notebook(&db.user(), " trip ").unwrap().id, a.id);
    let b = db.user().notebook_create("Trip", &[]).unwrap();
    let clash = resolve_notebook(&db.user(), "Trip").unwrap_err();
    assert!(clash.starts_with("Several notebooks are called \"Trip\": "));
    assert!(clash.contains(&a.id) && clash.contains(&b.id) && clash.ends_with(". Use an id."));
    let none = resolve_notebook(&db.user(), "Budget").unwrap_err();
    assert!(none.starts_with("No notebook \"Budget\". Notebooks: Trip ("));
    let empty = Arc::new(InstanceDb::open_in_memory());
    assert_eq!(
        resolve_notebook(&empty.user(), "Budget").unwrap_err(),
        "No notebook \"Budget\". Notebooks: none yet."
    );
}

#[tokio::test]
async fn adds_a_table_and_reads_it_back_as_csv() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let (nb, card, rows) = seeded(&db).await;
    let ctx = chat(&db);

    let list = run(&NotebookListTool, json!({}), &ctx).await.content;
    assert!(list.starts_with(&format!(
        "{nb} · Speakers · tags: audio · 1 cards · edited "
    )));
    assert_eq!(
        run(&NotebookListTool, json!({"tag": "none"}), &ctx)
            .await
            .content,
        "No notebooks tagged \"none\"."
    );

    let outline = run(&NotebookReadTool, json!({"notebook": nb}), &ctx)
        .await
        .content;
    assert!(outline.starts_with(&format!(
        "Notebook \"Speakers\" (id {nb}) · tags: audio · link: [Speakers](notebook:{nb})\n\n[{card}] table \"Shortlist\" — 2 rows\nrow_id,Name:text,Price:currency,In stock:checkbox\n{},Kali LP-6,149,true",
        rows[0]
    )));

    let page = run(
        &NotebookReadTool,
        json!({"notebook": nb, "card": card, "offset": 1, "limit": 1}),
        &ctx,
    )
    .await
    .content;
    assert!(page.ends_with(&format!("{},JBL 305,129,false\n2 rows.", rows[1])));
    let first = run(
        &NotebookReadTool,
        json!({"notebook": nb, "card": card, "limit": 1}),
        &ctx,
    )
    .await
    .content;
    assert!(first.ends_with("\nRows 1–1 of 2; next: offset=1."));

    let hits = run(&search_tool(), json!({"query": "Kali"}), &ctx)
        .await
        .content;
    assert!(hits.starts_with(&format!(
        "Speakers ({nb}) · card {card} \"Shortlist\", row {} · ",
        rows[0]
    )));
    assert!(!hits.contains("[["));
    assert_eq!(
        run(&search_tool(), json!({"query": "zebra"}), &ctx)
            .await
            .content,
        "No matches."
    );
}

#[tokio::test]
async fn changes_one_row_with_one_update() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let (_, card, rows) = seeded(&db).await;
    let out = run(
        &NotebookTableRowsTool,
        json!({"card": card, "update": format!("{}: Price=79.99; In stock=no", rows[0])}),
        &chat(&db),
    )
    .await;
    assert_eq!(
        out.content,
        format!("Card {card}: updated 1 rows; 2 rows now.")
    );
    let after = db.user().notebook_rows_get(&card, 0, 10).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&after[0].cells).unwrap(),
        json!({"name": "Kali LP-6", "price": 79.99, "in_stock": false})
    );
    // The other row is as it was.
    assert_eq!(
        serde_json::from_str::<Value>(&after[1].cells).unwrap()["price"],
        json!(129)
    );
}

#[tokio::test]
async fn adds_and_deletes_rows_and_refuses_unknown_columns() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let (_, card, rows) = seeded(&db).await;
    let ctx = chat(&db);
    let out = run(
        &NotebookTableRowsTool,
        json!({"card": card, "add_csv": "row_id,Name,Price\n,Adam T5V,199\n,Yamaha HS5,189",
               "delete": format!("{}, ", rows[1])}),
        &ctx,
    )
    .await;
    assert_eq!(
        out.content,
        format!("Card {card}: added 2, deleted 1 rows; 3 rows now.")
    );

    let unknown = run(
        &NotebookTableRowsTool,
        json!({"card": card, "add_csv": "Name,Colour\nKRK,yellow"}),
        &ctx,
    )
    .await;
    assert!(unknown.is_error);
    assert!(unknown
        .content
        .contains("No column \"Colour\". Columns: Name, Price, In stock."));

    // An unquoted comma adds nothing.
    let wide = run(
        &NotebookTableRowsTool,
        json!({"card": card, "add_csv": "Name,Price\nKRK, Rokit 5,150"}),
        &ctx,
    )
    .await;
    assert!(wide.is_error && wide.content.contains("Nothing was changed."));
    assert_eq!(db.user().notebook_card_get(&card).unwrap().row_count, 3);

    let nothing = run(&NotebookTableRowsTool, json!({"card": card}), &ctx).await;
    assert!(nothing
        .content
        .contains("Nothing to change: give add_csv, update or delete."));
}

#[tokio::test]
async fn refuses_rows_on_a_card_that_is_not_a_table() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let nb = db.user().notebook_create("Notes", &[]).unwrap();
    let ctx = chat(&db);
    run(
        &add_tool(),
        json!({"notebook": nb.id, "kind": "text", "text": "Hello"}),
        &ctx,
    )
    .await;
    let card = db.user().notebook_get(&nb.id).unwrap().cards.remove(0).id;
    let out = run(
        &NotebookTableRowsTool,
        json!({"card": card, "delete": "r1"}),
        &ctx,
    )
    .await;
    assert!(out.is_error);
    assert!(out
        .content
        .contains(&format!("Card {card} is a text card, not a table.")));
    let cols = run(
        &NotebookTableColumnsTool,
        json!({"card": card, "add": "X"}),
        &ctx,
    )
    .await;
    assert!(cols
        .content
        .contains(&format!("Card {card} is not a table.")));
}

#[test]
fn re_reads_once_on_a_clash_then_gives_up() {
    let db = InstanceDb::open_in_memory();
    let nb = db.user().notebook_create("N", &[]).unwrap();
    let new = NewCard {
        kind: "text".into(),
        title: String::new(),
        body: "a".into(),
        meta: "{}".into(),
        rows: None,
    };
    let card = db
        .user()
        .notebook_card_add(&nb.id, None, &new, "{}")
        .unwrap();
    let mut calls = 0;
    let saved = write_card(&db.user(), &card.id, |c| {
        calls += 1;
        if calls == 1 {
            return Err("conflict".into());
        }
        db.user()
            .notebook_card_update(&c.id, c.version, None, Some("b"), None, "{}")
    })
    .unwrap();
    assert_eq!((calls, saved.body.as_str()), (2, "b"));
    let err = write_card(&db.user(), &card.id, |_| Err("conflict".into())).unwrap_err();
    assert_eq!(
        err,
        "The card changed while you were editing; read it again."
    );
    db.user().notebook_card_set_deleted(&card.id, true).unwrap();
    let trashed = write_card(&db.user(), &card.id, |_| Err("unused".into())).unwrap_err();
    assert_eq!(trashed, format!("Card {} is in Trash.", card.id));
}

#[tokio::test]
async fn changes_columns_and_keeps_what_a_column_carries() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let (_, card, rows) = seeded(&db).await;
    let ctx = chat(&db);
    let out = run(
        &NotebookTableColumnsTool,
        json!({"card": card, "add": "Rating:number\nNotes", "rename": "Name=Model",
               "retype": "Price:number", "remove": "In stock"}),
        &ctx,
    )
    .await;
    assert_eq!(
        out.content,
        format!("Card {card} columns: Model:text, Price:number, Rating:number, Notes:text.")
    );
    // The removed column's values went with it; ids did not change.
    let cells: Value =
        serde_json::from_str(&db.user().notebook_rows_get(&card, 0, 1).unwrap()[0].cells).unwrap();
    assert_eq!(cells, json!({"name": "Kali LP-6", "price": 149}));
    let update = run(
        &NotebookTableRowsTool,
        json!({"card": card, "update": format!("{}: Rating=4.5; Model=Kali", rows[0])}),
        &ctx,
    )
    .await;
    assert!(!update.is_error, "{}", update.content);

    for (args, want) in [
        (
            json!({"card": card, "add": "Model"}),
            "There's already a column \"Model\".",
        ),
        (
            json!({"card": card, "retype": "Price"}),
            "\"Price\" needs a type: Name:type.",
        ),
        (
            json!({"card": card, "remove": "Colour"}),
            "No column \"Colour\".",
        ),
    ] {
        let out = run(&NotebookTableColumnsTool, args, &ctx).await;
        assert!(
            out.is_error && out.content.contains(want),
            "{}",
            out.content
        );
    }
}

#[tokio::test]
async fn edits_moves_and_deletes_cards() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let ctx = chat(&db);
    let made = run(
        &NotebookCreateTool,
        json!({"title": "Trip", "tags": "travel, 2027"}),
        &ctx,
    )
    .await
    .content;
    let nb = db.user().notebook_list(false).unwrap().remove(0);
    assert_eq!(
        made,
        format!(
            "Made notebook \"Trip\", id {0}. Link: [Trip](notebook:{0})",
            nb.id
        )
    );
    assert_eq!(nb.tags, ["2027", "travel"]);

    let added = run(
        &add_tool(),
        json!({"notebook": "Trip", "kind": "text", "title": "Plan", "text": "Day one.  "}),
        &ctx,
    )
    .await
    .content;
    let text = db.user().notebook_get(&nb.id).unwrap().cards.remove(0).id;
    assert_eq!(
        added,
        format!(
            "Added text card {text} to \"Trip\". Link: [Trip](notebook:{}#{text})",
            nb.id
        )
    );
    let list = run(
        &add_tool(),
        json!({"notebook": "Trip", "kind": "checklist", "items": "[x] Passport\nTickets"}),
        &ctx,
    )
    .await
    .content;
    assert!(list.contains("checklist card") && list.contains(" with 2 rows to \"Trip\"."));
    assert!(list.contains("row_id,text:text,done:checkbox,note:text\n"));

    let edited = run(
        &edit_tool(),
        json!({"card": text, "append_text": "Day two."}),
        &ctx,
    )
    .await
    .content;
    assert_eq!(edited, format!("Changed card {text}."));
    assert_eq!(
        db.user().notebook_card_get(&text).unwrap().body,
        "Day one.\n\nDay two."
    );
    for (args, want) in [
        (
            json!({"card": text}),
            "Nothing to change: give title, text, append_text, code or chart.",
        ),
        (
            json!({"card": text, "code": "x = 1"}),
            "only python cards take code.",
        ),
        (
            json!({"card": text, "chart": {"type": "pie"}}),
            "only chart cards take chart.",
        ),
    ] {
        let out = run(&edit_tool(), args, &ctx).await;
        assert!(
            out.is_error && out.content.contains(want),
            "{}",
            out.content
        );
    }

    let cards = db.user().notebook_get(&nb.id).unwrap().cards;
    let moved = run(
        &NotebookMoveCardTool,
        json!({"card": text, "after": cards[1].id}),
        &ctx,
    )
    .await
    .content;
    assert_eq!(moved, format!("Moved card {text}."));
    assert_eq!(db.user().notebook_get(&nb.id).unwrap().cards[1].id, text);

    let gone = run(&NotebookDeleteCardTool, json!({"card": text}), &ctx)
        .await
        .content;
    assert_eq!(gone, format!("Moved card {text} to Trash."));
    let again = run(&edit_tool(), json!({"card": text, "title": "x"}), &ctx).await;
    assert!(again.content.contains(&format!("Card {text} is in Trash.")));

    let file = run(
        &add_tool(),
        json!({"notebook": "Trip", "kind": "image", "path": "a.png"}),
        &ctx,
    )
    .await;
    // No working folder and no such file: nothing to keep.
    assert!(file.is_error, "{}", file.content);
}

#[tokio::test]
async fn draws_a_chart_of_a_table_and_keeps_what_an_edit_leaves_out() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let (nb, table, _) = seeded(&db).await;
    let ctx = chat(&db);
    let out = run(
        &add_tool(),
        json!({"notebook": nb, "kind": "chart", "title": "Prices",
               "chart": {"table": "Shortlist", "type": "bar", "inputs": {"label": "Name", "values": "Price"}}}),
        &ctx,
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(out.content.contains(&format!(
        "a bar chart of table \"Shortlist\" ({table}): label=Name, values=Price"
    )));
    let chart = db.user().notebook_get(&nb).unwrap().cards.remove(1).id;
    let edited = run(
        &edit_tool(),
        json!({"card": chart, "chart": {"type": "line", "group": "sum"}}),
        &ctx,
    )
    .await
    .content;
    assert!(edited.contains("a line chart") && edited.contains("label=Name, values=Price"));
    assert!(
        edited.lines().any(|l| l.ends_with(", grouped by sum")),
        "{edited}"
    );
    // The numbers it draws follow its settings.
    assert!(
        out.content
            .contains("Name,Price\nKali LP-6,149\nJBL 305,129"),
        "{}",
        out.content
    );
    assert!(
        edited.ends_with("Name,Price\nKali LP-6,149\nJBL 305,129"),
        "{edited}"
    );
}

/// Add a chart card to `nb`; its id.
async fn add_chart(ctx: &ToolExecContext, nb: &str, chart: Value) -> String {
    let out = run(
        &add_tool(),
        json!({"notebook": nb, "kind": "chart", "chart": chart}),
        ctx,
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    out.content
        .split("Added chart card ")
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap()
        .to_string()
}

/// `notebook_read` of one card of the "Money" notebook.
async fn read_card(ctx: &ToolExecContext, card: String) -> String {
    run(
        &NotebookReadTool,
        json!({"notebook": "Money", "card": card}),
        ctx,
    )
    .await
    .content
}

#[tokio::test]
async fn reading_a_chart_gives_the_numbers_it_draws() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let ctx = chat(&db);
    let nb = db.user().notebook_create("Money", &[]).unwrap().id;
    let table = run(
        &add_tool(),
        json!({"notebook": nb, "kind": "table", "title": "Budget",
               "csv": "Month:date,What,Spend:currency\n2026-01-05,Rent,900\n2026-01-20,Food,300\n2026-02-03,Rent,900\n2026-02-10,Odd,"}),
        &ctx,
    )
    .await;
    assert!(!table.is_error, "{}", table.content);
    // Summed by month, as the window reads it.
    let monthly = add_chart(
        &ctx,
        &nb,
        json!({"table": "Budget", "type": "bar",
        "inputs": {"label": "Month", "values": "Spend"}, "group": "sum", "dates": "month"}),
    )
    .await;
    let out = read_card(&ctx, monthly).await;
    assert!(
        out.ends_with(
            "Month,Spend\nJan 2026,1200\nFeb 2026,900\n1 rows skipped (values that don't fit)."
        ),
        "{out}"
    );

    // A grouped pie gives its sums, and a count counts rows.
    let pie = add_chart(
        &ctx,
        &nb,
        json!({"table": "Budget", "type": "pie",
        "inputs": {"label": "What", "value": "Spend"}, "group": "sum"}),
    )
    .await;
    assert!(read_card(&ctx, pie)
        .await
        .contains("What,Spend\nRent,1800\nFood,300"));
    let count = add_chart(
        &ctx,
        &nb,
        json!({"table": "Budget", "type": "bar",
        "inputs": {"label": "What", "values": "Spend"}, "group": "count"}),
    )
    .await;
    assert!(read_card(&ctx, count.clone())
        .await
        .ends_with("What,Count\nRent,2\nFood,1\nOdd,1"));

    // Each row, ungrouped, with its date as the table shows it.
    let rows = add_chart(
        &ctx,
        &nb,
        json!({"table": "Budget", "type": "bar",
        "inputs": {"label": "Month", "values": "Spend"}}),
    )
    .await;
    assert!(read_card(&ctx, rows)
        .await
        .contains("Month,Spend\n\"Jan 5, 2026\",900\n\"Jan 20, 2026\",300\n\"Feb 3, 2026\",900"));

    // A whole-notebook read shows them too.
    let whole = run(&NotebookReadTool, json!({"notebook": "Money"}), &ctx)
        .await
        .content;
    assert!(whole.contains("What,Count\nRent,2"), "{whole}");

    // With its table gone, it says so.
    let table_id = db.user().notebook_get(&nb).unwrap().cards[0].id.clone();
    run(&NotebookDeleteCardTool, json!({"card": table_id}), &ctx).await;
    assert!(read_card(&ctx, count)
        .await
        .ends_with("Its table “Budget” was deleted."));
}

// ── Where a change came from ─────────────────────────────────────────────

fn source(db: &Arc<InstanceDb>, session: &str, profile: ToolModeProfile) -> Value {
    serde_json::from_str(&source_of(&ctx_for(db, session, profile))).unwrap()
}

#[tokio::test]
async fn stamps_a_change_with_the_tab_and_conversation_it_came_from() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let nb = db.user().notebook_create("Monitors", &[]).unwrap();
    assert_eq!(
        source(&db, &format!("notebook-{}", nb.id), ToolModeProfile::Chat),
        json!({"kind": "notebook_chat", "ref": format!("notebook-{}", nb.id), "label": "Monitors"})
    );
    assert_eq!(
        source(&db, "job-7-run-42", ToolModeProfile::Job),
        json!({"kind": "job", "ref": "7:42", "label": "a job"})
    );
    assert_eq!(
        source(&db, "abc", ToolModeProfile::Code),
        json!({"kind": "code", "ref": "abc"})
    );
    assert_eq!(
        source(&db, "shell", ToolModeProfile::Shell),
        json!({"kind": "shell"})
    );
    assert_eq!(
        source(&db, "conv-1", ToolModeProfile::Chat),
        json!({"kind": "chat", "ref": "conv-1"})
    );

    // The stamp lands on the card and on its history, where a run is undone.
    let (_, card, rows) = seeded(&db).await;
    let job = ctx_for(&db, "job-7-run-42", ToolModeProfile::Job);
    run(
        &NotebookTableRowsTool,
        json!({"card": card, "update": format!("{}: Price=1", rows[0])}),
        &job,
    )
    .await;
    let stamped: Value =
        serde_json::from_str(&db.user().notebook_card_get(&card).unwrap().source).unwrap();
    assert_eq!(stamped["ref"], json!("7:42"));
    assert!(!db.user().notebook_card_history(&card).unwrap().is_empty());
}

#[tokio::test]
async fn every_write_tells_the_window_which_notebook_and_card_changed() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let (nb, card, rows) = seeded(&db).await;
    let ctx = chat(&db);
    let mut events = ctx.bus.subscribe();
    let changed = |events: &mut crate::events::EventReceiver| {
        let mut seen = Vec::new();
        while let Some(ev) = events.try_recv() {
            if let crate::events::CoreEvent::NotebookChanged {
                notebook_id,
                card_ids,
            } = ev.event
            {
                seen.push((notebook_id, card_ids));
            }
        }
        seen
    };

    let out = run(
        &NotebookTableRowsTool,
        json!({"card": card, "delete": rows[0]}),
        &ctx,
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    assert_eq!(changed(&mut events), vec![(nb.clone(), vec![card.clone()])]);

    // A read says nothing.
    let out = run(&NotebookReadTool, json!({"notebook": nb}), &ctx).await;
    assert!(!out.is_error, "{}", out.content);
    assert!(changed(&mut events).is_empty());

    let out = run(&NotebookDeleteCardTool, json!({"card": card}), &ctx).await;
    assert!(!out.is_error, "{}", out.content);
    assert_eq!(changed(&mut events), vec![(nb, vec![card])]);
}

/// Vectors by meaning, for two meanings: loudness, and anything else.
struct LoudEmbedder;

impl crate::memory_embedder::MemoryEmbedder for LoudEmbedder {
    fn model_name(&self) -> &str {
        "loud-test"
    }
    fn available(&self) -> bool {
        true
    }
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        Ok(texts
            .iter()
            .map(|t| {
                let t = t.to_lowercase();
                if t.contains("loud") || t.contains("noisy") {
                    vec![1.0, 0.0]
                } else {
                    vec![0.0, 1.0]
                }
            })
            .collect())
    }
}

#[tokio::test]
async fn search_finds_by_meaning_when_semantic_search_is_on() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let ctx = chat(&db);
    let made = run(&NotebookCreateTool, json!({"title": "Room notes"}), &ctx).await;
    assert!(!made.is_error, "{}", made.content);
    let nb = db.user().notebook_list(false).unwrap()[0].id.clone();
    let added = run(
        &add_tool(),
        json!({"notebook": nb, "kind": "text", "title": "Speakers", "text": "The speakers are far too loud at night."}),
        &ctx,
    )
    .await;
    assert!(!added.is_error, "{}", added.content);
    let embedder = LoudEmbedder;
    let embed = |t: &[String]| crate::memory_embedder::MemoryEmbedder::embed(&embedder, t);
    db.user()
        .notebook_embed_pending(&embed, "loud-test", 50)
        .unwrap();

    let slot: crate::memory_embedder::MemoryEmbedderSlot = Default::default();
    *slot.write().unwrap() = Some(Arc::new(LoudEmbedder));
    let tool = NotebookSearchTool::new(slot);

    // Off (the default): "noisy" is in no card.
    let off = run(&tool, json!({"query": "noisy"}), &ctx).await.content;
    assert_eq!(off, "No matches.");

    crate::settings::put_section_value(
        &db,
        crate::settings::section_for_app_key("notebooks"),
        &json!({"notebooks": {"semanticSearch": true}}),
    )
    .unwrap();
    let on = run(&tool, json!({"query": "noisy"}), &ctx).await.content;
    assert!(
        on.starts_with(&format!("Room notes ({nb}) · card ")),
        "{on}"
    );
    assert!(on.contains("\"Speakers\""), "{on}");
}

#[tokio::test]
async fn a_turn_adds_a_file_from_its_folder_or_a_picture_an_image_tool_made() {
    let db = Arc::new(InstanceDb::open_in_memory());
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("report.pdf"), b"%PDF-1.7 tiny").unwrap();
    let mut ctx = chat(&db);
    ctx.workdir = Some(work.path().to_path_buf());
    // The turn's user's folder: where their pictures and notebook files are.
    ctx.user_paths = Some(crate::scope::UserPaths {
        root: data.path().to_path_buf(),
    });
    let tool = NotebookAddCardTool::new(FakePython::answering(""));
    let nb = db.user().notebook_create("Files", &[]).unwrap().id;

    let added = run(
        &tool,
        json!({"notebook": nb, "kind": "attachment", "path": "report.pdf"}),
        &ctx,
    )
    .await;
    assert!(!added.is_error, "{}", added.content);
    let card = &db.user().notebook_get(&nb).unwrap().cards[0];
    assert_eq!(card.kind, "attachment");
    assert_eq!(card.title, "report");
    let meta: Value = serde_json::from_str(&card.meta).unwrap();
    assert_eq!(meta["name"], "report.pdf");
    assert_eq!(meta["mime"], "application/pdf");
    let hash = meta["hash"].as_str().unwrap();
    assert!(data.path().join("notebook_files").join(hash).is_file());

    // A picture an image tool made, by its URL.
    let png = b"\x89PNG pretend";
    let img = crate::hash_util::sha256_bytes(png);
    std::fs::create_dir_all(data.path().join("images")).unwrap();
    std::fs::write(data.path().join("images").join(&img), png).unwrap();
    db.user()
        .insert_image(&crate::db::ImageRow {
            hash: img.clone(),
            source_url: String::new(),
            source: "generated".into(),
            mime: "image/png".into(),
            width: 2,
            height: 2,
            bytes: png.len() as i64,
            license: None,
            attribution: None,
            description_url: None,
            embeddable: false,
            created_at: 0,
            last_used_at: 0,
        })
        .unwrap();
    let pic = run(
        &tool,
        json!({"notebook": nb, "kind": "image", "title": "Cover", "image": format!("haruspex-img://localhost/{img}")}),
        &ctx,
    )
    .await;
    assert!(!pic.is_error, "{}", pic.content);
    let card = &db.user().notebook_get(&nb).unwrap().cards[1];
    assert_eq!(
        (card.kind.as_str(), card.title.as_str()),
        ("image", "Cover")
    );
    assert!(card.meta.contains("\"picture.png\""), "{}", card.meta);

    // Outside the folder, a dropped file, and nothing at all are refused.
    for args in [
        json!({"notebook": nb, "kind": "attachment", "path": "../escape.txt"}),
        json!({"notebook": nb, "kind": "attachment", "file": "abc"}),
        json!({"notebook": nb, "kind": "image"}),
    ] {
        let out = run(&tool, args.clone(), &ctx).await;
        assert!(out.is_error, "{args}: {}", out.content);
    }
    assert_eq!(db.user().notebook_get(&nb).unwrap().cards.len(), 2);
}

#[tokio::test]
async fn a_python_card_runs_once_with_its_notebooks_tables_and_keeps_its_output() {
    use super::python_card::RESULT_MARK;
    let db = Arc::new(InstanceDb::open_in_memory());
    let mut ctx = chat(&db);
    // Nothing is saved in Settings, so the card asks before it runs.
    let person = Arc::new(crate::tools::native::python::tests::Approver {
        once: true,
        ..Default::default()
    });
    ctx.interaction = person.clone();
    let nb = db.user().notebook_create("Speakers", &[]).unwrap().id;
    let table = run(
        &add_tool(),
        json!({"notebook": nb, "kind": "table", "title": "Shortlist", "csv": "Name,Price:number\nJBL,129"}),
        &ctx,
    )
    .await;
    assert!(!table.is_error, "{}", table.content);

    let python = FakePython::answering(&format!("mean 129\n{RESULT_MARK}Name,Price\nJBL,129\n"));
    let tool = NotebookAddCardTool::new(python.clone());
    let added = run(
        &tool,
        json!({"notebook": nb, "kind": "python", "title": "Mean", "code": "print('mean', tables['Shortlist']['Price'].mean())"}),
        &ctx,
    )
    .await;
    assert!(!added.is_error, "{}", added.content);
    assert_eq!(person.asked.lock().unwrap().len(), 1);
    assert!(
        added.content.contains("Stdout:\nmean 129"),
        "{}",
        added.content
    );
    assert!(
        added
            .content
            .contains("the user can save it as a table card"),
        "{}",
        added.content
    );

    // One run, in the notebook's sandbox, with the table and the code in it.
    let scripts = python.scripts.lock().unwrap().clone();
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].0, format!("notebook-{nb}"));
    assert!(scripts[0].1.contains("Shortlist"), "{}", scripts[0].1);
    assert!(
        scripts[0].1.contains("exec(compile(_nb_code"),
        "{}",
        scripts[0].1
    );

    // Its output is on the card, as the Notebooks tab reads it.
    let card = db
        .user()
        .notebook_get(&nb)
        .unwrap()
        .cards
        .into_iter()
        .find(|c| c.kind == "python")
        .unwrap();
    let out = &serde_json::from_str::<Value>(&card.meta).unwrap()["output"];
    assert_eq!(out["stdout"], "mean 129\n");
    assert_eq!(out["result"], "mean 129");
    assert_eq!(out["result_csv"], "Name,Price\nJBL,129\n");
    assert_eq!(out["error"], Value::Null);
    assert_eq!(out["artifacts"][0]["kind"], "image");
    assert!(out["read_versions"].as_object().unwrap().len() == 1);

    // New code runs again; a title alone doesn't.
    let edit = NotebookEditCardTool::new(python.clone());
    let changed = run(&edit, json!({"card": card.id, "code": "print(1)"}), &ctx).await;
    assert!(changed.content.contains("Stdout:"), "{}", changed.content);
    run(&edit, json!({"card": card.id, "title": "Average"}), &ctx).await;
    assert_eq!(python.scripts.lock().unwrap().len(), 2);
    assert_eq!(person.asked.lock().unwrap().len(), 2, "allowed once each");

    // Allowed for the chat, the next card runs without asking.
    let person = Arc::new(crate::tools::native::python::tests::Approver::default());
    ctx.interaction = person.clone();
    for code in ["print(2)", "print(3)"] {
        run(&edit, json!({"card": card.id, "code": code}), &ctx).await;
    }
    assert_eq!(python.scripts.lock().unwrap().len(), 4);
    assert_eq!(person.asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_python_card_is_saved_but_not_run_with_python_off() {
    let db = Arc::new(InstanceDb::open_in_memory());
    crate::settings::put_section_value(
        &db,
        crate::settings::SettingsSection::Integrations,
        &json!({"sandboxEnabled": false}),
    )
    .unwrap();
    let ctx = chat(&db);
    let nb = db.user().notebook_create("N", &[]).unwrap().id;
    let python = FakePython::answering("x");
    let tool = NotebookAddCardTool::new(python.clone());
    let added = run(
        &tool,
        json!({"notebook": nb, "kind": "python", "code": "print(1)"}),
        &ctx,
    )
    .await;
    assert!(!added.is_error);
    assert!(
        added.content.contains("Saved, not run: Python is off"),
        "{}",
        added.content
    );
    assert!(python.scripts.lock().unwrap().is_empty());
}
