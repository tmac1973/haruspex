//! Running a Python card an agent wrote or changed, in core's sandbox, as
//! the window runs one (`src/lib/notebooks/pythonRun.ts`): once, through the
//! approval prompt `run_python` uses (Settings → Chat → Approval prompt), so
//! the agent sees what its code did. A job's turn doesn't ask; its job was
//! approved when it was written.
//!
//! Each run is a fresh process, so a card runs as one script
//! ([`card_script`]): the notebook's tables as pandas DataFrames in `tables`,
//! the card's code, then a DataFrame left in `result` as CSV after
//! [`RESULT_MARK`]. Its output is kept on the card (`meta.output`) in the
//! shape the Notebooks tab shows.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

use super::table::{cells_of, columns_of};
use crate::db::notebooks::NotebookCard;
use crate::db::UserDb;
use crate::sync_util::LockExt;
use crate::tools::delegates::{ApprovalDecision, ApprovalRequest};
use crate::tools::native::python::{
    PythonExecutionRequest, PythonSandboxRunner, MAX_PYTHON_TIMEOUT_SECS,
};
use crate::tools::registry::{ToolExecContext, ToolModeProfile};

/// The most rows a `result` DataFrame saves for "Save as table card".
const RESULT_ROWS: usize = 5000;
/// The line a run prints before `result` as CSV.
pub const RESULT_MARK: &str = "\n<<haruspex-result-csv>>\n";
/// A picture bigger than this isn't kept with the card; nor anything past the total.
const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_ARTIFACT_BYTES: usize = 5 * 1024 * 1024;
/// The page size of a table read.
const ROW_PAGE: i64 = 5000;

/// The sandbox a notebook's cards run in.
pub fn sandbox_id_for(notebook_id: &str) -> String {
    format!("notebook-{notebook_id}")
}

/// Column names made unique (`Price`, `Price (2)`), as the window's
/// `uniqueNames` does: pandas gives two of one name as a table.
fn unique_names(names: &[&str]) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::new();
    names
        .iter()
        .map(|name| {
            let mut unique = name.to_string();
            let mut n = 2;
            while used.contains(&unique) || (unique != *name && names.contains(&unique.as_str())) {
                unique = format!("{name} ({n})");
                n += 1;
            }
            used.insert(unique.clone());
            unique
        })
        .collect()
}

/// The notebook's tables, every row, named uniquely by card title.
pub fn table_specs(db: &UserDb, cards: &[NotebookCard]) -> Result<Value, String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut specs = Vec::new();
    for card in cards
        .iter()
        .filter(|c| c.kind == "table" && c.deleted_at.is_none())
    {
        let base = match card.title.trim() {
            "" => "Table".to_string(),
            t => t.to_string(),
        };
        let n = seen.entry(base.clone()).or_insert(0);
        *n += 1;
        let name = if *n == 1 {
            base
        } else {
            format!("{base} ({n})")
        };
        let columns = columns_of(&card.meta);
        let names = unique_names(&columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>());
        let columns: Vec<Value> = columns
            .iter()
            .zip(names)
            .map(|(c, name)| json!({ "id": c.id, "name": name, "type": c.kind }))
            .collect();
        let mut rows = Vec::new();
        let mut offset = 0;
        loop {
            let page = db.notebook_rows_get(&card.id, offset, ROW_PAGE)?;
            let got = page.len() as i64;
            rows.extend(page.iter().map(|r| Value::Object(cells_of(r))));
            if got < ROW_PAGE {
                break;
            }
            offset += got;
        }
        specs.push(json!({ "name": name, "columns": columns, "rows": rows }));
    }
    Ok(Value::Array(specs))
}

/// The code that sets up `tables` and `table()`, the window's `prelude`. The
/// data goes in as a JSON string literal (JSON's string escapes are Python's
/// too).
fn prelude(specs: &Value) -> String {
    let literal = serde_json::to_string(&specs.to_string()).unwrap_or_else(|_| "\"[]\"".into());
    format!(
        r#"import json as _nb_json
import pandas as pd

def _nb_frames(spec):
    out = {{}}
    for t in spec:
        names = [c["name"] for c in t["columns"]]
        df = pd.DataFrame([[r.get(c["id"]) for c in t["columns"]] for r in t["rows"]], columns=names)
        for c in t["columns"]:
            col = c["name"]
            if c["type"] in ("number", "currency"):
                df[col] = pd.to_numeric(df[col], errors="coerce")
            elif c["type"] == "date":
                df[col] = pd.to_datetime(df[col], errors="coerce")
            elif c["type"] == "checkbox":
                df[col] = df[col].fillna(False).astype(bool)
        out[t["name"]] = df
    return out

tables = _nb_frames(_nb_json.loads({literal}))

def table(name):
    """A notebook table as a DataFrame, by its card title."""
    if name in tables:
        return tables[name].copy()
    raise KeyError(f"No table {{name!r}}. Tables: {{', '.join(tables) or 'none'}}")
"#
    )
}

