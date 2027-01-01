//! What a sequence stage asks, beyond the hosts in [`super::io::RunIo`] and
//! the step marks in [`super::step_marks`]: questions to the user
//! (`askUserQuestion`), and a model turn that judges a picture
//! (`runJobTurn` with a forced tool).
//!
//! [`RunAsk`] is the real one, over a [`PipelineContext`]. Tests use
//! [`fake::FakeAsk`].

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use async_trait::async_trait;
use serde_json::Value;

use super::stage_error::StageError;
use crate::agent::{ChatMessage, ImageUrlPart, MessageContent, MessageContentPart};
use crate::db::StepStats;
use crate::jobs::pipelines::asset_generation::deps::tool_call_args;
use crate::jobs::pipelines::{add_step_stats, step_stats_from_turn, PipelineContext};
use crate::jobs::specs::assets::js_trim;
use crate::prompts::chat::{build_chat_system_prompt, ChatPromptContext};
use crate::sync_util::LockExt;
use crate::tools::delegates::{QuestionImage, QuestionOptionDetail, UserQuestionRequest};
use crate::tools::ToolDefinition;

/// One option of a question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
    pub recommended: bool,
}

impl QuestionOption {
    pub fn new(label: &str, description: &str) -> Self {
        Self {
            label: label.to_string(),
            description: description.to_string(),
            recommended: false,
        }
    }

    /// The same option, marked as the suggested one.
    pub fn recommended(mut self) -> Self {
        self.recommended = true;
        self
    }
}

/// A question a stage asks the user (`UserQuestionRequest`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Question {
    pub question: String,
    /// Markdown under the question.
    pub body: Option<String>,
    pub options: Vec<QuestionOption>,
    /// A picture above the question.
    pub image: Option<QuestionImage>,
}

/// The user's answer (`UserAnswer`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserAnswer {
    /// An offered option, with what they typed beside it.
    Selected { label: String, note: Option<String> },
    /// Their own words instead of an option.
    FreeText(String),
}

impl UserAnswer {
    /// The label picked, or `None` for typed words.
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Selected { label, .. } => Some(label),
            Self::FreeText(_) => None,
        }
    }
}

/// An answer as core's `ask_user` gives it, one string, read back against
/// the labels offered. The window writes a pick as its label, and a note
/// after it as `label\n\nnote` (`coreAnswerText`). Anything else is typed
/// text, so typed text that is exactly a label reads as that pick.
pub fn parse_answer(reply: &str, labels: &[&str]) -> UserAnswer {
    if let Some(label) = labels.iter().find(|l| **l == reply) {
        return UserAnswer::Selected {
            label: label.to_string(),
            note: None,
        };
    }
    for label in labels {
        if let Some(note) = reply
            .strip_prefix(label)
            .and_then(|rest| rest.strip_prefix("\n\n"))
        {
            return UserAnswer::Selected {
                label: label.to_string(),
                note: Some(note.to_string()).filter(|n| !js_trim(n).is_empty()),
            };
        }
    }
    UserAnswer::FreeText(reply.to_string())
}

/// The URL the window shows a cached file at (`imageSrc`, `videoSrc`), for
/// `haruspex-img` or `haruspex-video`; `None` for a hash that isn't one.
pub fn media_url(scheme: &str, hash: &str) -> Option<String> {
    let valid = hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !valid {
        return None;
    }
    Some(if cfg!(any(windows, target_os = "android")) {
        format!("http://{scheme}.localhost/{hash}")
    } else {
        format!("{scheme}://localhost/{hash}")
    })
}

/// A number as `toFixed(1)` writes it: an exact tie rounds up, where Rust's
/// formatting rounds it to even. A tie is exact only for a quarter (0.25,
/// 0.75, 1.25…); 0.15 is a little under, and both write it `0.1`.
pub fn fixed1(x: f64) -> String {
    let tenths = x * 10.0;
    if (x * 4.0).fract() == 0.0 && tenths.fract().abs() == 0.5 {
        let n = tenths.round() as i64;
        let sign = if n < 0 { "-" } else { "" };
        let n = n.unsigned_abs();
        return format!("{sign}{}.{}", n / 10, n % 10);
    }
    format!("{x:.1}")
}

/// What a stage asks the user and the job's model.
#[async_trait]
pub trait StageAsk: Send + Sync {
    /// The job's model can see a picture (`visionSupported`).
    fn vision(&self) -> bool;

    /// Ask the user. A dismissed question is `Cancelled`, and stops the run.
    async fn ask(&self, question: Question) -> Result<UserAnswer, StageError>;

    /// One model turn shown `picture` (a data URL) before `prompt`, that
    /// must call `tool` (`runJobTurn` with `forceFinalTool`). The arguments
    /// of each call to it, in order.
    async fn picture_turn(
        &self,
        kind: &str,
        prompt: String,
        picture: &str,
        tool: ToolDefinition,
    ) -> Result<Vec<Value>, StageError>;
}

