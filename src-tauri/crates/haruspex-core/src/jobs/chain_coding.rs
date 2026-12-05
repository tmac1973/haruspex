//! The end of a chain's asset stage: start the next job, or the coding run.
//! Ports `src/lib/agent/jobs/chainCoding.ts`.
//!
//! A run that has made its art creates and starts the coding job it was
//! chained ahead of. The 2D asset run and the 3D models run end the same way,
//! and differ only in what they tell the coding run about where the art is.
//!
//! Nothing here fails a run. A run that has made a set of assets must not be
//! recorded as failed over a hand-off it could not complete, so each failure
//! is said in the line the hand-off step finishes with.

use serde_json::{Map, Value};

use crate::db::{JobInput, JobWithSteps};
use crate::jobs::chain_model::ModelColumns;
use crate::jobs::pipelines::PipelineContext;

/// What a run hands the coding job it starts.
pub struct CodingHandoff<'a> {
    /// The coding job's `type_config`, as the planning run built it. `None`:
    /// no chain.
    pub coding_run: Option<&'a Map<String, Value>>,
    /// Whether a run started by hand still hands off. `None` means yes.
    pub hand_off: Option<bool>,
    /// The planning job's name, for the coding job's name. `None`: this
    /// job's.
    pub base_name: Option<&'a str>,
    /// The coding stage's model as the planning job resolved it. `None`:
    /// this job's.
    pub coding_model: Option<&'a ModelColumns>,
    /// Added to the coding `type_config` after `coding_run`: this run knows
    /// where its spec ended up. Keys `coding_run` holds that this does not
    /// stay, so a coding run can know two specs.
    pub extra_config: Map<String, Value>,
    /// The coding job's description, before `missing_note`.
    pub description: String,
    /// What is not on disk, added to the description and the result; `""`
    /// for nothing.
    pub missing_note: String,
    /// The spec the coding run works against, for the result line.
    pub spec_path: &'a str,
}

/// How the run was started (`manual`, `scheduled`, `chained`, …).
pub fn run_trigger(ctx: &PipelineContext) -> String {
    ctx.core
        .db
        .get_job_run(ctx.run_id)
        .map(|run| run.trigger)
        .unwrap_or_default()
}

/// Why a run hands nothing on, or `None` when it hands off.
pub fn handoff_skipped(
    trigger: &str,
    coding_run: Option<&Map<String, Value>>,
    hand_off: Option<bool>,
) -> Option<String> {
    if coding_run.is_none() {
        return Some("Nothing chained — this run carried no coding configuration.".into());
    }
    if trigger != "chained" && hand_off == Some(false) {
        return Some(
            "Nothing chained — this run was started by hand, with the coding handoff off.".into(),
        );
    }
    None
}

/// A job's row as an edit writes it back.
fn input_of(job: &JobWithSteps) -> JobInput {
    let mut input = JobInput {
        name: job.name.clone(),
        description: job.description.clone(),
        working_dir: job.working_dir.clone(),
        auto_approve_tools: job.auto_approve_tools,
        job_type: job.job_type.clone(),
        schedule_kind: job.schedule_kind.clone(),
        schedule_config: job.schedule_config.clone(),
        next_due_at: job.next_due_at,
        type_config: job.type_config.clone(),
        model_remote_base_url: None,
        model_remote_api_key: None,
        model_remote_api_key_id: None,
        model_remote_model_id: None,
        model_remote_context_size: None,
        model_remote_vision_supported: None,
        model_advanced: None,
        // Written on create only: an edit leaves the chain as it was.
        parent_job_id: None,
        parent_run_id: None,
    };
    ModelColumns::of(job).apply(&mut input);
    input
}

