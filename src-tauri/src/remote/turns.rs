//! Guest turns, run by `haruspex-core`.
//!
//! The server accepts a prompt and owns the socket ([`super::server`]), and the
//! relay holds what each guest's page shows ([`super::relay`]). This is what
//! runs the turn between them: a Chat turn in core, on the guest's own
//! conversation, with progress read off core's event bus and written to the
//! relay. No window takes part, so guests are answered with the app in the
//! tray.
//!
//! A remote user is a guest on someone else's machine, and the turn says so:
//! web tools only, no working folder, nothing remembered, and a question the
//! model asks goes to the guest's own screen.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use haruspex_core::chat::{ChatSendTurnRequest, ChatTurnService};
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::CancellationToken;
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, InteractionDelegate, UserQuestionRequest,
};
use haruspex_core::HaruspexCore;
use serde::Serialize;
use tokio::sync::oneshot;

use super::relay::{
    Answer, PromptRequest, Question, QuestionOption, Relay, Step, StepStatus, TurnStatus,
};
use super::server::{BoxFuture, Host};
use crate::sync_util::LockExt;

/// The entire toolset a guest gets. Reading or writing the host's disk, running
/// commands and driving its shell are all absent — not because the model would
/// misuse them, but because the person typing is not the person who owns the
/// machine, and no phrasing of a prompt should be able to change that.
pub const GUEST_TOOLS: &[&str] = &[
    "web_search",
    "fetch_url",
    "research_url",
    // Safe because the question goes to the guest, not to a dialog on the
    // host's screen. Without it the model has to guess what an ambiguous
    // question meant, which is exactly the case a clarifying question is for.
    "ask_user_question",
    // The user guide.
    "haruspex_docs",
];

/// How long a question waits before the turn gives up on it.
///
/// The turn holds an inference slot while parked, so a guest who wanders off
/// would otherwise keep the host's GPU reserved for an answer that is not
/// coming. Long enough to read the question and think; short enough that a
/// forgotten tab is not a lock.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(3 * 60);

/// What the model is told when nobody answered, so an unanswered question
/// becomes "carry on with your best guess" rather than a dead turn.
const NO_ANSWER: &str = "No answer — please continue with your best judgement.";

/// How often the owner's panel is sent an answer that is still being written.
const ACTIVITY_INTERVAL: Duration = Duration::from_millis(250);

/// Longest guest-supplied name kept in a title, and the name when there is none.
const MAX_LABEL_CHARS: usize = 40;
const DEFAULT_LABEL: &str = "Guest";
/// Matches the local chat's own title length, so the sidebar stays uniform.
const MAX_TITLE_CHARS: usize = 50;

/// A guest's conversation. The id comes from the session, not from chance, so
/// a guest who reloads, or comes back after the app restarted, continues
/// where they left off.
pub fn conversation_id_for(session_id: &str) -> String {
    format!("remote-{session_id}")
}

/// Names the thread the way the local chat names its own, after the first
/// thing asked, with the guest's name in front. The name is guest-supplied
/// text: bounded, stripped of control characters, and never trusted to be
/// there.
pub fn title_for(label: Option<&str>, first_message: &str) -> String {
    let name: String = label
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_LABEL_CHARS)
        .collect();
    let name = name.trim();
    let name = if name.is_empty() { DEFAULT_LABEL } else { name };
    let summary: String = first_message
        .chars()
        .take(MAX_TITLE_CHARS)
        .map(|c| if c == '\n' { ' ' } else { c })
        .collect();
    match summary.trim() {
        "" => format!("{name}: new chat"),
        summary => format!("{name}: {summary}"),
    }
}

