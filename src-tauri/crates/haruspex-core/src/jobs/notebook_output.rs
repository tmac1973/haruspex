//! Saving a run's results to a notebook by itself, for a job type that can
//! make notebook cards from its result (only `audit` today). The window's
//! `notebookOutput.ts`, moved here so a run that ends with the window closed
//! is saved too.
//!
//! The choice is kept in the job's `type_config` under `notebook_output`: off,
//! a new notebook for each successful run, or one notebook each run updates.
//! A job that keeps one notebook up to date also keeps its id there, under
//! `notebook_output_id`, once its first run has made it.

use chrono::{Local, TimeZone};
use serde_json::{json, Value};

use crate::db::notebook_rows::RowOp;
use crate::db::notebooks::{NotebookCard, NotebookSummary};
use crate::db::{InstanceDb, JobWithSteps, NewCard, UserDb};
use crate::events::EventBus;
use crate::jobs::pipelines::audit::notebook as audit;
use crate::settings::{get_section_value, SettingsSection};
use crate::tools::native::notebooks::notebook_changed;

pub const NOTEBOOK_OUTPUT_KEY: &str = "notebook_output";
pub const NOTEBOOK_ID_KEY: &str = "notebook_output_id";
/// Where the run says what it saved, in its stored result, for the window's
/// "Saved … Open" notice.
pub const SAVED_KEY: &str = "savedToNotebook";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    New,
    One,
}

fn mode_of(config: &Value) -> Mode {
    match config.get(NOTEBOOK_OUTPUT_KEY).and_then(Value::as_str) {
        Some("new") => Mode::New,
        Some("one") => Mode::One,
        _ => Mode::Off,
    }
}

/// When a run finished, as a notebook title and summary say it:
/// "27 Nov 2026, 14:05".
pub fn when_label(finished_ms: i64) -> String {
    Local
        .timestamp_millis_opt(finished_ms)
        .single()
        .map(|t| t.format("%-d %b %Y, %H:%M").to_string())
        .unwrap_or_default()
}

/// One change a run makes to the notebook it keeps up to date. `version` is
/// the card's as it was read, so a change made in the meantime is caught.
#[derive(Clone, Debug)]
pub enum NotebookStep {
    Add(NewCard),
    Body {
        card_id: String,
        version: i64,
        body: String,
    },
    Rows {
        card_id: String,
        version: i64,
        /// The columns to set first, as JSON.
        columns: Option<Value>,
        rows: Vec<RowOp>,
    },
}

/// A job type's notebook cards: a new notebook's, and the changes to a kept one.
struct Kind {
    cards: fn(&Value) -> Vec<NewCard>,
    update: fn(&[NotebookCard], &Value, &str) -> Vec<NotebookStep>,
}

fn kind_of(job_type: &str) -> Option<Kind> {
    match job_type {
        "audit" => Some(Kind {
            cards: audit::cards,
            update: audit::update,
        }),
        _ => None,
    }
}

/// What a save made, for the window's notice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub notebook_id: String,
    pub message: String,
}

fn ui_flag(db: &InstanceDb, key: &str, default: bool) -> bool {
    get_section_value(db, SettingsSection::Ui)
        .ok()
        .flatten()
        .and_then(|ui| ui.get(key).and_then(Value::as_bool))
        .unwrap_or(default)
}

fn source(job: &JobWithSteps, run_id: i64) -> String {
    json!({ "kind": "job", "ref": format!("{}:{run_id}", job.id), "label": job.name }).to_string()
}

fn job_name(job: &JobWithSteps) -> &str {
    let name = job.name.trim();
    if name.is_empty() {
        "Job"
    } else {
        name
    }
}

/// The cards with every row read: a notebook's cards carry only the first few.
fn with_all_rows(db: &UserDb, cards: Vec<NotebookCard>) -> Result<Vec<NotebookCard>, String> {
    cards
        .into_iter()
        .map(|mut c| {
            if (c.rows.len() as i64) < c.row_count {
                c.rows = db.notebook_rows_get(&c.id, 0, c.row_count)?;
            }
            Ok(c)
        })
        .collect()
}

/// Apply `steps`; the cards they touched.
fn apply(
    db: &UserDb,
    notebook_id: &str,
    steps: &[NotebookStep],
    source: &str,
) -> Result<Vec<String>, String> {
    let mut touched = Vec::new();
    for step in steps {
        match step {
            NotebookStep::Add(card) => {
                touched.push(db.notebook_card_add(notebook_id, None, card, source)?.id);
            }
            NotebookStep::Body {
                card_id,
                version,
                body,
            } => {
                db.notebook_card_update(card_id, *version, None, Some(body), None, source)?;
                touched.push(card_id.clone());
            }
            NotebookStep::Rows {
                card_id,
                version,
                columns,
                rows,
            } => {
                let mut version = *version;
                if let Some(columns) = columns {
                    version = db
                        .notebook_columns_set(card_id, version, &columns.to_string(), source)?
                        .version;
                }
                if !rows.is_empty() {
                    db.notebook_rows_apply(card_id, version, rows, source)?;
                }
                touched.push(card_id.clone());
            }
        }
    }
    Ok(touched)
}

