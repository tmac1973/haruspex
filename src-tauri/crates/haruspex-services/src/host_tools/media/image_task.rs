//! `generate_image`, `edit_image` and `upscale_image` with `background: true`
//! and no window.
//!
//! The window settles the call, records an `image` task and answers at once;
//! its task runner draws the picture after the turn (`startImageTask` and
//! `runImageJob` in `src/lib/agent/tools/_imageJob.ts`). Here the task is
//! followed in Rust ([`super::background`]), with the window's answer, its
//! card, and a result in the window's `ImageTaskResult` shape, from which
//! the window's notice gives the model the answer the tool would have given
//! and, for a model that sees, the picture.

use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::{json, Value};

use super::background::TaskRun;
use super::image::keep_picture;
use super::{owner_of, save_image_in, saved_line, HeadlessMedia, SaveTarget};
use crate::tasks::{BackgroundTasks, TaskKind};

/// What a start answers (`startImageTask`).
pub fn started_text(task_id: &str) -> String {
    format!(
        "Started in the background (task {task_id}). You'll get a notification turn here when it \
         finishes, with the picture to place — do NOT poll for it; continue with other work or \
         wrap up."
    )
}

/// A picture made, before it is kept: what the result says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    /// `draw` (a drawing or an edit) or `upscale`.
    pub op: &'static str,
    pub bytes: Vec<u8>,
    pub size: (u32, u32),
    pub model: Option<String>,
    pub seed: Option<u64>,
    pub served_by: String,
    pub cost_usd: Option<f64>,
    pub alt: String,
    pub verb: String,
    pub notes: Vec<String>,
}

impl Finished {
    /// A drawing or an edit, from what the router made.
    pub fn drawn(made: super::image::Made, size: (u32, u32), alt: &str, verb: &str) -> Self {
        Self {
            op: "draw",
            size,
            model: Some(made.model),
            seed: Some(made.seed),
            served_by: made.served_by,
            cost_usd: made.cost_usd,
            alt: alt.to_string(),
            verb: verb.to_string(),
            notes: made.notes,
            bytes: made.bytes,
        }
    }

    /// The window's `ImageTaskResult`, once the picture is kept as `hash`.
    pub fn result(&self, hash: &str, saved: Option<&str>) -> Value {
        let mut out = json!({
            "op": self.op,
            "hash": hash,
            "width": self.size.0,
            "height": self.size.1,
            "model": self.model,
            "seed": self.seed,
            "servedBy": self.served_by,
            "alt": self.alt,
            "verb": self.verb,
            "notes": self.notes,
            "saved": saved,
        });
        if let Some(cost) = self.cost_usd {
            out["costUsd"] = json!(cost);
        }
        out
    }
}

/// Who a background picture is for, and where it is saved.
pub struct Owner {
    pub ids: (Option<String>, Option<String>),
    pub target: Option<SaveTarget>,
}

/// Keep the picture in the image cache for its chat or session, save it
/// where the call said, and give the task's result (`runImageJob`).
pub async fn keep(
    media: &HeadlessMedia,
    owner: &Owner,
    finished: &Finished,
) -> Result<Value, String> {
    let cache = media.host.image_dir()?;
    let hash = keep_picture(
        &media.db,
        &cache,
        &finished.bytes,
        finished.size,
        owner.ids.clone(),
    )
    .map_err(|e| format!("The picture was made but could not be stored: {e}"))?;
    let saved = match &owner.target {
        Some(target) => {
            let written = save_image_in(&media.db, &cache, target, &hash).await;
            Some(saved_line(target, written))
        }
        None => None,
    };
    Ok(finished.result(&hash, saved.as_deref()))
}

/// Why the model a call names can't be used. Checked before a task starts,
/// so a model nobody has fails now, not as a task that fails later.
pub fn unknown_model(media: &HeadlessMedia, args: &Value) -> Option<String> {
    let name = args
        .get("model")
        .and_then(Value::as_str)
        .map_or("", str::trim);
    if name.is_empty() {
        return None;
    }
    let all = super::image::read_entries(super::setting(&media.db, "imageModels").as_ref());
    let on: Vec<_> = all.iter().filter(|e| !e.disabled).cloned().collect();
    super::image::named_entry(&all, &on, name).err()
}