/// A tool call as a guest reads it: "Searching the web for X", not
/// `web_search({query: X})`. `detail` is core's short form of the call: the
/// query, or the address.
fn describe_step(tool: &str, detail: Option<&str>) -> String {
    let detail = detail
        .map(str::trim)
        .filter(|d| !d.is_empty() && *d != tool);
    let host = detail.and_then(|d| {
        url::Url::parse(d)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
    });
    match (tool, detail, host) {
        ("web_search", Some(query), _) => format!("Searching the web for “{query}”"),
        ("web_search", None, _) => "Searching the web".into(),
        ("fetch_url", _, Some(host)) => format!("Reading {host}"),
        ("fetch_url", _, None) => "Reading a page".into(),
        ("research_url", _, Some(host)) => format!("Researching {host}"),
        ("research_url", _, None) => "Researching a page".into(),
        ("ask_user_question", _, _) => "Asking you a question".into(),
        _ => "Working".into(),
    }
}

/// What the owner's Settings → Guest chat panel is told about a guest's turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GuestActivity {
    /// A guest asked something. `conversation_id` and `title` are the thread
    /// it was saved to, for the sidebar.
    Prompt {
        session_id: String,
        label: Option<String>,
        prompt: String,
        conversation_id: String,
        title: String,
    },
    /// The model started on it.
    Admitted { session_id: String },
    /// The answer so far.
    Answer { session_id: String, text: String },
    /// The turn ended, with what it wrote or why it failed.
    Finished {
        session_id: String,
        failed: bool,
        text: String,
    },
}

/// What guest turns need from the app around them. A trait so the turns can
/// be tested without one.
pub trait GuestSurface: Send + Sync + 'static {
    /// Make sure the speech engine is running, starting it if not.
    fn ensure_speech(&self) -> BoxFuture<Result<(), String>>;
    /// Tell the owner's window, if there is one.
    fn activity(&self, activity: GuestActivity);
}

/// A question a guest has not answered yet.
struct PendingQuestion {
    id: String,
    answer: oneshot::Sender<Answer>,
}

/// One turn that is running.
struct LiveTurn {
    conversation_id: String,
    cancelled: Arc<AtomicBool>,
    question: Option<PendingQuestion>,
}

type LiveTurns = Arc<Mutex<HashMap<String, LiveTurn>>>;

/// Runs guest turns in core. The guest server's [`Host`].
pub struct GuestTurns {
    core: Arc<HaruspexCore>,
    chat: Arc<ChatTurnService>,
    relay: Arc<Relay>,
    surface: Arc<dyn GuestSurface>,
    /// By the relay's turn id.
    live: LiveTurns,
    question_counter: Arc<AtomicU64>,
}