/// Bring the job's notebook up to date with this run, or make it when the
/// job has none yet (or it was deleted) and remember it on the job. If a card
/// changed while this read it, it reads and tries once more.
fn update_kept(
    user: &UserDb,
    job: &JobWithSteps,
    run_id: i64,
    result: &Value,
    kind: &Kind,
    when: &str,
    bus: &EventBus,
) -> Result<Option<(NotebookSummary, bool)>, String> {
    let source = source(job, run_id);
    // Read the job again: an earlier run may have just made its notebook.
    let config: Value = user
        .get_job(job.id)
        .ok()
        .and_then(|j| j.type_config)
        .and_then(|c| serde_json::from_str(&c).ok())
        .unwrap_or(Value::Null);
    let kept_id = config
        .get(NOTEBOOK_ID_KEY)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty());
    for attempt in 0.. {
        let detail = kept_id.and_then(|id| user.notebook_get(id).ok());
        let Some(detail) = detail.filter(|d| d.notebook.deleted_at.is_none()) else {
            let steps = (kind.update)(&[], result, when);
            if steps.is_empty() {
                return Ok(None);
            }
            let notebook = user.notebook_create(job_name(job), &[])?;
            let touched = apply(user, &notebook.id, &steps, &source)?;
            notebook_changed(
                bus,
                &notebook.id,
                &touched.iter().map(String::as_str).collect::<Vec<_>>(),
            );
            if let Err(e) = user.set_job_config_key(job.id, NOTEBOOK_ID_KEY, &json!(notebook.id)) {
                log::warn!(
                    "jobs: the notebook wasn't kept on job {}; the next run makes another: {e}",
                    job.id
                );
            }
            return Ok(Some((notebook, true)));
        };
        let live: Vec<NotebookCard> = detail
            .cards
            .into_iter()
            .filter(|c| c.deleted_at.is_none())
            .collect();
        let cards = with_all_rows(user, live)?;
        let steps = (kind.update)(&cards, result, when);
        match apply(user, &detail.notebook.id, &steps, &source) {
            Ok(touched) => {
                if !touched.is_empty() {
                    let ids: Vec<&str> = touched.iter().map(String::as_str).collect();
                    notebook_changed(bus, &detail.notebook.id, &ids);
                }
                return Ok(Some((detail.notebook, false)));
            }
            // Someone changed a card while this read it: read again, once.
            Err(_) if attempt == 0 => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("the loop returns")
}

/// Save a successful run's results as its job's `notebook_output` says.
/// `None` when nothing was to be saved: the type has no cards, the setting is
/// off, the Notebooks tab or lean mode rules it out, or the result was empty.
pub fn save_run_results(
    db: &InstanceDb,
    user: &UserDb,
    bus: &EventBus,
    job: &JobWithSteps,
    run_id: i64,
    result: &Value,
    finished_ms: i64,
) -> Result<Option<Saved>, String> {
    let Some(kind) = kind_of(&job.job_type) else {
        return Ok(None);
    };
    let notebooks_tab = crate::settings::personal::value_for(db, user, "notebooksTab")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if !notebooks_tab || ui_flag(db, "leanMode", false) {
        return Ok(None);
    }
    let config: Value = job
        .type_config
        .as_deref()
        .and_then(|c| serde_json::from_str(c).ok())
        .unwrap_or(Value::Null);
    let when = when_label(finished_ms);
    match mode_of(&config) {
        Mode::Off => Ok(None),
        Mode::One => Ok(
            update_kept(user, job, run_id, result, &kind, &when, bus)?.map(
                |(notebook, created)| {
                    let message = if created {
                        format!(
                            "Saved {}'s results to a new notebook, {}.",
                            job.name, notebook.title
                        )
                    } else {
                        format!("Updated {} with {}'s results.", notebook.title, job.name)
                    };
                    Saved {
                        notebook_id: notebook.id,
                        message,
                    }
                },
            ),
        ),
        Mode::New => {
            let cards = (kind.cards)(result);
            if cards.is_empty() {
                return Ok(None);
            }
            let title = format!("{} · {when}", job_name(job));
            let notebook = user.notebook_create(&title, &[])?;
            let steps: Vec<NotebookStep> = cards.into_iter().map(NotebookStep::Add).collect();
            let touched = apply(user, &notebook.id, &steps, &source(job, run_id))?;
            let ids: Vec<&str> = touched.iter().map(String::as_str).collect();
            notebook_changed(bus, &notebook.id, &ids);
            Ok(Some(Saved {
                message: format!("Saved {}'s results to {}.", job.name, notebook.title),
                notebook_id: notebook.id,
            }))
        }
    }
}
