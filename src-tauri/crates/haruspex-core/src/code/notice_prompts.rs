//! Who answers a notice turn's questions (`code::notice`). Nobody asked for
//! that turn, so nobody may be there: a question or an approval goes to the
//! user's browser only while a page follows the turn
//! ([`CodeTurnService::follow_notice_turn`]), and is otherwise declined as a
//! headless turn declines it. A page that stops following, or a prompt left
//! unanswered for [`PROMPT_WAIT`], is declined the same way, so the turn
//! never waits on a closed tab.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::code::CodeTurnService;
use crate::sync_util::LockExt;
use crate::tools::{
    ApprovalDecision, ApprovalRequest, CheckpointDecision, CheckpointRequest,
    HeadlessInteractionDelegate, InteractionDelegate, UserQuestionRequest,
};

/// How long a followed notice turn waits for an answer before it declines.
pub const PROMPT_WAIT: Duration = Duration::from_secs(10 * 60);

/// How often a waiting prompt checks that its page still follows the turn.
const FOLLOW_CHECK: Duration = Duration::from_secs(1);

/// The prompts handle for a user's turns: the HTTP API's, which asks that
/// user's browsers (`WebInteractionDelegate::for_user`).
pub type PromptsFor = Arc<dyn Fn(Option<&str>) -> Arc<dyn InteractionDelegate> + Send + Sync>;

/// Where notice turns' prompts go, and which of them a page follows.
#[derive(Clone, Default)]
pub(crate) struct NoticePrompts {
    prompts: Arc<Mutex<Option<PromptsFor>>>,
    /// Session id → the notice turn a page follows there.
    followed: Arc<Mutex<HashMap<String, String>>>,
}

impl NoticePrompts {
    fn delegate(&self, user: Option<&str>, session_id: &str) -> NoticeDelegate {
        let inner = self.prompts.lock_or_recover().as_ref().map(|f| f(user));
        NoticeDelegate {
            inner,
            followed: self.followed.clone(),
            session_id: session_id.to_string(),
            turn_id: Arc::new(OnceLock::new()),
            wait: PROMPT_WAIT,
        }
    }
}

impl CodeTurnService {
    /// Send notice turns' prompts through `prompts` (the server's HTTP API
    /// sets it). Without it they are all declined.
    pub fn set_notice_prompts(&self, prompts: PromptsFor) {
        *self.notice_prompts().prompts.lock_or_recover() = Some(prompts);
    }

    /// A page follows notice turn `turn_id` in `session_id` (or no longer
    /// does): while it does, the turn's prompts go to the user's browser.
    pub fn follow_notice_turn(&self, session_id: &str, turn_id: &str, following: bool) {
        let mut followed = self.notice_prompts().followed.lock_or_recover();
        if following {
            followed.insert(session_id.to_string(), turn_id.to_string());
        } else if followed.get(session_id).is_some_and(|t| t == turn_id) {
            followed.remove(session_id);
        }
    }

    /// The interaction delegate for a notice turn, and where to put its id
    /// once it has one.
    pub(crate) fn notice_delegate(
        &self,
        user: Option<&str>,
        session_id: &str,
    ) -> (Arc<dyn InteractionDelegate>, Arc<OnceLock<String>>) {
        let delegate = self.notice_prompts().delegate(user, session_id);
        let turn_id = delegate.turn_id.clone();
        (Arc::new(delegate), turn_id)
    }
}

/// A notice turn's prompts: the browser's while a page follows the turn,
/// otherwise declined.
struct NoticeDelegate {
    inner: Option<Arc<dyn InteractionDelegate>>,
    followed: Arc<Mutex<HashMap<String, String>>>,
    session_id: String,
    turn_id: Arc<OnceLock<String>>,
    wait: Duration,
}

impl NoticeDelegate {
    fn followed(&self) -> bool {
        let Some(turn) = self.turn_id.get() else {
            return false;
        };
        self.followed.lock_or_recover().get(&self.session_id) == Some(turn)
    }

    /// Who answers now: the browser, when a page follows the turn.
    fn answerer(&self) -> Option<Arc<dyn InteractionDelegate>> {
        self.inner.clone().filter(|_| self.followed())
    }

    /// `asked`'s answer, or None when the page stopped following the turn
    /// or nobody answered in time: then `asked` is withdrawn (`child` is its
    /// cancel token) and the prompt is declined.
    async fn hold<T>(
        &self,
        cancel: &CancellationToken,
        child: &CancellationToken,
        asked: impl Future<Output = Result<T, String>>,
    ) -> Option<Result<T, String>> {
        tokio::pin!(asked);
        let deadline = tokio::time::Instant::now() + self.wait;
        loop {
            tokio::select! {
                answer = &mut asked => return Some(answer),
                _ = tokio::time::sleep(FOLLOW_CHECK) => {
                    if cancel.is_cancelled() {
                        continue;
                    }
                    if !self.followed() || tokio::time::Instant::now() >= deadline {
                        child.cancel();
                        let _ = asked.await;
                        return None;
                    }
                }
            }
        }
    }
}