impl GuestTurns {
    pub fn new(
        core: Arc<HaruspexCore>,
        chat: Arc<ChatTurnService>,
        relay: Arc<Relay>,
        surface: Arc<dyn GuestSurface>,
    ) -> Self {
        Self {
            core,
            chat,
            relay,
            surface,
            live: Arc::new(Mutex::new(HashMap::new())),
            question_counter: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl Host for GuestTurns {
    fn dispatch(&self, request: PromptRequest) -> Result<(), String> {
        let conversation_id = conversation_id_for(&request.session_id);
        let title = title_for(request.client_label.as_deref(), &request.message);
        // An ordinary conversation row, so the owner sees the thread in their
        // own sidebar. Creation is idempotent: later turns do not rename it.
        self.core.db.create_conversation(&conversation_id, &title)?;
        // Guest threads are never remembered, and the owner's memories are
        // never recalled into one. Set on every turn, since the row may be
        // older than this build.
        self.core.db.set_memory_enabled(&conversation_id, false)?;

        let cancelled = Arc::new(AtomicBool::new(false));
        self.live.lock_or_recover().insert(
            request.turn_id.clone(),
            LiveTurn {
                conversation_id: conversation_id.clone(),
                cancelled: cancelled.clone(),
                question: None,
            },
        );
        self.surface.activity(GuestActivity::Prompt {
            session_id: request.session_id.clone(),
            label: request.client_label.clone(),
            prompt: request.message.clone(),
            conversation_id: conversation_id.clone(),
            title,
        });

        // Subscribed before the turn starts, so none of its events are missed.
        let events = self.core.events.subscribe();
        let interaction = Arc::new(GuestInteraction {
            relay: self.relay.clone(),
            turn_id: request.turn_id.clone(),
            live: self.live.clone(),
            counter: self.question_counter.clone(),
        });
        let started = self.chat.send_turn_reporting(
            ChatSendTurnRequest {
                conversation_id: conversation_id.clone(),
                content: request.message.clone(),
                // There is no guest working folder and never will be.
                workdir: None,
                thinking_enabled: None,
                reasoning_effort: None,
                custom_instructions: None,
                images: None,
                max_iterations: None,
                deep_research: None,
            },
            interaction,
            GUEST_TOOLS.iter().map(|tool| tool.to_string()).collect(),
        );
        let (ack, outcome) = match started {
            Ok(started) => started,
            Err(e) => {
                self.live.lock_or_recover().remove(&request.turn_id);
                return Err(e);
            }
        };

        let run = RunningTurn {
            core: self.core.clone(),
            relay: self.relay.clone(),
            surface: self.surface.clone(),
            live: self.live.clone(),
            session_id: request.session_id,
            turn_id: request.turn_id,
            conversation_id,
            core_turn_id: ack.turn_id,
            cancelled,
        };
        tokio::spawn(run.follow(events, outcome));
        Ok(())
    }

    fn cancel(&self, turn_id: &str) {
        let conversation_id = {
            let live = self.live.lock_or_recover();
            let Some(turn) = live.get(turn_id) else {
                return;
            };
            turn.cancelled.store(true, Ordering::SeqCst);
            turn.conversation_id.clone()
        };
        self.chat.cancel_turn(&conversation_id);
    }

    fn answer(&self, turn_id: &str, answer: &Answer) {
        let pending = {
            let mut live = self.live.lock_or_recover();
            let Some(turn) = live.get_mut(turn_id) else {
                return;
            };
            match &turn.question {
                Some(q) if q.id == answer.question_id => turn.question.take(),
                // A late answer to a question the turn has moved on from.
                _ => None,
            }
        };
        if let Some(pending) = pending {
            let _ = pending.answer.send(answer.clone());
        }
    }

    fn ensure_speech(&self) -> BoxFuture<Result<(), String>> {
        self.surface.ensure_speech()
    }
}

/// A turn core is running, followed to its end.
struct RunningTurn {
    core: Arc<HaruspexCore>,
    relay: Arc<Relay>,
    surface: Arc<dyn GuestSurface>,
    live: LiveTurns,
    session_id: String,
    /// The relay's id for the turn, which the guest's page knows it by.
    turn_id: String,
    conversation_id: String,
    /// Core's id for it, which its events carry.
    core_turn_id: String,
    cancelled: Arc<AtomicBool>,
}

impl RunningTurn {
    async fn follow(
        self,
        mut events: haruspex_core::events::EventReceiver,
        mut outcome: oneshot::Receiver<haruspex_core::chat::TurnOutcome>,
    ) {
        // The text of the round being written. A round that ends in tool calls
        // may have said something first; the next round starts over.
        let mut text = String::new();
        let mut running = false;
        let mut events_open = true;
        let mut last_activity = Instant::now() - ACTIVITY_INTERVAL;
        let ended = loop {
            tokio::select! {
                // Events first: core publishes a turn's last events before it
                // reports the outcome, and a turn that ends quickly has both
                // waiting. Taking the outcome first would drop what the guest
                // was about to be shown.
                biased;
                event = events.recv(), if events_open => {
                    let Some(event) = event else {
                        // The bus is gone. The turn's end still arrives above.
                        events_open = false;
                        continue;
                    };
                    if !self.is_ours(&event.event) {
                        continue;
                    }
                    if !running && shows_the_model_working(&event.event) {
                        running = true;
                        let _ = self.relay.set_status(&self.turn_id, TurnStatus::Running);
                        self.surface.activity(GuestActivity::Admitted {
                            session_id: self.session_id.clone(),
                        });
                    }
                    match event.event {
                        CoreEvent::ToolRoundStart { round, .. } if round > 1 => text.clear(),
                        CoreEvent::TokenDelta { delta, .. } => {
                            text.push_str(&delta);
                            // A delta for a turn that has ended is dropped by the relay.
                            let _ = self.relay.push_text(&self.turn_id, &text);
                            if last_activity.elapsed() >= ACTIVITY_INTERVAL {
                                last_activity = Instant::now();
                                self.surface.activity(GuestActivity::Answer {
                                    session_id: self.session_id.clone(),
                                    text: text.clone(),
                                });
                            }
                        }
                        CoreEvent::ToolStep { step_id, tool_name, status, label, .. } => {
                            let status = match status.as_str() {
                                "running" => Some(StepStatus::Running),
                                "done" => Some(StepStatus::Done),
                                "error" => Some(StepStatus::Failed),
                                // Progress inside a step changes nothing a guest sees.
                                _ => None,
                            };
                            if let Some(status) = status {
                                let _ = self.relay.push_step(&self.turn_id, Step {
                                    id: step_id,
                                    label: describe_step(&tool_name, label.as_deref()),
                                    status,
                                });
                            }
                        }
                        _ => {}
                    }
                }
                ended = &mut outcome => break ended,
            }
        };
        self.live.lock_or_recover().remove(&self.turn_id);

        let (failed, shown) = match ended {
            Ok(Ok(answer)) => (false, answer),
            // A stopped turn keeps what it had written, in the thread as well
            // as on screen. Throwing away a half-finished answer the guest was
            // already reading would be the worse outcome, and a history
            // without it would make the next turn incoherent.
            _ if self.cancelled.load(Ordering::SeqCst) => {
                if !text.is_empty() {
                    if let Err(e) = self.core.db.save_message(
                        &self.conversation_id,
                        "assistant",
                        &text,
                        None,
                        None,
                        None,
                    ) {
                        log::warn!("[remote] could not keep a stopped answer: {e}");
                    }
                }
                (false, text)
            }
            Ok(Err(message)) => (true, message),
            Err(_) => (true, "the turn ended without an answer".to_string()),
        };
        let _ = if failed {
            self.relay.fail(&self.turn_id, shown.clone())
        } else {
            self.relay.finish(&self.turn_id, shown.clone())
        };
        self.surface.activity(GuestActivity::Finished {
            session_id: self.session_id,
            failed,
            text: shown,
        });
    }

    /// Whether `event` belongs to this turn.
    fn is_ours(&self, event: &CoreEvent) -> bool {
        match event {
            CoreEvent::TokenDelta {
                session_id,
                turn_id,
                ..
            }
            | CoreEvent::ReasoningDelta {
                session_id,
                turn_id,
                ..
            }
            | CoreEvent::ToolRoundStart {
                session_id,
                turn_id,
                ..
            }
            | CoreEvent::ToolStep {
                session_id,
                turn_id,
                ..
            } => *session_id == self.conversation_id && *turn_id == self.core_turn_id,
            _ => false,
        }
    }
}

/// Whether `event` means the model has the turn. Until one arrives, the guest
/// is told the turn is waiting, which is what makes sharing the model with
/// the person at the keyboard legible instead of looking like a hang.
fn shows_the_model_working(event: &CoreEvent) -> bool {
    matches!(
        event,
        CoreEvent::TokenDelta { .. }
            | CoreEvent::ReasoningDelta { .. }
            | CoreEvent::ToolStep { .. }
    )
}

/// Where a guest turn's questions go: the guest's own screen. Nobody at this
/// computer can answer for them, and nothing a guest's turn does needs the
/// owner's approval, since it has no tool that would ask for one.
struct GuestInteraction {
    relay: Arc<Relay>,
    turn_id: String,
    live: LiveTurns,
    counter: Arc<AtomicU64>,
}

#[async_trait]
impl InteractionDelegate for GuestInteraction {
    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let id = format!(
            "{}:q{}",
            self.turn_id,
            self.counter.fetch_add(1, Ordering::Relaxed) + 1
        );
        let (answer, answered) = oneshot::channel();
        {
            let mut live = self.live.lock_or_recover();
            let Some(turn) = live.get_mut(&self.turn_id) else {
                return Ok(NO_ANSWER.into());
            };
            turn.question = Some(PendingQuestion {
                id: id.clone(),
                answer,
            });
        }
        let asked = self.relay.ask(
            &self.turn_id,
            Question {
                id,
                question: req.question,
                options: req
                    .options
                    .into_iter()
                    .map(|label| QuestionOption {
                        label,
                        description: None,
                        recommended: false,
                    })
                    .collect(),
                allow_multiple: req.multi_select,
            },
        );
        let answer = match asked {
            Ok(()) => tokio::select! {
                answer = answered => answer.ok(),
                _ = tokio::time::sleep(ANSWER_TIMEOUT) => None,
                _ = cancel.cancelled() => None,
            },
            Err(_) => None,
        };
        if let Some(turn) = self.live.lock_or_recover().get_mut(&self.turn_id) {
            turn.question = None;
        }
        let _ = self.relay.clear_question(&self.turn_id);

        Ok(match answer {
            Some(Answer {
                text: Some(text), ..
            }) if !text.trim().is_empty() => text,
            Some(Answer { labels, .. }) if !labels.is_empty() => labels.join(", "),
            _ => NO_ANSWER.into(),
        })
    }

    async fn request_approval(
        &self,
        _req: ApprovalRequest,
        _cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Denied {
            reason: Some("A guest's turn cannot be given approval".into()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::relay::RemoteEvent;
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use axum::{Json, Router};
    use haruspex_core::db::Database;
    use haruspex_core::inference::{
        BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
    };
    use haruspex_core::HaruspexCoreConfig;
    use serde_json::{json, Value};
    use tokio::sync::broadcast::Receiver;

    /// What the fake model was sent, newest last.
    type Requests = Arc<Mutex<Vec<Value>>>;

    fn sse(deltas: &[Value], finish: &str) -> String {
        let mut out: String = deltas
            .iter()
            .map(|delta| {
                format!(
                    "data: {}\n\n",
                    json!({ "choices": [{ "delta": delta, "finish_reason": null }] })
                )
            })
            .collect();
        out.push_str(&format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({ "choices": [{ "delta": {}, "finish_reason": finish }] })
        ));
        out
    }

    fn tool_call(name: &str, arguments: Value) -> Value {
        json!({ "tool_calls": [{
            "index": 0,
            "id": "call-1",
            "type": "function",
            "function": { "name": name, "arguments": arguments.to_string() }
        }] })
    }

    /// A model that plays a script chosen by the guest's first message:
    /// `ask` asks a question and then repeats the answer, `rm` tries a tool a
    /// guest has not got, `slow` never finishes, anything else is answered in
    /// two pieces.
    async fn fake_model(
        State(requests): State<Requests>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        requests.lock().unwrap().push(body.clone());
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        let last = messages.last().cloned().unwrap_or(Value::Null);
        let first_user = messages
            .iter()
            .find(|m| m["role"] == "user")
            .and_then(|m| m["content"].as_str())
            .unwrap_or("")
            .to_string();
        let after_tool = last["role"] == "tool";
        let reply = match (first_user.as_str(), after_tool) {
            ("slow", _) => {
                tokio::time::sleep(Duration::from_secs(60)).await;
                sse(&[], "stop")
            }
            ("ask", false) => sse(
                &[tool_call(
                    "ask_user_question",
                    json!({ "question": "Which one?", "options": ["Red", "Blue"] }),
                )],
                "tool_calls",
            ),
            ("rm", false) => sse(
                &[tool_call("run_command", json!({ "command": "rm -rf ~" }))],
                "tool_calls",
            ),
            (_, true) => sse(
                &[
                    json!({ "content": format!("Tool said: {}", last["content"].as_str().unwrap_or("")) }),
                ],
                "stop",
            ),
            _ => sse(
                &[
                    json!({ "content": "Hello " }),
                    json!({ "content": "there." }),
                ],
                "stop",
            ),
        };
        (
            StatusCode::OK,
            [("content-type", "text/event-stream")],
            reply,
        )
    }

    #[derive(Default)]
    struct RecordingSurface {
        seen: Mutex<Vec<GuestActivity>>,
    }

    impl GuestSurface for RecordingSurface {
        fn ensure_speech(&self) -> BoxFuture<Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
        fn activity(&self, activity: GuestActivity) {
            self.seen.lock().unwrap().push(activity);
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        core: Arc<HaruspexCore>,
        relay: Arc<Relay>,
        turns: GuestTurns,
        surface: Arc<RecordingSurface>,
        requests: Requests,
    }

    async fn fixture() -> Fixture {
        let requests: Requests = Arc::default();
        let app = Router::new()
            .route("/v1/chat/completions", post(fake_model))
            .with_state(requests.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("guest.db")).unwrap());
        let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
            db,
            dir.path().join("models"),
        )));
        let chat = Arc::new(ChatTurnService::new(core.clone()));
        chat.set_test_descriptor(Some(BackendDescriptor {
            kind: BackendKind::Remote,
            capability_tier: ModelCapabilityTier::Medium,
            base_url,
            api_key: None,
            api_key_error: None,
            model_id: "fake".into(),
            calibration_key: Some("fake".into()),
            context_size: 32_768,
            vision: false,
            qwen_tuning: false,
            sampling_family: None,
            discovered_sampling: None,
            reasoning_mode: ReasoningMode::None,
            reasoning_supported: false,
            reasoning_effort: None,
            allow_parallel: true,
            parallel_slots: Some(4),
            lane_model: None,
        }));
        let relay = Arc::new(Relay::new());
        let surface = Arc::new(RecordingSurface::default());
        let turns = GuestTurns::new(core.clone(), chat, relay.clone(), surface.clone());
        Fixture {
            _dir: dir,
            core,
            relay,
            turns,
            surface,
            requests,
        }
    }

    impl Fixture {
        /// A guest sends `message`: returns their stream and the turn's id.
        fn send(&self, session: &str, message: &str) -> (Receiver<RemoteEvent>, String) {
            let (stream, _) = self.relay.subscribe(session).unwrap();
            let request = self
                .relay
                .begin_turn(session, message.to_string(), Some("Dave".into()))
                .unwrap();
            let turn_id = request.turn_id.clone();
            self.turns.dispatch(request).unwrap();
            (stream, turn_id)
        }
    }

    /// Read `stream` until `wanted` picks an event out of it.
    async fn until<T>(
        stream: &mut Receiver<RemoteEvent>,
        mut wanted: impl FnMut(&RemoteEvent) -> Option<T>,
    ) -> T {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let event = stream.recv().await.expect("the guest's stream");
                if let Some(found) = wanted(&event) {
                    return found;
                }
            }
        })
        .await
        .expect("the event arrives")
    }

    fn done(event: &RemoteEvent) -> Option<(TurnStatus, String)> {
        let v = serde_json::to_value(event).unwrap();
        match v["type"].as_str() {
            Some("done") => Some((TurnStatus::Done, v["text"].as_str().unwrap_or("").into())),
            Some("error") => Some((
                TurnStatus::Failed,
                v["message"].as_str().unwrap_or("").into(),
            )),
            _ => None,
        }
    }

    #[tokio::test]
    async fn a_guests_message_is_answered_and_kept_as_their_own_thread() {
        let f = fixture().await;
        let (mut stream, _) = f.send("s1", "hi");
        let (status, text) = until(&mut stream, done).await;
        assert_eq!((status, text.as_str()), (TurnStatus::Done, "Hello there."));

        let thread = f.core.db.get_conversation("remote-s1").unwrap();
        assert_eq!(thread.title, "Dave: hi");
        let said: Vec<(&str, &str)> = thread
            .messages
            .iter()
            .map(|m| (m.role.as_str(), m.content.as_str()))
            .collect();
        assert_eq!(said, [("user", "hi"), ("assistant", "Hello there.")]);
        // Nothing a guest says is remembered, and nothing of the owner's is recalled.
        assert!(
            !f.core
                .db
                .get_memory_cursor("remote-s1")
                .unwrap()
                .memory_enabled
        );

        let seen = f.surface.seen.lock().unwrap();
        assert!(matches!(&seen[0], GuestActivity::Prompt { title, .. } if title == "Dave: hi"));
        assert!(seen.contains(&GuestActivity::Admitted {
            session_id: "s1".into()
        }));
        assert_eq!(
            seen.last(),
            Some(&GuestActivity::Finished {
                session_id: "s1".into(),
                failed: false,
                text: "Hello there.".into()
            })
        );
    }

    #[tokio::test]
    async fn a_guest_is_offered_web_tools_only_and_cannot_call_another() {
        let f = fixture().await;
        let (mut stream, _) = f.send("s1", "rm");
        let (status, text) = until(&mut stream, done).await;
        assert_eq!(status, TurnStatus::Done);
        assert!(text.contains("not permitted"), "{text}");

        let requests = f.requests.lock().unwrap();
        let mut offered: Vec<&str> = requests[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .collect();
        offered.sort_unstable();
        let mut expected = GUEST_TOOLS.to_vec();
        expected.sort_unstable();
        assert_eq!(offered, expected);
        // A guest's turn is told about its own tools, and not about the
        // owner's skills, notebooks or files.
        let system = requests[0]["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("`web_search`"), "{system}");
        for absent in ["load_skill", "notebook_create", "fs_write_document"] {
            assert!(!system.contains(absent), "{absent} in: {system}");
        }
    }

    #[tokio::test]
    async fn the_models_question_goes_to_the_guest_and_their_answer_comes_back() {
        let f = fixture().await;
        let (mut stream, turn_id) = f.send("s1", "ask");
        let question_id = until(&mut stream, |event| {
            let v = serde_json::to_value(event).unwrap();
            (v["type"] == "question").then(|| v["question"]["id"].as_str().unwrap().to_string())
        })
        .await;

        // A stale answer, to a question the turn never asked, changes nothing.
        f.turns.answer(
            &turn_id,
            &Answer {
                question_id: "someone-else".into(),
                labels: vec!["Red".into()],
                text: None,
            },
        );
        let answer = Answer {
            question_id,
            labels: vec!["Blue".into()],
            text: None,
        };
        f.relay.answer("s1", &answer).unwrap();
        f.turns.answer(&turn_id, &answer);

        let (status, text) = until(&mut stream, done).await;
        assert_eq!(
            (status, text.as_str()),
            (TurnStatus::Done, "Tool said: Blue")
        );
    }

    #[tokio::test]
    async fn stopping_a_turn_ends_it_for_the_guest() {
        let f = fixture().await;
        let (mut stream, turn_id) = f.send("s1", "slow");
        // Let the turn reach the model.
        tokio::time::timeout(Duration::from_secs(10), async {
            while f.requests.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        f.turns.cancel(&turn_id);
        let (status, text) = until(&mut stream, done).await;
        assert_eq!((status, text.as_str()), (TurnStatus::Done, ""));
        // And the guest can ask again.
        assert!(f.relay.begin_turn("s1", "hi".into(), None).is_ok());
    }

    #[test]
    fn a_thread_is_named_after_the_guest_and_what_they_first_asked() {
        assert_eq!(
            title_for(Some("Dave"), "what is rust?"),
            "Dave: what is rust?"
        );
        assert_eq!(title_for(None, ""), "Guest: new chat");
        assert_eq!(title_for(Some("  \u{7}  "), "hi\nthere"), "Guest: hi there");
        let long = "x".repeat(80);
        assert_eq!(
            title_for(Some(&long), "q"),
            format!("{}: q", "x".repeat(40))
        );
        assert_eq!(
            title_for(Some("A"), &long),
            format!("A: {}", "x".repeat(50))
        );
    }

    #[test]
    fn a_tool_call_reads_as_what_it_is_doing() {
        assert_eq!(
            describe_step("web_search", Some("rust async")),
            "Searching the web for “rust async”"
        );
        assert_eq!(describe_step("web_search", None), "Searching the web");
        assert_eq!(
            describe_step("fetch_url", Some("https://docs.rs/tokio/latest")),
            "Reading docs.rs"
        );
        assert_eq!(
            describe_step("research_url", Some("not a url")),
            "Researching a page"
        );
        assert_eq!(
            describe_step("ask_user_question", None),
            "Asking you a question"
        );
        assert_eq!(
            describe_step("haruspex_docs", Some("haruspex_docs")),
            "Working"
        );
    }
}
