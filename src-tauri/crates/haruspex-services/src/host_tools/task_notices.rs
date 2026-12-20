//! Background tasks' notice turns, given by core. When a chat's or Code
//! session's background task ends (a render, a picture, a song, a clip),
//! its owner is promised a turn saying how it went. [`TaskNoticer`] keeps
//! that promise: it looks at the task registry every few seconds and, for
//! each owner with ended tasks it hasn't heard of and no turn running, has
//! core run the notice turn as the user whose turn started the task, held
//! to that turn's tools and command reach (`TurnPolicy`, kept in the task's
//! spec). Core saves the turn into the chat or session, so every device
//! that has it open sees the turn; no device takes the notice, so none
//! misses it and none gets it twice.
//!
//! A turn that can't run (no model is up) is tried again, a few times with
//! a longer wait each time, then given up on with a warning in the log; the
//! task's card still shows its result.
//!
//! The notice text is `src/lib/tasks/noticeText.ts`'s, word for word: the
//! page knows a notice by its opening (`isTaskNotice`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine;
use haruspex_core::chat::{ChatTurnService, NoticePolicy};
use haruspex_core::code::NoticeEnd;
use haruspex_core::inference::CancellationToken;
use haruspex_core::sync_util::LockExt;
use haruspex_core::HaruspexCore;
use serde_json::Value;

use crate::host_tools::command_watch::{CoreNoticeTurns, NoticeTurns};
use crate::host_tools::media::cache_url;
use crate::host_tools::media::image_openrouter::format_usd;
use crate::tasks::{BackgroundTask, BackgroundTasks, TaskKind, TaskState, TurnPolicy};

/// How often the registry is looked at.
const POLL: Duration = Duration::from_secs(2);

/// The owners whose notices are given here; a job's (`job:`) are its own.
const OWNERS: &[&str] = &["chat:", "code:"];

/// How many times a notice turn that fails is tried before it is given up.
const MAX_TRIES: u32 = 6;

/// The wait before the second try; it doubles after each failure (30 s to
/// 8 min, about a quarter of an hour in all).
const FIRST_RETRY: Duration = Duration::from_secs(30);

/// The most pictures one notice turn shows the model (`MAX_NOTICE_IMAGES`).
const MAX_NOTICE_IMAGES: usize = 6;

// ---------------------------------------------------------------------------
// The notice text
// ---------------------------------------------------------------------------