/// Start the coding run this run was chained ahead of, or say why not.
pub fn handoff_to_coding(ctx: &PipelineContext, trigger: &str, opts: CodingHandoff<'_>) -> String {
    if let Some(skipped) = handoff_skipped(trigger, opts.coding_run, opts.hand_off) {
        return skipped;
    }
    let job = &ctx.job;
    let note = &opts.missing_note;
    let mut config = opts.coding_run.cloned().unwrap_or_default();
    config.extend(opts.extra_config);
    let mut input = JobInput {
        name: format!("{} — coding", opts.base_name.unwrap_or(&job.name)),
        description: Some(format!("{}{note}", opts.description)),
        working_dir: job.working_dir.clone(),
        auto_approve_tools: true,
        job_type: "autonomous_coding".into(),
        schedule_kind: "manual".into(),
        schedule_config: None,
        next_due_at: None,
        type_config: Some(Value::Object(config).to_string()),
        model_remote_base_url: None,
        model_remote_api_key: None,
        model_remote_api_key_id: None,
        model_remote_model_id: None,
        model_remote_context_size: None,
        model_remote_vision_supported: None,
        model_advanced: None,
        parent_job_id: Some(job.id),
        parent_run_id: Some(ctx.run_id),
    };
    // The coding stage's model as the planning job resolved it, so an
    // asset-stage override never leaks into the code. A hand-made job carries
    // none and hands on its own.
    match opts.coding_model {
        Some(model) => model.apply(&mut input),
        None => ModelColumns::of(job).apply(&mut input),
    }
    let coding_job_id = match ctx.core.db.create_job(&input) {
        Ok(id) => id,
        Err(e) => {
            log::warn!("jobs: the coding job wasn't created: {e}");
            return "Could not create the coding job — nothing was started.".into();
        }
    };
    match ctx.start_chained_run(coding_job_id) {
        Ok(run) => format!(
            "Started coding job {coding_job_id} (run {run}) against {}.{note}",
            opts.spec_path
        ),
        Err(e) => {
            log::warn!("jobs: the coding run didn't start: {e}");
            format!(
                "Created coding job {coding_job_id}, but it could not be started — autonomous \
                 coding may be unavailable on this platform.{note}"
            )
        }
    }
}

/// Merge `fields` into a stored job's `type_config.coding_run`: what this run
/// knows that the coding run the next job starts must hear. True when saved,
/// or when the job carries no coding run to tell.
fn merge_into_coding_run(ctx: &PipelineContext, job_id: i64, fields: &Map<String, Value>) -> bool {
    let Ok(next) = ctx.core.db.get_job(job_id) else {
        return false;
    };
    let config: Value = match next.type_config.as_deref() {
        Some(raw) if !raw.is_empty() => match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(_) => return false,
        },
        _ => Value::Object(Map::new()),
    };
    let Value::Object(mut config) = config else {
        return false;
    };
    let Some(Value::Object(coding_run)) = config.get_mut("coding_run") else {
        return true;
    };
    coding_run.extend(fields.clone());
    let mut input = input_of(&next);
    input.type_config = Some(Value::Object(config).to_string());
    ctx.core.db.update_job(job_id, &input).is_ok()
}

/// Start a job a chain created ahead of time: the 3D run a 2D run hands on
/// to. The result line, or `None` when it could not be started.
///
/// `coding_fields`, when given, is merged into that job's `coding_run` first:
/// only this run knows which of its assets are missing, and the coding run
/// the next job starts must not load them. A failed merge still starts the
/// job, and the line says so.
pub fn handoff_to_next_job(
    ctx: &PipelineContext,
    job_id: i64,
    coding_fields: Option<&Map<String, Value>>,
) -> Option<String> {
    let merged = coding_fields.is_none_or(|f| merge_into_coding_run(ctx, job_id, f));
    let run = match ctx.start_chained_run(job_id) {
        Ok(run) => run,
        Err(e) => {
            log::warn!("jobs: job {job_id} didn't start: {e}");
            return None;
        }
    };
    let unmerged = if merged {
        String::new()
    } else {
        format!(
            " Could not update job {job_id}'s coding configuration, so its coding run is not \
             told which assets are missing."
        )
    };
    Some(format!("Started job {job_id} (run {run}).{unmerged}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_handed_on_without_a_coding_run_or_with_the_handoff_off() {
        let run = Map::new();
        assert_eq!(
            handoff_skipped("chained", None, None).as_deref(),
            Some("Nothing chained — this run carried no coding configuration.")
        );
        assert_eq!(
            handoff_skipped("manual", Some(&run), Some(false)).as_deref(),
            Some("Nothing chained — this run was started by hand, with the coding handoff off.")
        );
        // A chained run hands off whatever the switch says.
        assert_eq!(handoff_skipped("chained", Some(&run), Some(false)), None);
        assert_eq!(handoff_skipped("manual", Some(&run), None), None);
    }
}