/// One run of a card, the window's `cardScript`: the tables, the card's code
/// (as `<card>`, so a traceback names its own lines), then `result` as CSV
/// after [`RESULT_MARK`] when it is a DataFrame.
pub fn card_script(specs: &Value, code: &str) -> String {
    let code_literal = serde_json::to_string(code).unwrap_or_else(|_| "\"\"".into());
    let mark = serde_json::to_string(RESULT_MARK).unwrap_or_default();
    format!(
        "{}\n_nb_code = {code_literal}\nexec(compile(_nb_code, \"<card>\", \"exec\"), globals())\n_nb_r = globals().get(\"result\")\nif isinstance(_nb_r, pd.DataFrame):\n    print({mark}, end=\"\")\n    print(_nb_r.head({RESULT_ROWS}).to_csv(index=False), end=\"\")\n",
        prelude(specs)
    )
}

/// A run's own output, and `result`'s CSV when the script printed one.
pub fn split_result(stdout: &str) -> (String, Option<String>) {
    match stdout.rfind(RESULT_MARK) {
        None => (stdout.to_string(), None),
        Some(at) => {
            let csv = &stdout[at + RESULT_MARK.len()..];
            (
                stdout[..at].to_string(),
                (!csv.trim().is_empty()).then(|| csv.to_string()),
            )
        }
    }
}

/// The pictures a card can hold: under 2 MB each, 5 MB in all.
fn keep_pictures(data_urls: &[String]) -> (Vec<Value>, Vec<String>) {
    let mut kept = Vec::new();
    let mut notes = Vec::new();
    let mut total = 0;
    for url in data_urls {
        if url.len() > MAX_IMAGE_BYTES {
            notes.push("A picture over 2 MB was left out.".to_string());
            continue;
        }
        if total + url.len() > MAX_ARTIFACT_BYTES {
            notes.push("Output past 5 MB was left out.".to_string());
            break;
        }
        total += url.len();
        let mime = url
            .strip_prefix("data:")
            .and_then(|rest| rest.split([';', ',']).next())
            .filter(|m| !m.is_empty())
            .unwrap_or("image/png");
        kept.push(json!({ "kind": "image", "mime": mime, "dataUrl": url }));
    }
    (kept, notes)
}

/// Settings → Chat's Python switches, as `run_python` reads them.
struct PythonSettings {
    enabled: bool,
    approval: String,
    timeout_secs: Option<u64>,
}

/// Settings → Chat's Python sandbox, from the instance's settings.
fn python_settings(settings: Option<&crate::db::InstanceDb>) -> PythonSettings {
    let integrations = settings.and_then(|db| {
        crate::settings::get_section_value(db, crate::settings::SettingsSection::Integrations)
            .ok()
            .flatten()
    });
    let get = |key: &str| integrations.as_ref().and_then(|v| v.get(key));
    PythonSettings {
        enabled: get("sandboxEnabled").and_then(Value::as_bool) != Some(false),
        approval: get("sandboxApproval")
            .and_then(Value::as_str)
            .unwrap_or("off")
            .to_string(),
        timeout_secs: get("sandboxTimeoutSeconds")
            .and_then(Value::as_u64)
            .map(|t| t.clamp(1, MAX_PYTHON_TIMEOUT_SECS)),
    }
}

/// The notebook sandboxes the user allowed for the rest of the chat.
fn approved_sandboxes() -> &'static Mutex<HashSet<String>> {
    static APPROVED: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    APPROVED.get_or_init(Default::default)
}