/// A notice: the opening of its turn, and the image-cache hashes of the
/// pictures to show a model that can see.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub images: Vec<String>,
}

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn n(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

/// A whole number as JavaScript prints it, a fraction as it is.
fn js_num(x: f64) -> String {
    format!("{x}")
}

fn notes(v: &Value) -> Vec<String> {
    v.get("notes")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

const NOT_SAVED_LINE: &str = "It is only in the chat: no file was saved.";

fn saved_line(r: &Value) -> String {
    s(r, "saved").unwrap_or(NOT_SAVED_LINE).to_string()
}

fn backend_part(r: &Value) -> String {
    s(r, "servedBy")
        .map(|b| format!(", backend: {b}"))
        .unwrap_or_default()
}

fn cost_part(r: &Value) -> String {
    r.get("costUsd")
        .and_then(Value::as_f64)
        .map(|c| format!(", cost {}", format_usd(c)))
        .unwrap_or_default()
}

fn place_line(markdown: &str) -> String {
    format!("Put {markdown} in your answer where it belongs; it needs no other images.")
}

/// `formatDuration` in `src/lib/video/report.ts`: "1:02:03", "2:03".
fn clock(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn megabytes(bytes: f64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes >= GB {
        format!("{:.1} GB", bytes / GB)
    } else {
        format!("{} MB", (bytes / MB).round().max(1.0))
    }
}

/// `describeCheck`: what a render's own check found.
fn describe_check(c: &Value) -> String {
    let mut parts = vec![clock(n(c, "durationSecs")), megabytes(n(c, "sizeBytes"))];
    if n(c, "width") > 0.0 {
        parts.push(format!("{}×{}", n(c, "width"), n(c, "height")));
    }
    if let Some(lufs) = c
        .get("loudness")
        .and_then(|l| l.get("lufs"))
        .and_then(Value::as_f64)
    {
        parts.push(format!("{lufs:.1} LUFS"));
    }
    let problems: Vec<&str> = c
        .get("problems")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let problems = if problems.is_empty() {
        "No problems.".to_string()
    } else {
        format!("Problems: {}", problems.join(" "))
    };
    format!("{}. {problems}", parts.join(", "))
}

fn render_notice(t: &BackgroundTask) -> String {
    match t.state {
        TaskState::Done => match t.result.as_ref() {
            Some(r) => format!(
                "Video render finished: {}. {}",
                s(r, "path").unwrap_or(""),
                r.get("check")
                    .filter(|c| c.is_object())
                    .map(describe_check)
                    .unwrap_or_else(|| "It could not be checked.".into())
            ),
            None => String::new(),
        },
        TaskState::Failed => {
            let mut text = format!(
                "Video render failed: {}",
                t.error.as_deref().unwrap_or("it stopped.")
            );
            if let Some(tail) = t.log_tail.as_deref().filter(|l| !l.is_empty()) {
                text.push_str(&format!("\n--- melt said ---\n{tail}"));
            }
            text
        }
        TaskState::Cancelled => "Video render cancelled. Nothing was saved.".into(),
        _ => String::new(),
    }
}

fn image_notice(t: &BackgroundTask, r: &Value, name: &str) -> Notice {
    let hash = s(r, "hash").unwrap_or("");
    let url = cache_url("haruspex-img", hash);
    let (w, h) = (n(r, "width"), n(r, "height"));
    if s(r, "op") == Some("upscale") {
        let mut lines = vec![
            match s(r, "servedBy") {
                Some(b) => format!("Upscaled to {w}×{h} (backend: {b})."),
                None => format!("Upscaled to {w}×{h}."),
            },
            place_line(&format!("![upscaled picture]({url})")),
            saved_line(r),
        ];
        lines.extend(notes(r).into_iter().take(1));
        return Notice {
            text: format!("{name} finished: {}", lines.join(" ")),
            images: Vec::new(),
        };
    }
    let sees = t
        .spec
        .get("visionSupported")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut lines = vec![
        format!(
            "{} ({w}×{h}, {}, seed {}{}{}).",
            s(r, "verb").unwrap_or("Image ready"),
            s(r, "model").unwrap_or("unknown model"),
            n(r, "seed"),
            backend_part(r),
            cost_part(r)
        ),
        place_line(&format!("![{}]({url})", s(r, "alt").unwrap_or(""))),
    ];
    if sees {
        lines.push(
            "The picture is attached: look at it before you answer, and describe what it \
             shows, not what was asked for."
                .into(),
        );
    }
    lines.push(saved_line(r));
    lines.extend(notes(r));
    Notice {
        text: format!("{name} finished: {}", lines.join(" ")),
        images: if sees && !hash.is_empty() {
            vec![hash.to_string()]
        } else {
            Vec::new()
        },
    }
}

fn music_text(r: &Value) -> String {
    let title = s(r, "title").unwrap_or("");
    let mut facts = vec![format!("{} s", n(r, "durationSec").round())];
    if n(r, "bpm") != 0.0 {
        facts.push(format!("{} bpm", js_num(n(r, "bpm"))));
    }
    facts.extend(s(r, "key").map(str::to_string));
    facts.push(format!("seed {}", n(r, "seed")));
    facts.extend(s(r, "servedBy").map(|b| format!("backend: {b}")));
    let url = cache_url("haruspex-audio", s(r, "hash").unwrap_or(""));
    let mut lines = vec![
        format!("Made \"{title}\" ({}).", facts.join(", ")),
        format!("Put ![{title}]({url}) in your answer."),
        saved_line(r),
    ];
    lines.extend(notes(r));
    lines.join(" ")
}

fn video_text(r: &Value) -> String {
    let sound = match r.get("hasAudio").and_then(Value::as_bool) {
        None => "",
        Some(true) => ", with sound",
        Some(false) => ", no sound",
    };
    let backend = format!("{}{}", backend_part(r), cost_part(r));
    let fps = n(r, "fps");
    let seconds = if fps > 0.0 {
        js_num((n(r, "frames") / fps * 10.0).round() / 10.0)
    } else {
        "?".into()
    };
    let (w, h, model) = (n(r, "width"), n(r, "height"), s(r, "model").unwrap_or(""));
    let first = match r.get("upscaledFrom").filter(|f| f.is_object()) {
        Some(from) => format!(
            "Upscaled clip ready ({}×{} → {w}×{h}, {seconds} s, {model}{sound}{backend}).",
            n(from, "width"),
            n(from, "height")
        ),
        None => format!(
            "Video ready ({w}×{h}, {seconds} s, {model}, seed {}{sound}{backend}).",
            n(r, "seed")
        ),
    };
    let url = cache_url("haruspex-video", s(r, "hash").unwrap_or(""));
    let mut lines = vec![
        first,
        format!(
            "Put ![{}]({url}) in your answer.",
            s(r, "title").unwrap_or("")
        ),
        saved_line(r),
    ];
    lines.extend(notes(r));
    lines.join(" ")
}

/// The notice for an ended task (`noticeFor`); empty for one that hasn't ended.
pub fn notice_for(t: &BackgroundTask) -> Notice {
    if t.kind == TaskKind::VideoRender {
        return Notice {
            text: render_notice(t),
            images: Vec::new(),
        };
    }
    let name = format!("Background task \"{}\"", t.label);
    let done = t.state == TaskState::Done;
    match (t.kind, t.result.as_ref().filter(|_| done)) {
        (TaskKind::Image, Some(r)) => return image_notice(t, r, &name),
        (TaskKind::Music, Some(r)) => {
            return Notice {
                text: format!("{name} finished: {}", music_text(r)),
                images: Vec::new(),
            }
        }
        // A sound's result carries the answer its tool's blocking path gives.
        (TaskKind::Sound, Some(r)) => {
            return Notice {
                text: format!(
                    "{name} finished: {}",
                    r.get("answer").and_then(Value::as_str).unwrap_or_default()
                ),
                images: Vec::new(),
            }
        }
        (TaskKind::Video, Some(r)) => {
            return Notice {
                text: format!("{name} finished: {}", video_text(r)),
                images: Vec::new(),
            }
        }
        _ => {}
    }
    let text = match t.state {
        TaskState::Done => format!("{name} finished."),
        TaskState::Failed => format!(
            "{name} failed: {}",
            t.error.as_deref().unwrap_or("it stopped.")
        ),
        TaskState::Cancelled => format!("{name} cancelled."),
        _ => String::new(),
    };
    Notice {
        text,
        images: Vec::new(),
    }
}

/// Several notices as one turn's opening, blank lines between (`joinNotices`).
pub fn join_notices(tasks: &[BackgroundTask]) -> Notice {
    let parts: Vec<Notice> = tasks
        .iter()
        .map(notice_for)
        .filter(|n| !n.text.is_empty())
        .collect();
    Notice {
        text: parts
            .iter()
            .map(|n| n.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n"),
        images: parts.into_iter().flat_map(|n| n.images).collect(),
    }
}

// ---------------------------------------------------------------------------
// The turns
// ---------------------------------------------------------------------------

/// What runs a notice turn in a chat or Code session.
#[async_trait]
pub trait OwnerTurns: Send + Sync + 'static {
    /// Whether a turn runs for `owner` (`chat:<id>`, `code:<id>`) now.
    fn busy(&self, owner: &str) -> bool;
    /// The turn, opening with `notice`, as `user`, held to `policy`.
    async fn run(
        &self,
        user: Option<String>,
        owner: String,
        notice: Notice,
        policy: TurnPolicy,
    ) -> NoticeEnd;
}

/// Core's Chat and Code turns. A Code session's turn is run as a watched
/// command's is (`command_watch::CoreNoticeTurns`).
pub struct CoreOwnerTurns {
    pub chat: Arc<ChatTurnService>,
    pub code: CoreNoticeTurns,
}

impl CoreOwnerTurns {
    fn core(&self) -> &Arc<HaruspexCore> {
        &self.code.core
    }

    /// The notice's pictures, from `user`'s image cache, as data URLs; one
    /// that is gone is left out (the notice still says where it was).
    fn pictures(&self, user: Option<&str>, hashes: &[String]) -> Vec<String> {
        let Ok(scope) = self.core().scopes.get(user) else {
            return Vec::new();
        };
        let Ok(dir) = crate::image_cache::cache_dir_in(&scope.paths.root) else {
            return Vec::new();
        };
        hashes
            .iter()
            .take(MAX_NOTICE_IMAGES)
            .filter_map(|hash| crate::image_cache::store::read_cached(&scope.db, &dir, hash).ok())
            .map(|bytes| data_url(&bytes))
            .collect()
    }
}

fn data_url(bytes: &[u8]) -> String {
    let mime = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Jpeg) => "image/jpeg",
        Ok(image::ImageFormat::WebP) => "image/webp",
        Ok(image::ImageFormat::Gif) => "image/gif",
        _ => "image/png",
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{b64}")
}

#[async_trait]
impl OwnerTurns for CoreOwnerTurns {
    fn busy(&self, owner: &str) -> bool {
        if let Some(id) = owner.strip_prefix("chat:") {
            return self.chat.conversation_busy(id);
        }
        owner
            .strip_prefix("code:")
            .is_some_and(|id| self.code.busy(id))
    }

    async fn run(
        &self,
        user: Option<String>,
        owner: String,
        notice: Notice,
        policy: TurnPolicy,
    ) -> NoticeEnd {
        let images = self.pictures(user.as_deref(), &notice.images);
        let denied: HashSet<String> = policy.denied_tools.iter().cloned().collect();
        let reach = policy.command_reach();
        if let Some(session) = owner.strip_prefix("code:") {
            return self
                .code
                .run(
                    user,
                    session.to_string(),
                    (notice.text, images),
                    (denied, reach),
                )
                .await;
        }
        let Some(conversation) = owner.strip_prefix("chat:") else {
            return NoticeEnd::Gone(format!("{owner} is neither a chat nor a Code session"));
        };
        // As for a browser's turn: no commands at all while the remote shell
        // is off, though it was on when the task started.
        let (mut denied, mut reach) = (denied, reach);
        if self.code.gate_shell && !self.core().remote_shell_allowed() {
            denied.extend(haruspex_core::tools::reach::command_tools());
            reach = haruspex_core::agent::CommandReach::Denied;
        }
        self.chat
            .run_notice_turn(
                user.as_deref(),
                conversation,
                notice.text,
                images,
                NoticePolicy {
                    denied_tools: denied,
                    reach,
                    allowlist: policy.allowlist,
                },
            )
            .await
    }
}

// ---------------------------------------------------------------------------
// The runner
// ---------------------------------------------------------------------------

/// Whose notices: the server user (none for the instance's own) and owner.
type OwnerKey = (Option<String>, String);

/// An owner's notice turn that failed: how many times, and when to try next.
struct Failing {
    tries: u32,
    next_at: Instant,
}

struct Inner {
    tasks: BackgroundTasks,
    turns: Arc<dyn OwnerTurns>,
    /// What a task saved with no policy of its own gets (one the desktop's
    /// window created: its own turns).
    default_policy: TurnPolicy,
    /// Owners whose notice turn runs now.
    delivering: Mutex<HashSet<OwnerKey>>,
    failing: Mutex<HashMap<OwnerKey, Failing>>,
    first_retry: Duration,
    stop: CancellationToken,
}

/// Gives each chat and Code session its background tasks' notice turns.
/// Cheap to clone.
#[derive(Clone)]
pub struct TaskNoticer(Arc<Inner>);

impl TaskNoticer {
    /// `default_policy` is what a task with no policy in its spec gets: on
    /// the server none (no commands), on the desktop the window's own reach.
    pub fn new(
        tasks: BackgroundTasks,
        turns: Arc<dyn OwnerTurns>,
        default_policy: TurnPolicy,
    ) -> Self {
        Self::with_retry(tasks, turns, default_policy, FIRST_RETRY)
    }

    fn with_retry(
        tasks: BackgroundTasks,
        turns: Arc<dyn OwnerTurns>,
        default_policy: TurnPolicy,
        first: Duration,
    ) -> Self {
        Self(Arc::new(Inner {
            tasks,
            turns,
            default_policy,
            delivering: Mutex::new(HashSet::new()),
            failing: Mutex::new(HashMap::new()),
            first_retry: first,
            stop: CancellationToken::new(),
        }))
    }

    /// Look at the registry every few seconds until [`Self::stop`].
    pub fn start(&self) {
        let noticer = self.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(POLL);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = noticer.0.stop.cancelled() => break,
                    _ = every.tick() => {
                        noticer.tick();
                    }
                }
            }
        });
    }

    /// Stop giving notices (shutdown): what ends from here on waits in the
    /// registry for the next start.
    pub fn stop(&self) {
        self.0.stop.cancel();
    }

    /// Start the notice turn of each owner that has ended tasks it hasn't
    /// heard of, no turn running, and no failed try to wait out. Returns the
    /// deliveries it started.
    pub fn tick(&self) -> Vec<tokio::task::JoinHandle<()>> {
        if self.0.stop.is_cancelled() {
            return Vec::new();
        }
        let now = Instant::now();
        let mut started = Vec::new();
        for (user, owner, tasks) in self.0.tasks.unheard(OWNERS) {
            let key = (user, owner);
            if self
                .0
                .failing
                .lock_or_recover()
                .get(&key)
                .is_some_and(|f| f.next_at > now)
            {
                continue;
            }
            // An owner waits for its turn to end, as the window waits.
            if self.0.turns.busy(&key.1) || !self.0.delivering.lock_or_recover().insert(key.clone())
            {
                continue;
            }
            let noticer = self.clone();
            started.push(tokio::spawn(
                async move { noticer.deliver(key, tasks).await },
            ));
        }
        started
    }

    async fn deliver(&self, key: OwnerKey, tasks: Vec<BackgroundTask>) {
        let (user, owner) = key.clone();
        let heard = self.0.tasks.for_user(user.as_deref());
        let ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
        let notice = join_notices(&tasks);
        let end = if notice.text.is_empty() {
            NoticeEnd::Saved
        } else {
            // The policy of the turn that started the first of them: one
            // turn's tasks all have the same.
            let policy = TurnPolicy::of(&tasks[0]).unwrap_or_else(|| self.0.default_policy.clone());
            self.0
                .turns
                .run(user.clone(), owner.clone(), notice, policy)
                .await
        };
        match end {
            NoticeEnd::Saved => {
                heard.mark_heard(&ids);
                self.0.failing.lock_or_recover().remove(&key);
            }
            // Not given yet: the next tick tries again.
            NoticeEnd::Busy => {}
            NoticeEnd::Gone(why) => {
                log::debug!("[tasks] no {owner} to tell: {why}");
                heard.mark_heard(&ids);
                self.0.failing.lock_or_recover().remove(&key);
            }
            NoticeEnd::Failed(why) => self.failed(&key, &ids, &why),
        }
        self.0.delivering.lock_or_recover().remove(&key);
    }

    fn failed(&self, key: &OwnerKey, ids: &[String], why: &str) {
        let owner = &key.1;
        let mut failing = self.0.failing.lock_or_recover();
        let tries = failing.get(key).map_or(0, |f| f.tries) + 1;
        if tries >= MAX_TRIES {
            failing.remove(key);
            drop(failing);
            log::warn!(
                "[tasks] gave up on the notice turn in {owner} after {tries} tries: {why}. \
                 The task's card still shows how it ended."
            );
            self.0.tasks.for_user(key.0.as_deref()).mark_heard(ids);
            return;
        }
        let wait = self.0.first_retry * 2u32.pow(tries - 1);
        log::warn!(
            "[tasks] the notice turn in {owner} did not run ({why}); try {tries} of \
             {MAX_TRIES}, next in {}s",
            wait.as_secs()
        );
        failing.insert(
            key.clone(),
            Failing {
                tries,
                next_at: Instant::now() + wait,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::{TaskFollower, TaskPatch};
    use serde_json::json;

    /// A turn run: who for, which owner, and its opening.
    type Run = (Option<String>, String, String);

    #[derive(Default)]
    struct FakeTurns {
        busy: Mutex<HashSet<String>>,
        /// What the next runs answer, first first; Saved once these run out.
        answers: Mutex<Vec<NoticeEnd>>,
        runs: Mutex<Vec<Run>>,
        policies: Mutex<Vec<TurnPolicy>>,
    }

    #[async_trait]
    impl OwnerTurns for FakeTurns {
        fn busy(&self, owner: &str) -> bool {
            self.busy.lock().unwrap().contains(owner)
        }

        async fn run(
            &self,
            user: Option<String>,
            owner: String,
            notice: Notice,
            policy: TurnPolicy,
        ) -> NoticeEnd {
            self.runs.lock().unwrap().push((user, owner, notice.text));
            self.policies.lock().unwrap().push(policy);
            let mut answers = self.answers.lock().unwrap();
            if answers.is_empty() {
                NoticeEnd::Saved
            } else {
                answers.remove(0)
            }
        }
    }

    fn registry() -> BackgroundTasks {
        BackgroundTasks::new(None, Arc::new(|_, _| {}), Arc::new(|_| {}))
    }

    fn setup(first_retry: Duration) -> (TaskNoticer, BackgroundTasks, Arc<FakeTurns>) {
        let tasks = registry();
        let turns = Arc::new(FakeTurns::default());
        let noticer = TaskNoticer::with_retry(
            tasks.clone(),
            turns.clone(),
            TurnPolicy::default(),
            first_retry,
        );
        (noticer, tasks, turns)
    }

    fn end(tasks: &BackgroundTasks, owner: &str, label: &str, state: TaskState) -> String {
        let t = tasks.create(TaskKind::Music, owner, label, TaskFollower::Rust, json!({}));
        tasks
            .update(
                &t.id,
                TaskPatch {
                    state: Some(state),
                    error: Some("the server went away".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        t.id
    }

    async fn tick(n: &TaskNoticer) -> usize {
        let started = n.tick();
        let count = started.len();
        for h in started {
            h.await.unwrap();
        }
        count
    }

    fn heard(tasks: &BackgroundTasks, id: &str) -> bool {
        tasks.get(id).unwrap().notice_delivered
    }

    #[tokio::test]
    async fn an_ended_task_gets_one_notice_turn_and_is_marked_heard() {
        let (noticer, tasks, turns) = setup(FIRST_RETRY);
        let id = end(&tasks, "chat:c1", "Song", TaskState::Failed);
        assert_eq!(tick(&noticer).await, 1);
        assert!(heard(&tasks, &id));
        // However many devices look, and however often: one turn.
        assert_eq!(tick(&noticer).await, 0);
        assert_eq!(tick(&noticer).await, 0);
        let runs = turns.runs.lock().unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].1, "chat:c1");
        assert_eq!(
            runs[0].2,
            "Background task \"Song\" failed: the server went away"
        );
    }

    #[tokio::test]
    async fn an_owners_ended_tasks_share_one_turn_and_others_get_their_own() {
        let (noticer, tasks, turns) = setup(FIRST_RETRY);
        end(&tasks, "code:s1", "One", TaskState::Cancelled);
        end(&tasks, "code:s1", "Two", TaskState::Cancelled);
        end(&tasks, "chat:c1", "Three", TaskState::Cancelled);
        assert_eq!(tick(&noticer).await, 2);
        let runs = turns.runs.lock().unwrap();
        let s1 = runs.iter().find(|r| r.1 == "code:s1").unwrap();
        // Ended in the same millisecond, so in either order.
        let mut parts: Vec<&str> = s1.2.split("\n\n").collect();
        parts.sort();
        assert_eq!(
            parts,
            [
                "Background task \"One\" cancelled.",
                "Background task \"Two\" cancelled."
            ]
        );
        assert!(runs.iter().any(|r| r.1 == "chat:c1"));
    }

    #[tokio::test]
    async fn each_users_notice_is_given_as_that_user() {
        let (noticer, tasks, turns) = setup(FIRST_RETRY);
        let ann = tasks.for_user(Some("ann"));
        let bob = tasks.for_user(Some("bob"));
        let a = end(&ann, "chat:c1", "A", TaskState::Cancelled);
        let b = end(&bob, "chat:c1", "B", TaskState::Cancelled);
        assert_eq!(tick(&noticer).await, 2);
        assert!(heard(&ann, &a) && heard(&bob, &b));
        let mut users: Vec<_> = turns
            .runs
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.0.clone())
            .collect();
        users.sort();
        assert_eq!(users, [Some("ann".into()), Some("bob".into())]);
    }

    #[tokio::test]
    async fn a_busy_owner_waits_for_its_turn_to_end() {
        let (noticer, tasks, turns) = setup(FIRST_RETRY);
        let id = end(&tasks, "chat:c1", "Song", TaskState::Cancelled);
        turns.busy.lock().unwrap().insert("chat:c1".into());
        assert_eq!(tick(&noticer).await, 0);
        assert!(!heard(&tasks, &id));
        turns.busy.lock().unwrap().clear();
        // A newer turn took the session first: still not given.
        turns.answers.lock().unwrap().push(NoticeEnd::Busy);
        assert_eq!(tick(&noticer).await, 1);
        assert!(!heard(&tasks, &id));
        assert_eq!(tick(&noticer).await, 1);
        assert!(heard(&tasks, &id));
    }

    #[tokio::test]
    async fn a_jobs_tasks_are_left_to_the_job() {
        let (noticer, tasks, turns) = setup(FIRST_RETRY);
        let id = end(&tasks, "job:7", "Render", TaskState::Cancelled);
        assert_eq!(tick(&noticer).await, 0);
        assert!(!heard(&tasks, &id));
        assert!(turns.runs.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_gone_owner_has_nobody_to_tell() {
        let (noticer, tasks, turns) = setup(FIRST_RETRY);
        let id = end(&tasks, "chat:gone", "Song", TaskState::Cancelled);
        turns
            .answers
            .lock()
            .unwrap()
            .push(NoticeEnd::Gone("no such chat".into()));
        assert_eq!(tick(&noticer).await, 1);
        assert!(heard(&tasks, &id));
        assert_eq!(tick(&noticer).await, 0);
    }

    #[tokio::test]
    async fn a_failing_turn_is_tried_again_later_and_then_given_up() {
        let (noticer, tasks, turns) = setup(Duration::from_secs(3600));
        let id = end(&tasks, "chat:c1", "Song", TaskState::Cancelled);
        turns
            .answers
            .lock()
            .unwrap()
            .push(NoticeEnd::Failed("no model is running".into()));
        assert_eq!(tick(&noticer).await, 1);
        assert!(!heard(&tasks, &id));
        // It waits before it tries again.
        assert_eq!(tick(&noticer).await, 0);

        let (noticer, tasks, turns) = setup(Duration::ZERO);
        let id = end(&tasks, "chat:c1", "Song", TaskState::Cancelled);
        let failures = (0..MAX_TRIES).map(|_| NoticeEnd::Failed("no model".into()));
        turns.answers.lock().unwrap().extend(failures);
        for _ in 1..MAX_TRIES {
            assert_eq!(tick(&noticer).await, 1);
            assert!(!heard(&tasks, &id));
        }
        assert_eq!(tick(&noticer).await, 1);
        assert!(heard(&tasks, &id), "given up after {MAX_TRIES} tries");
        assert_eq!(tick(&noticer).await, 0);
        assert_eq!(turns.runs.lock().unwrap().len(), MAX_TRIES as usize);
    }

    #[tokio::test]
    async fn a_failure_that_then_works_starts_counting_again() {
        let (noticer, tasks, turns) = setup(Duration::ZERO);
        end(&tasks, "chat:c1", "One", TaskState::Cancelled);
        turns
            .answers
            .lock()
            .unwrap()
            .extend([NoticeEnd::Failed("no model".into()), NoticeEnd::Saved]);
        tick(&noticer).await;
        tick(&noticer).await;
        assert!(noticer.0.failing.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn after_stop_nothing_is_given() {
        let (noticer, tasks, _) = setup(FIRST_RETRY);
        end(&tasks, "chat:c1", "Song", TaskState::Cancelled);
        noticer.stop();
        assert_eq!(tick(&noticer).await, 0);
    }

    #[tokio::test]
    async fn a_task_keeps_the_policy_of_the_turn_that_started_it() {
        let (noticer, tasks, turns) = setup(FIRST_RETRY);
        let policy = TurnPolicy {
            denied_tools: vec!["run_command".into()],
            reach: crate::tasks::SavedReach::Confined(vec!["/srv/ann".into()]),
            allowlist: None,
        };
        let t = tasks.create(
            TaskKind::Image,
            "chat:c1",
            "Fox",
            TaskFollower::Rust,
            json!({ crate::tasks::TURN_POLICY_KEY: policy.clone() }),
        );
        tasks
            .update(
                &t.id,
                TaskPatch {
                    state: Some(TaskState::Cancelled),
                    ..Default::default()
                },
            )
            .unwrap();
        tick(&noticer).await;
        assert_eq!(turns.policies.lock().unwrap()[0], policy);
        // One saved with none runs no commands on the server.
        assert_eq!(
            TurnPolicy::default().command_reach(),
            haruspex_core::agent::CommandReach::Denied
        );
    }

    #[tokio::test]
    async fn a_task_with_no_policy_gets_the_noticers_default() {
        let tasks = registry();
        let turns = Arc::new(FakeTurns::default());
        let own = TurnPolicy {
            reach: crate::tasks::SavedReach::Own,
            ..TurnPolicy::default()
        };
        let noticer = TaskNoticer::new(tasks.clone(), turns.clone(), own.clone());
        end(&tasks, "chat:c1", "Song", TaskState::Cancelled);
        tick(&noticer).await;
        assert_eq!(turns.policies.lock().unwrap()[0], own);
    }

    fn task(kind: TaskKind, state: TaskState, result: Value, spec: Value) -> BackgroundTask {
        let tasks = registry();
        let t = tasks.create(kind, "chat:c1", "Thing", TaskFollower::Rust, spec);
        tasks
            .update(
                &t.id,
                TaskPatch {
                    state: Some(state),
                    result: Some(result),
                    ..Default::default()
                },
            )
            .unwrap()
    }

    #[test]
    fn a_picture_notice_is_the_tools_answer_with_the_picture_for_a_model_that_sees() {
        let result = json!({
            "op": "draw", "hash": "abc", "width": 1024, "height": 768, "model": "ming",
            "seed": 7, "servedBy": "ComfyUI", "alt": "a fox", "verb": "Image ready",
            "notes": ["Note."], "saved": null
        });
        let t = task(
            TaskKind::Image,
            TaskState::Done,
            result.clone(),
            json!({ "visionSupported": true }),
        );
        let n = notice_for(&t);
        let url = cache_url("haruspex-img", "abc");
        assert_eq!(
            n.text,
            format!(
                "Background task \"Thing\" finished: Image ready (1024×768, ming, seed 7, \
                 backend: ComfyUI). Put ![a fox]({url}) in your answer where it belongs; it \
                 needs no other images. The picture is attached: look at it before you answer, \
                 and describe what it shows, not what was asked for. It is only in the chat: no \
                 file was saved. Note."
            )
        );
        assert_eq!(n.images, ["abc"]);
        let blind = task(TaskKind::Image, TaskState::Done, result, json!({}));
        assert!(notice_for(&blind).images.is_empty());
    }

    #[test]
    fn a_render_notice_says_what_its_check_found() {
        let t = task(
            TaskKind::VideoRender,
            TaskState::Done,
            json!({
                "path": "ep1/out.mp4", "absPath": "/w/ep1/out.mp4",
                "check": {
                    "durationSecs": 125.4, "expectedSecs": 125.0, "sizeBytes": 52428800.0,
                    "width": 1920, "height": 1080, "fps": 30.0, "hasAudio": true,
                    "loudness": { "lufs": -14.04 }, "problems": []
                }
            }),
            json!({}),
        );
        assert_eq!(
            notice_for(&t).text,
            "Video render finished: ep1/out.mp4. 2:05, 50 MB, 1920×1080, -14.0 LUFS. No problems."
        );
    }

    #[test]
    fn song_and_clip_notices_place_their_players() {
        let song = task(
            TaskKind::Music,
            TaskState::Done,
            json!({ "hash": "s1", "title": "Tune", "durationSec": 30.4, "seed": 3,
                    "bpm": 120, "key": "C major", "notes": [], "saved": "Wrote tune.mp3." }),
            json!({}),
        );
        let url = cache_url("haruspex-audio", "s1");
        assert_eq!(
            notice_for(&song).text,
            format!(
                "Background task \"Thing\" finished: Made \"Tune\" (30 s, 120 bpm, C major, \
                 seed 3). Put ![Tune]({url}) in your answer. Wrote tune.mp3."
            )
        );
        let clip = task(
            TaskKind::Video,
            TaskState::Done,
            json!({ "hash": "v1", "title": "Waves", "width": 832, "height": 480,
                    "frames": 81, "fps": 16, "seed": 9, "model": "wan", "hasAudio": false,
                    "notes": [], "saved": null }),
            json!({}),
        );
        let url = cache_url("haruspex-video", "v1");
        assert_eq!(
            notice_for(&clip).text,
            format!(
                "Background task \"Thing\" finished: Video ready (832×480, 5.1 s, wan, seed 9, \
                 no sound). Put ![Waves]({url}) in your answer. It is only in the chat: no file \
                 was saved."
            )
        );
    }

    #[test]
    fn a_sound_notice_is_its_tools_answer() {
        let sound = task(
            TaskKind::Sound,
            TaskState::Done,
            json!({ "title": "Door", "answer": "Made \"Door\" (3 s, seed 5). Put ![Door](u) in \
                    your answer.", "servedBy": "", "takes": [] }),
            json!({}),
        );
        assert_eq!(
            notice_for(&sound).text,
            "Background task \"Thing\" finished: Made \"Door\" (3 s, seed 5). Put ![Door](u) in \
             your answer."
        );
    }

    #[test]
    fn a_task_still_running_has_no_notice() {
        let tasks = registry();
        let t = tasks.create(
            TaskKind::Music,
            "chat:c1",
            "Song",
            TaskFollower::Rust,
            json!({}),
        );
        assert_eq!(notice_for(&t), Notice::default());
    }
}