/// Where a call's picture goes when it asked for the background and its
/// turn has a chat or session to tell (`canRunInBackground`); `None` when
/// it is made in the turn.
pub fn place(
    media: &HeadlessMedia,
    args: &Value,
    ctx: &ToolExecContext,
) -> Option<(String, BackgroundTasks)> {
    if !super::background::asked(args) {
        return None;
    }
    let (conversation_id, code_session_id) = owner_of(ctx);
    super::background::place(
        &media.host,
        (conversation_id.as_deref(), code_session_id.as_deref()),
    )
}

/// The task's spec (`ImageTaskSpec`): the job, where it saves, and whether
/// the turn's model sees, so the notice shows it the picture.
pub fn spec(job: Value, target: Option<&SaveTarget>, ctx: &ToolExecContext, named: &str) -> Value {
    let (conversation_id, _) = owner_of(ctx);
    let mut spec = json!({
        "job": job,
        "save": target.map(|t| json!({ "path": t.path })),
        "conversationId": conversation_id,
        "visionSupported": ctx.descriptor.as_ref().is_none_or(|d| d.vision),
    });
    if !named.is_empty() {
        spec["named"] = json!(named);
    }
    spec
}

/// Record an `image` task labelled `label` and make the picture in the
/// background with `make`; the start's answer, with the task's card.
pub fn start<W, F>(
    media: &HeadlessMedia,
    ctx: &ToolExecContext,
    (key, tasks): (String, BackgroundTasks),
    (label, spec): (&str, Value),
    target: Option<SaveTarget>,
    make: W,
) -> ToolOutput
where
    W: FnOnce(TaskRun) -> F + Send + 'static,
    F: std::future::Future<Output = Result<Finished, String>> + Send + 'static,
{
    let media = media.clone();
    let owner = Owner {
        ids: owner_of(ctx),
        target,
    };
    let task = super::background::start(
        &tasks,
        TaskKind::Image,
        &key,
        label,
        spec,
        move |run| async move {
            let finished = make(run).await?;
            keep(&media, &owner, &finished).await
        },
    );
    super::background::started_output(&task, started_text(&task.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_reads_as_the_windows() {
        assert_eq!(
            started_text("image-1"),
            "Started in the background (task image-1). You'll get a notification turn here when \
             it finishes, with the picture to place — do NOT poll for it; continue with other \
             work or wrap up."
        );
    }

    #[test]
    fn the_result_has_the_windows_shape() {
        let drawn = Finished::drawn(
            super::super::image::Made {
                bytes: vec![1],
                seed: 7,
                model: "ming".into(),
                served_by: "llama-toolchest at compute2".into(),
                notes: vec!["n".into()],
                cost_usd: None,
            },
            (1024, 768),
            "a fox",
            "Image ready",
        );
        assert_eq!(
            drawn.result("h", Some("Wrote fox.png.")),
            json!({
                "op": "draw", "hash": "h", "width": 1024, "height": 768, "model": "ming",
                "seed": 7, "servedBy": "llama-toolchest at compute2", "alt": "a fox",
                "verb": "Image ready", "notes": ["n"], "saved": "Wrote fox.png."
            })
        );
        let upscaled = Finished {
            op: "upscale",
            bytes: vec![],
            size: (2048, 2048),
            model: None,
            seed: None,
            served_by: "Bundled engine".into(),
            cost_usd: Some(0.04),
            alt: "upscaled picture".into(),
            verb: "Upscaled".into(),
            notes: vec![],
        };
        let r = upscaled.result("u", None);
        assert_eq!(
            (r["model"].clone(), r["seed"].clone()),
            (Value::Null, Value::Null)
        );
        assert_eq!(r["costUsd"], json!(0.04));
        assert_eq!(r["saved"], Value::Null);
    }
}