/// [`StageAsk`] over a run's [`PipelineContext`]. What its turns spend adds
/// up here, for the run to put on a step with [`RunAsk::take_stats`].
pub struct RunAsk<'a> {
    ctx: &'a PipelineContext,
    system: String,
    count: AtomicU32,
    stats: Mutex<Option<StepStats>>,
}

impl<'a> RunAsk<'a> {
    /// Each turn has the chat system prompt, as a window job turn without
    /// its own system prompt has.
    pub fn new(ctx: &'a PipelineContext) -> Self {
        let system = build_chat_system_prompt(&ChatPromptContext {
            tier: ctx.descriptor.capability_tier,
            workdir: ctx.workdir.as_ref().map(|p| p.display().to_string()),
            deferred_families: ctx.core.tools.deferred_families().into_iter().collect(),
            defer: None,
            lean_section: None,
            skills_section: None,
            custom_instructions: None,
        });
        Self {
            ctx,
            system,
            count: AtomicU32::new(0),
            stats: Mutex::new(None),
        }
    }

    /// What the turns spent since the last call, or `None` when none ran.
    pub fn take_stats(&self) -> Option<StepStats> {
        self.stats.lock_or_recover().take()
    }

    fn add_stats(&self, turn: StepStats) {
        let mut sum = self.stats.lock_or_recover();
        *sum = Some(match sum.as_ref() {
            Some(s) => add_step_stats(s, &turn),
            None => turn,
        });
    }
}