#[async_trait]
impl InteractionDelegate for NoticeDelegate {
    fn can_ask(&self) -> bool {
        self.answerer().is_some()
    }

    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        if let Some(browser) = self.answerer() {
            let child = cancel.child_token();
            let asked = browser.ask_user(req.clone(), child.clone());
            if let Some(answer) = self.hold(&cancel, &child, asked).await {
                return answer;
            }
        }
        HeadlessInteractionDelegate.ask_user(req, cancel).await
    }

    async fn request_approval(
        &self,
        req: ApprovalRequest,
        cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        if let Some(browser) = self.answerer() {
            let child = cancel.child_token();
            let asked = browser.request_approval(req.clone(), child.clone());
            if let Some(answer) = self.hold(&cancel, &child, asked).await {
                return answer;
            }
        }
        HeadlessInteractionDelegate
            .request_approval(req, cancel)
            .await
    }

    async fn request_checkpoint(
        &self,
        req: CheckpointRequest,
        cancel: CancellationToken,
    ) -> Result<CheckpointDecision, String> {
        if let Some(browser) = self.answerer() {
            let child = cancel.child_token();
            let asked = browser.request_checkpoint(req.clone(), child.clone());
            if let Some(answer) = self.hold(&cancel, &child, asked).await {
                return answer;
            }
        }
        HeadlessInteractionDelegate
            .request_checkpoint(req, cancel)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers every approval with Approved, or waits for its cancel token
    /// when `hang` is set.
    struct Browser {
        hang: bool,
    }

    #[async_trait]
    impl InteractionDelegate for Browser {
        async fn ask_user(
            &self,
            _req: UserQuestionRequest,
            _cancel: CancellationToken,
        ) -> Result<String, String> {
            Ok("yes".into())
        }

        async fn request_approval(
            &self,
            _req: ApprovalRequest,
            cancel: CancellationToken,
        ) -> Result<ApprovalDecision, String> {
            if self.hang {
                cancel.cancelled().await;
                return Err("Cancelled".into());
            }
            Ok(ApprovalDecision::Approved)
        }
    }

    fn approval() -> ApprovalRequest {
        serde_json::from_value(serde_json::json!({
            "session_id": "s1",
            "kind": "run_command",
            "title": "Run a command",
            "detail": "ls",
        }))
        .unwrap()
    }

    fn delegate(prompts: &NoticePrompts, hang: bool, wait: Duration) -> NoticeDelegate {
        let browser: Arc<dyn InteractionDelegate> = Arc::new(Browser { hang });
        *prompts.prompts.lock_or_recover() = Some(Arc::new(move |_| browser.clone()));
        let mut d = prompts.delegate(Some("ann"), "s1");
        d.wait = wait;
        d.turn_id.set("t1".into()).unwrap();
        d
    }

    fn follow(prompts: &NoticePrompts, turn: &str) {
        prompts
            .followed
            .lock_or_recover()
            .insert("s1".into(), turn.into());
    }

    fn denied(d: &ApprovalDecision) -> bool {
        matches!(d, ApprovalDecision::Denied { .. })
    }

    #[tokio::test]
    async fn nobody_following_is_declined() {
        let prompts = NoticePrompts::default();
        let d = delegate(&prompts, false, PROMPT_WAIT);
        let got = d
            .request_approval(approval(), CancellationToken::new())
            .await
            .unwrap();
        assert!(denied(&got));
        assert!(!d.can_ask());

        // A page following another turn there doesn't count.
        follow(&prompts, "t0");
        let got = d
            .request_approval(approval(), CancellationToken::new())
            .await
            .unwrap();
        assert!(denied(&got));
    }

    #[tokio::test]
    async fn a_following_page_answers() {
        let prompts = NoticePrompts::default();
        let d = delegate(&prompts, false, PROMPT_WAIT);
        follow(&prompts, "t1");
        assert!(d.can_ask());
        let got = d
            .request_approval(approval(), CancellationToken::new())
            .await
            .unwrap();
        assert!(matches!(got, ApprovalDecision::Approved));
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_prompt_is_declined_in_time() {
        let prompts = NoticePrompts::default();
        let d = delegate(&prompts, true, Duration::from_secs(5));
        follow(&prompts, "t1");
        let got = d
            .request_approval(approval(), CancellationToken::new())
            .await
            .unwrap();
        assert!(denied(&got));
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_that_stops_following_is_not_waited_for() {
        let prompts = NoticePrompts::default();
        let d = delegate(&prompts, true, PROMPT_WAIT);
        follow(&prompts, "t1");
        let followed = prompts.followed.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            followed.lock_or_recover().clear();
        });
        let start = tokio::time::Instant::now();
        let got = d
            .request_approval(approval(), CancellationToken::new())
            .await
            .unwrap();
        assert!(denied(&got));
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