/// Ask to run `code` when Settings say to; `Err` when the user says no.
async fn approve(
    ctx: &ToolExecContext,
    mode: &str,
    code: &str,
    sandbox: &str,
) -> Result<(), String> {
    let ask = ctx.profile != ToolModeProfile::Job
        && match mode {
            "every-run" => true,
            "once-per-chat" => !approved_sandboxes().lock_or_recover().contains(sandbox),
            _ => false,
        };
    if !ask {
        return Ok(());
    }
    let req = ApprovalRequest {
        session_id: ctx.session_id.clone(),
        kind: "sandbox_python".into(),
        title: "Run Python code in sandbox".into(),
        detail: code.chars().take(400).collect(),
        payload: json!({
            "toolName": "notebook_python",
            "allowSessionScope": mode == "once-per-chat"
        }),
    };
    match ctx
        .interaction
        .request_approval(req, ctx.cancel.clone())
        .await
    {
        Ok(ApprovalDecision::Approved) => {
            if mode == "once-per-chat" {
                approved_sandboxes()
                    .lock_or_recover()
                    .insert(sandbox.to_string());
            }
            Ok(())
        }
        Ok(ApprovalDecision::Denied { .. }) => Err("the user declined to run it".into()),
        Ok(ApprovalDecision::TimedOut) => Err("nobody answered the approval prompt".into()),
        Err(e) => Err(format!("the approval prompt failed: {e}")),
    }
}