#[async_trait]
impl StageAsk for RunAsk<'_> {
    fn vision(&self) -> bool {
        self.ctx.descriptor.vision
    }

    async fn ask(&self, question: Question) -> Result<UserAnswer, StageError> {
        if self.ctx.cancel.is_cancelled() {
            return Err(StageError::Cancelled);
        }
        let labels: Vec<String> = question.options.iter().map(|o| o.label.clone()).collect();
        let asked = self
            .ctx
            .interaction
            .ask_user(
                UserQuestionRequest {
                    session_id: format!("job-{}-run-{}", self.ctx.job.id, self.ctx.run_id),
                    question: question.question,
                    options: labels.clone(),
                    multi_select: false,
                    option_details: question
                        .options
                        .into_iter()
                        .map(|o| QuestionOptionDetail {
                            label: o.label,
                            description: Some(o.description).filter(|d| !d.is_empty()),
                            recommended: o.recommended,
                        })
                        .collect(),
                    image: question.image,
                    body: question.body,
                    ..Default::default()
                },
                self.ctx.cancel.clone(),
            )
            .await;
        if self.ctx.cancel.is_cancelled() {
            return Err(StageError::Cancelled);
        }
        match asked {
            Ok(reply) => {
                let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                Ok(parse_answer(&reply, &labels))
            }
            Err(e) => {
                let lower = e.to_ascii_lowercase();
                if lower.contains("abort") || lower.contains("cancel") {
                    // Dismissing the question stops the run, as it stops a turn.
                    self.ctx.cancel.cancel();
                    Err(StageError::Cancelled)
                } else {
                    Err(StageError::Failed(format!(
                        "The run stopped because a question could not be asked: {e}"
                    )))
                }
            }
        }
    }

    async fn picture_turn(
        &self,
        kind: &str,
        prompt: String,
        picture: &str,
        tool: ToolDefinition,
    ) -> Result<Vec<Value>, StageError> {
        if self.ctx.cancel.is_cancelled() {
            return Err(StageError::Cancelled);
        }
        let tag = format!("{kind}-{}", self.count.fetch_add(1, Ordering::SeqCst));
        let name = tool.function.name.clone();
        let mut cfg = self.ctx.turn_config(&tag);
        cfg.max_iterations = Some(1);
        cfg.force_final_tool = Some(name.clone());
        cfg.override_tools = Some(vec![tool]);
        let image = MessageContentPart::ImageUrl {
            image_url: ImageUrlPart {
                url: picture.to_string(),
            },
        };
        let messages = vec![
            ChatMessage::system(self.system.clone()),
            ChatMessage::user(MessageContent::Parts(vec![image])),
            ChatMessage::user(prompt),
        ];
        let started = Instant::now();
        let res = self
            .ctx
            .core
            .run_agent_turn(
                cfg,
                messages,
                self.ctx.interaction.clone(),
                None,
                self.ctx.cancel.clone(),
            )
            .await;
        if self.ctx.cancel.is_cancelled() {
            return Err(StageError::Cancelled);
        }
        let res = res.map_err(|e| StageError::Failed(e.to_string()))?;
        self.add_stats(step_stats_from_turn(
            &res,
            started.elapsed().as_millis() as i64,
        ));
        Ok(tool_call_args(&res, &name))
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! Questions and turns that are recorded, and answered from a script.

    use std::collections::VecDeque;

    use super::*;

    /// One picture turn as the fake saw it.
    #[derive(Clone, Debug)]
    pub struct SeenTurn {
        pub kind: String,
        pub prompt: String,
        pub picture: String,
        pub tool: String,
    }

    #[derive(Default)]
    pub struct FakeAsk {
        pub vision: bool,
        pub questions: Mutex<Vec<Question>>,
        /// The answers, in order; past them a question is dismissed.
        pub answers: Mutex<VecDeque<UserAnswer>>,
        pub turns: Mutex<Vec<SeenTurn>>,
        /// What each picture turn calls its tool with; past them, nothing.
        pub verdicts: Mutex<VecDeque<Value>>,
    }

    impl FakeAsk {
        pub fn answering(answers: Vec<UserAnswer>) -> Self {
            Self {
                answers: Mutex::new(answers.into()),
                ..Self::default()
            }
        }

        pub fn asked(&self) -> Vec<Question> {
            self.questions.lock_or_recover().clone()
        }
    }

    /// An image host that draws with `FakeImages`, can edit when its caps
    /// say so, and keeps every picture it is given under `f…f`.
    pub struct FakePictures {
        pub inner: crate::jobs::pipelines::asset_generation::deps::fake_images::FakeImages,
        /// Each picture kept: its bytes, width and height.
        pub stored: Mutex<Vec<(Vec<u8>, u32, u32)>>,
    }

    impl FakePictures {
        pub fn new(
            inner: crate::jobs::pipelines::asset_generation::deps::fake_images::FakeImages,
        ) -> Self {
            Self {
                inner,
                stored: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl crate::job_images::JobImageHost for FakePictures {
        fn drawing_model(&self) -> Option<crate::job_images::DrawingModel> {
            Some(crate::job_images::DrawingModel::default())
        }

        async fn capabilities(&self) -> crate::job_images::ImageCapabilities {
            self.inner.capabilities().await
        }

        async fn generate(
            &self,
            request: &crate::job_images::ImageRequest,
            cancel: &crate::inference::CancellationToken,
        ) -> Result<crate::job_images::ImageResult, crate::job_images::ImageError> {
            self.inner.generate(request, cancel).await
        }

        async fn can_edit(&self) -> bool {
            self.inner.caps.edit
        }

        async fn store_image(&self, png: &[u8], width: u32, height: u32) -> Option<String> {
            self.stored
                .lock_or_recover()
                .push((png.to_vec(), width, height));
            Some("f".repeat(64))
        }
    }

    pub fn selected(label: &str) -> UserAnswer {
        UserAnswer::Selected {
            label: label.into(),
            note: None,
        }
    }

    pub fn noted(label: &str, note: &str) -> UserAnswer {
        UserAnswer::Selected {
            label: label.into(),
            note: Some(note.into()),
        }
    }

    pub fn typed(text: &str) -> UserAnswer {
        UserAnswer::FreeText(text.into())
    }

    #[async_trait]
    impl StageAsk for FakeAsk {
        fn vision(&self) -> bool {
            self.vision
        }

        async fn ask(&self, question: Question) -> Result<UserAnswer, StageError> {
            self.questions.lock_or_recover().push(question);
            self.answers
                .lock_or_recover()
                .pop_front()
                .ok_or(StageError::Cancelled)
        }

        async fn picture_turn(
            &self,
            kind: &str,
            prompt: String,
            picture: &str,
            tool: ToolDefinition,
        ) -> Result<Vec<Value>, StageError> {
            self.turns.lock_or_recover().push(SeenTurn {
                kind: kind.into(),
                prompt,
                picture: picture.into(),
                tool: tool.function.name,
            });
            Ok(self
                .verdicts
                .lock_or_recover()
                .pop_front()
                .into_iter()
                .collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_reads_back_as_the_window_wrote_it() {
        let labels = ["Continue", "Redo it", "Stop"];
        assert_eq!(
            parse_answer("Continue", &labels),
            UserAnswer::Selected {
                label: "Continue".into(),
                note: None
            }
        );
        assert_eq!(
            parse_answer("Redo it\n\nmore snow falling", &labels),
            UserAnswer::Selected {
                label: "Redo it".into(),
                note: Some("more snow falling".into())
            }
        );
        assert_eq!(
            parse_answer("the fox walks slower", &labels),
            UserAnswer::FreeText("the fox walks slower".into())
        );
        assert_eq!(
            parse_answer("Stopping now", &labels),
            UserAnswer::FreeText("Stopping now".into())
        );
    }

    #[test]
    fn media_urls_and_numbers_are_the_window_s() {
        let hash = "a".repeat(64);
        let url = media_url("haruspex-video", &hash).unwrap();
        assert!(url.ends_with(&format!("/{hash}")) && url.contains("haruspex-video"));
        assert_eq!(media_url("haruspex-img", "abc"), None);
        assert_eq!(fixed1(0.25), "0.3");
        assert_eq!(fixed1(0.15), "0.1");
        assert_eq!(fixed1(5.041), "5.0");
        assert_eq!(fixed1(10.0), "10.0");
    }
}