/// What a run says to the model, the window's `describeRun`.
pub fn describe_run(out: &Value) -> String {
    let text = |key: &str| out.get(key).and_then(Value::as_str).unwrap_or("").trim();
    let notes: Vec<&str> = out
        .get("notes")
        .and_then(Value::as_array)
        .map(|n| n.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let took = out.get("duration_ms").and_then(Value::as_u64).unwrap_or(0);
    let mut lines = Vec::new();
    if let Some(error) = out.get("error").and_then(Value::as_str) {
        lines.push(format!("Error: {error}"));
        if !text("stderr").is_empty() {
            lines.push(format!("Stderr:\n{}", text("stderr")));
        }
        if !text("stdout").is_empty() {
            lines.push(format!("Stdout:\n{}", text("stdout")));
        }
    } else {
        if !text("stdout").is_empty() {
            lines.push(format!("Stdout:\n{}", text("stdout")));
        }
        if !text("stderr").is_empty() {
            lines.push(format!("Stderr:\n{}", text("stderr")));
        }
        let pictures = out
            .get("artifacts")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        if pictures > 0 {
            let s = if pictures == 1 { "" } else { "s" };
            lines.push(format!(
                "({pictures} picture{s} kept on the card and shown to the user: don't embed or link them, just describe them.)"
            ));
        }
    }
    if !notes.is_empty() {
        lines.push(format!("Notes: {}", notes.join("; ")));
    }
    if lines.is_empty() {
        lines.push("(no output)".into());
    }
    lines.push(format!("(took {took}ms)"));
    let mut said = lines.join("\n\n");
    if out.get("result_csv").and_then(Value::as_str).is_some() {
        said.push_str("\n(`result` is a DataFrame; the user can save it as a table card.)");
    }
    said
}

/// Run `card` (a python card) once and keep its output on it. What to tell
/// the model: the output, or why it didn't run. Never fails the tool call:
/// the card is saved either way.
pub async fn run_for_agent(
    runner: &Arc<dyn PythonSandboxRunner>,
    db: &UserDb,
    card: &NotebookCard,
    ctx: &ToolExecContext,
    source: &str,
) -> (String, Option<NotebookCard>) {
    let settings = python_settings(ctx.db.as_deref());
    if !settings.enabled {
        return (
            "Saved, not run: Python is off in Settings → Chat → Enable Python sandbox.".into(),
            None,
        );
    }
    let sandbox = sandbox_id_for(&card.notebook_id);
    if let Err(why) = approve(ctx, &settings.approval, &card.body, &sandbox).await {
        return (format!("Saved, not run: {why}."), None);
    }
    match run_card(runner, db, card, ctx, &sandbox, settings.timeout_secs).await {
        Ok(output) => {
            let said = describe_run(&output);
            match save_output(db, card, output, source) {
                Ok(saved) => (said, Some(saved)),
                Err(e) => (
                    format!("{said}\n\nThe output wasn't kept on the card: {e}"),
                    None,
                ),
            }
        }
        Err(e) => (format!("Saved, but running it failed: {e}"), None),
    }
}

/// Run the card's code with its notebook's tables; the output to keep.
async fn run_card(
    runner: &Arc<dyn PythonSandboxRunner>,
    db: &UserDb,
    card: &NotebookCard,
    ctx: &ToolExecContext,
    sandbox: &str,
    timeout_secs: Option<u64>,
) -> Result<Value, String> {
    let cards = db.notebook_get(&card.notebook_id)?.cards;
    let specs = table_specs(db, &cards)?;
    let started = std::time::Instant::now();
    let res = runner
        .run(
            PythonExecutionRequest {
                session_id: sandbox.to_string(),
                code: card_script(&specs, &card.body),
                workdir: None,
                timeout_secs,
                allow_network: false,
                net_mode: None,
            },
            &ctx.redactor,
            ctx.cancel.clone(),
        )
        .await?;
    let (stdout, result_csv) = split_result(&res.stdout);
    let (artifacts, mut notes) = keep_pictures(&res.image_data_urls);
    if !res.created_files.is_empty() {
        notes.insert(
            0,
            format!("Created files: {}", res.created_files.join(", ")),
        );
    }
    let error = (!res.ok).then(|| match res.stderr.trim() {
        "" => format!("Python exited with code {}", res.exit_code),
        e => e.to_string(),
    });
    let read: Map<String, Value> = cards
        .iter()
        .filter(|c| c.kind == "table")
        .map(|c| (c.id.clone(), json!(c.version)))
        .collect();
    let mut output = json!({
        "stdout": stdout,
        "stderr": res.stderr,
        "result": stdout.trim(),
        "error": error,
        "artifacts": artifacts,
        "duration_ms": started.elapsed().as_millis() as u64,
        "ran_at": crate::time_util::now_ms(),
        "read_versions": read,
        "notes": notes,
    });
    if let Some(csv) = result_csv {
        output["result_csv"] = json!(csv);
    }
    Ok(output)
}

/// The card's meta with `output` in it, saved.
fn save_output(
    db: &UserDb,
    card: &NotebookCard,
    output: Value,
    source: &str,
) -> Result<NotebookCard, String> {
    let mut meta: Map<String, Value> = serde_json::from_str(&card.meta).unwrap_or_default();
    meta.insert("output".into(), output);
    db.notebook_card_update(
        &card.id,
        card.version,
        None,
        None,
        Some(&Value::Object(meta).to_string()),
        source,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_runs_as_one_script_and_its_result_csv_follows_the_mark() {
        let script = card_script(&json!([]), "print(\"hi\")\nresult = 1");
        assert!(script.contains("tables = _nb_frames(_nb_json.loads(\"[]\"))"));
        assert!(script.contains("_nb_code = \"print(\\\"hi\\\")\\nresult = 1\""));
        assert!(script.contains("exec(compile(_nb_code, \"<card>\", \"exec\"), globals())"));
        assert_eq!(split_result("plain\n"), ("plain\n".to_string(), None));
        assert_eq!(
            split_result(&format!("a{RESULT_MARK}x,y\n1,2\n")),
            ("a".to_string(), Some("x,y\n1,2\n".to_string()))
        );
        assert_eq!(
            split_result(&format!("a{RESULT_MARK}")),
            ("a".to_string(), None)
        );
    }

    #[test]
    fn columns_that_share_a_name_are_numbered() {
        // The same case is in the window's `pythonRun.test.ts`.
        assert_eq!(
            unique_names(&["Price", "Price", "Price (2)", "Name"]),
            ["Price", "Price (3)", "Price (2)", "Name"]
        );
    }

    #[test]
    fn pictures_over_2_mb_are_left_out() {
        let small = "data:image/png;base64,AAAA".to_string();
        let big = format!("data:image/png;base64,{}", "A".repeat(3 * 1024 * 1024));
        let (kept, notes) = keep_pictures(&[big, small.clone()]);
        assert_eq!(
            kept,
            vec![json!({ "kind": "image", "mime": "image/png", "dataUrl": small })]
        );
        assert!(notes[0].contains("2 MB"));
    }

    #[test]
    fn a_run_reads_as_the_window_says_it() {
        let ok = json!({ "stdout": "hello\n", "stderr": "", "error": null, "artifacts": [],
                          "notes": [], "duration_ms": 12, "result_csv": "a\n1\n" });
        assert_eq!(
            describe_run(&ok),
            "Stdout:\nhello\n\n(took 12ms)\n(`result` is a DataFrame; the user can save it as a table card.)"
        );
        let failed = json!({ "stdout": "", "stderr": "NameError", "error": "NameError",
                              "artifacts": [], "notes": [], "duration_ms": 3 });
        assert_eq!(
            describe_run(&failed),
            "Error: NameError\n\nStderr:\nNameError\n\n(took 3ms)"
        );
    }
}
