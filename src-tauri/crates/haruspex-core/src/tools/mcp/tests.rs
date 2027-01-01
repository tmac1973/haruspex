use std::sync::{Arc, Mutex};

use super::*;
use crate::db::InstanceDb;
use crate::events::EventBus;
use crate::secrets::SecretRedactor;
use crate::tools::delegates::{
    CheckpointDecision, CheckpointRequest, FileConflictDecision, FileConflictRequest,
    InteractionDelegate, NoopScreenCaptureService, ReviewEditorRequest, ReviewEditorResponse,
    UserQuestionRequest,
};
use crate::tools::registry::ToolModeProfile;
use tokio_util::sync::CancellationToken;

const PNG: &str = "iVBORw0KGgo=";

fn info(tool: &str, schema: Value, read_only: bool) -> McpToolInfo {
    McpToolInfo {
        server_id: "srv1".into(),
        server_label: "Playwright".into(),
        tool_name: tool.into(),
        title: None,
        description: Some("Does a thing".into()),
        read_only,
        input_schema: schema,
        policy: McpToolPolicy::Usual,
    }
}

fn navigate() -> McpToolInfo {
    info(
        "browser_navigate",
        json!({ "properties": { "url": {} } }),
        false,
    )
}

/// The arguments and answers one round was sent with, and whether the server
/// was told it may ask.
type SentRound = (Value, Option<Map<String, Value>>, bool);

/// A server whose answers the test sets, recording each round it is sent.
struct FakeServer {
    info: McpToolInfo,
    rounds: Mutex<Vec<McpRound>>,
    sent: Mutex<Vec<SentRound>>,
    /// The folder it runs in; given one, it saves a `filename` there as
    /// Playwright does.
    folder: Option<std::path::PathBuf>,
}

impl FakeServer {
    fn new(info: McpToolInfo, rounds: Vec<McpRound>) -> Self {
        Self {
            info,
            rounds: Mutex::new(rounds),
            sent: Mutex::new(Vec::new()),
            folder: None,
        }
    }
}

#[async_trait]
impl McpToolBridge for FakeServer {
    fn list_tools_sync(&self) -> Vec<ToolDefinition> {
        Vec::new()
    }
    fn tool_info(&self, _: &str) -> Option<McpToolInfo> {
        Some(self.info.clone())
    }
    async fn call_round(
        &self,
        _: &str,
        _: &str,
        args: Value,
        responses: Option<Map<String, Value>>,
        _: Option<String>,
        can_ask: bool,
    ) -> Result<McpRound, String> {
        if let (Some(folder), Some(name)) =
            (&self.folder, args.get("filename").and_then(Value::as_str))
        {
            std::fs::write(folder.join(name), "{\"frames\":3}").unwrap();
        }
        self.sent.lock().unwrap().push((args, responses, can_ask));
        Ok(self.rounds.lock().unwrap().remove(0))
    }
    async fn server_folder(&self, _: &str) -> Option<std::path::PathBuf> {
        self.folder.clone()
    }
}

/// A user who answers every approval with `approve` and every question with
/// `answer`, and counts what they were asked.
#[derive(Default)]
struct User {
    approve: bool,
    answer: Option<String>,
    /// What `ask_user` fails with when there is no answer.
    refusal: Option<String>,
    away: bool,
    approvals: Mutex<Vec<ApprovalRequest>>,
    questions: Mutex<Vec<UserQuestionRequest>>,
}

#[async_trait]
impl InteractionDelegate for User {
    fn can_answer(&self, _: &str) -> bool {
        !self.away
    }
    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        self.questions.lock().unwrap().push(req);
        let refusal = || self.refusal.clone().unwrap_or("nobody here".into());
        self.answer.clone().ok_or_else(refusal)
    }
    async fn request_approval(
        &self,
        req: ApprovalRequest,
        _: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        self.approvals.lock().unwrap().push(req);
        Ok(if self.approve {
            ApprovalDecision::Approved
        } else {
            ApprovalDecision::Denied { reason: None }
        })
    }
    async fn request_checkpoint(
        &self,
        _: CheckpointRequest,
        _: CancellationToken,
    ) -> Result<CheckpointDecision, String> {
        Ok(CheckpointDecision::WrapUp)
    }
    async fn open_review_editor(
        &self,
        req: ReviewEditorRequest,
        _: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        Ok(ReviewEditorResponse {
            accepted: false,
            payload: req.payload,
        })
    }
    async fn resolve_file_conflict(
        &self,
        _: FileConflictRequest,
        _: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        Ok(FileConflictDecision::KeepExisting)
    }
}

fn ctx(user: Arc<User>, db: Option<Arc<InstanceDb>>, workdir: Option<&Path>) -> ToolExecContext {
    ToolExecContext {
        descriptor: None,
        user_images: Vec::new(),
        user_audio: Vec::new(),
        skills: None,
        session_id: "s".into(),
        turn_id: "t".into(),
        profile: ToolModeProfile::Code,
        pty_session: None,
        deep_research: false,
        read_only: false,
        workdir: workdir.map(Path::to_path_buf),
        db,
        user_db: None,
        user_paths: None,
        bus: EventBus::new(4),
        redactor: SecretRedactor::new(),
        screen: Arc::new(NoopScreenCaptureService),
        interaction: user,
        external: None,
        cancel: CancellationToken::new(),
    }
}

fn done(content: Value) -> McpRound {
    McpRound::Complete {
        content,
        structured: None,
        is_error: false,
    }
}

#[tokio::test]
async fn a_read_only_tool_runs_without_asking() {
    let server = FakeServer::new(
        info("list", json!({}), true),
        vec![done(json!([{ "type": "text", "text": "ok" }]))],
    );
    let user = Arc::new(User::default());
    let out = execute(
        &server,
        None,
        "mcp__srv1__list",
        json!({}),
        &ctx(user.clone(), None, None),
    )
    .await;
    assert_eq!(out.content, "ok");
    assert!(user.approvals.lock().unwrap().is_empty());
}

#[tokio::test]
async fn any_other_tool_asks_naming_the_server_and_a_no_is_a_result() {
    let server = FakeServer::new(info("click", json!({}), false), vec![]);
    let user = Arc::new(User::default());
    let out = execute(
        &server,
        None,
        "mcp__srv1__click",
        json!({}),
        &ctx(user.clone(), None, None),
    )
    .await;
    assert!(out.is_error);
    assert!(out.content.contains("declined to run click on Playwright"));
    let asked = user.approvals.lock().unwrap();
    assert_eq!(asked[0].payload["serverLabel"], "Playwright");
    assert!(server.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_tool_the_user_always_allows_runs_without_asking() {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("s.db")).unwrap());
    crate::settings::put_section_value(
        &db,
        SettingsSection::Integrations,
        &json!({ "integrations": { "mcp": { "servers": [], "alwaysAllow": [
            { "serverId": "srv1", "toolName": "click" }
        ] } } }),
    )
    .unwrap();
    let server = FakeServer::new(
        info("click", json!({}), false),
        vec![done(json!([{ "type": "text", "text": "clicked" }]))],
    );
    let user = Arc::new(User::default());
    let out = execute(
        &server,
        None,
        "mcp__srv1__click",
        json!({}),
        &ctx(user.clone(), Some(db), None),
    )
    .await;
    assert_eq!(out.content, "clicked");
    assert!(user.approvals.lock().unwrap().is_empty());
}

#[test]
fn a_loopback_host_is_known_in_any_case_and_any_ipv6_spelling() {
    for host in [
        "localhost",
        "LocalHost",
        "app.localhost",
        "APP.LOCALHOST",
        "127.0.0.1",
        "127.8.9.10",
        "::1",
        "[::1]",
        "0:0:0:0:0:0:0:1",
        "[0000::0001]",
    ] {
        assert!(is_loopback_host(host), "{host}");
    }
    for host in [
        "localhost.example.com",
        "notlocalhost",
        "128.0.0.1",
        "10.0.0.1",
        "::2",
        "[::ffff:10.0.0.1]",
        "example.com",
        "",
    ] {
        assert!(!is_loopback_host(host), "{host}");
    }
}

#[test]
fn playwright_opening_a_local_page_runs_without_asking_and_a_file_is_refused() {
    let nav = navigate();
    let local = |url: &str| is_local_navigation(&nav, &json!({ "url": url }));
    assert!(local("http://localhost:5173/"));
    assert!(local("https://127.0.0.1:8080/x"));
    assert!(local("http://app.localhost/"));
    assert!(local("http://[::1]:3000/"));
    assert!(!local("https://example.com/"));
    assert!(!local("localhost:5173"));
    assert!(!local("ftp://localhost/"));
    assert!(file_navigation_refusal(&nav, &json!({ "url": "file:///tmp/a.html" })).is_some());
    assert!(file_navigation_refusal(&nav, &json!({ "url": "http://localhost/" })).is_none());
}

#[tokio::test]
async fn a_picture_goes_to_the_model_and_the_step_not_into_the_text() {
    let server = FakeServer::new(
        info("shot", json!({}), true),
        vec![done(json!([
            { "type": "text", "text": "Took it" },
            { "type": "image", "data": PNG, "mimeType": "image/png" },
            { "type": "resource", "uri": "x" }
        ]))],
    );
    let out = execute(
        &server,
        None,
        "mcp__srv1__shot",
        json!({}),
        &ctx(Arc::new(User::default()), None, None),
    )
    .await;
    assert!(!out.content.contains(PNG));
    assert!(out.content.contains("[image attached"));
    assert!(out.content.contains("[resource content omitted]"));
    assert_eq!(out.images, vec![format!("data:image/png;base64,{PNG}")]);
    assert_eq!(out.model_images.len(), 1);
}

#[tokio::test]
async fn a_named_screenshot_is_taken_unnamed_and_saved_in_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let server = FakeServer::new(
        info(
            "browser_take_screenshot",
            json!({ "properties": { "filename": {} } }),
            true,
        ),
        vec![done(json!([
            { "type": "image", "data": PNG, "mimeType": "image/png" }
        ]))],
    );
    let out = execute(
        &server,
        None,
        "mcp__srv1__browser_take_screenshot",
        json!({ "filename": "shots/home.png", "fullPage": true }),
        &ctx(Arc::new(User::default()), None, Some(dir.path())),
    )
    .await;
    assert_eq!(
        server.sent.lock().unwrap()[0].0,
        json!({ "fullPage": true })
    );
    assert!(
        out.content.contains("Saved as shots/home.png"),
        "{}",
        out.content
    );
    assert!(dir.path().join("shots/home.png").is_file());
    assert_eq!(
        screenshot_target(
            "mcp__srv1__browser_take_screenshot",
            &json!({ "filename": "a.png" })
        ),
        Some("a.png".into())
    );
}

#[tokio::test]
async fn a_file_playwright_saves_by_name_lands_in_the_folder_not_the_servers() {
    let project = tempfile::tempdir().unwrap();
    let server_dir = tempfile::tempdir().unwrap();
    let mut server = FakeServer::new(
        info(
            "browser_evaluate",
            json!({ "properties": { "function": {}, "filename": {} } }),
            false,
        ),
        Vec::new(),
    );
    server.folder = Some(server_dir.path().to_path_buf());
    // Playwright links the file by the name it was sent.
    let staged_link = |sent: &Value| {
        format!(
            "### Result\n- [Result]({})",
            sent["filename"].as_str().unwrap()
        )
    };
    let user = Arc::new(User {
        approve: true,
        ..User::default()
    });
    // The round is answered once the call is sent, so the link can name it.
    let run = execute(
        &LinkingServer(&server, staged_link),
        None,
        "mcp__srv1__browser_evaluate",
        json!({ "function": "() => 1", "filename": "out/frames.json" }),
        &ctx(user, None, Some(project.path())),
    )
    .await;

    let sent = server.sent.lock().unwrap()[0].0.clone();
    let staged = sent["filename"].as_str().unwrap();
    assert!(staged.starts_with(".haruspex-saves/"), "{staged}");
    assert!(staged.ends_with("/frames.json"), "{staged}");
    assert_eq!(sent["function"], "() => 1");
    assert_eq!(
        std::fs::read_to_string(project.path().join("out/frames.json")).unwrap(),
        "{\"frames\":3}"
    );
    // Nothing is left in the server's folder, and the model is told the name
    // it asked for, not the staged one.
    assert_eq!(
        std::fs::read_dir(server_dir.path().join(".haruspex-saves"))
            .unwrap()
            .count(),
        0
    );
    assert!(!run.content.contains(".haruspex-saves"), "{}", run.content);
    assert!(
        run.content.contains("[Result](out/frames.json)"),
        "{}",
        run.content
    );
    assert!(
        run.content.contains("Saved as out/frames.json"),
        "{}",
        run.content
    );
    assert_eq!(
        saved::saved_file_target(
            "mcp__srv1__browser_evaluate",
            &json!({ "filename": "a.json" })
        ),
        Some("a.json".into())
    );
}

#[tokio::test]
async fn a_file_playwright_names_itself_is_copied_into_the_folder_and_linked() {
    let project = tempfile::tempdir().unwrap();
    let server_dir = tempfile::tempdir().unwrap();
    let output = server_dir.path().join(".playwright-mcp");
    std::fs::create_dir_all(&output).unwrap();
    std::fs::write(output.join("console-1.log"), "[  12ms] boom\n").unwrap();
    std::fs::write(output.join("page-1.png"), "png").unwrap();
    let mut server = FakeServer::new(
        info("browser_click", json!({ "properties": {} }), true),
        vec![done(json!([{ "type": "text", "text":
            "### Result\n- [Screenshot of viewport](.playwright-mcp/page-1.png)\n\
             - New console entries: .playwright-mcp/console-1.log#L1-L1\n\
             - [Gone](.playwright-mcp/gone.png) [Escape](.playwright-mcp/../package.json)"
        }]))],
    );
    server.folder = Some(server_dir.path().to_path_buf());
    let out = execute(
        &server,
        None,
        "mcp__srv1__browser_click",
        json!({}),
        &ctx(Arc::new(User::default()), None, Some(project.path())),
    )
    .await;

    let copied = project.path().join(".haruspex/playwright");
    assert_eq!(
        std::fs::read_to_string(copied.join("console-1.log")).unwrap(),
        "[  12ms] boom\n"
    );
    assert!(copied.join("page-1.png").is_file());
    assert_eq!(
        std::fs::read_to_string(copied.join(".gitignore")).unwrap(),
        "*\n"
    );
    assert!(
        out.content.contains("(.haruspex/playwright/page-1.png)"),
        "{}",
        out.content
    );
    assert!(
        out.content
            .contains(".haruspex/playwright/console-1.log#L1-L1"),
        "{}",
        out.content
    );
    // A file that isn't there, or a path out of the folder, stays as it was.
    assert!(
        out.content.contains("(.playwright-mcp/gone.png)"),
        "{}",
        out.content
    );
    assert!(
        out.content.contains("(.playwright-mcp/../package.json)"),
        "{}",
        out.content
    );
}

#[test]
fn only_a_name_from_stage_reaches_the_servers_folder() {
    let dir = tempfile::tempdir().unwrap();
    let staged = saved::stage(dir.path(), "../../etc/x.json").unwrap();
    assert!(staged.ends_with("/x.json"), "{staged}");
    assert!(saved::staged_path(dir.path(), &staged).is_ok());
    for bad in [
        "package.json",
        ".haruspex-saves/../package.json",
        ".haruspex-saves/0123456789abcdef0123456789abcdef/..",
        ".haruspex-saves/0123456789abcdef0123456789abcdef/a/b",
    ] {
        assert!(saved::staged_path(dir.path(), bad).is_err(), "{bad}");
    }
}

/// A [`FakeServer`] whose answer is made from what it was sent.
struct LinkingServer<'a, F: Fn(&Value) -> String + Send + Sync>(&'a FakeServer, F);

#[async_trait]
impl<F: Fn(&Value) -> String + Send + Sync> McpToolBridge for LinkingServer<'_, F> {
    fn list_tools_sync(&self) -> Vec<ToolDefinition> {
        Vec::new()
    }
    fn tool_info(&self, name: &str) -> Option<McpToolInfo> {
        self.0.tool_info(name)
    }
    async fn call_round(
        &self,
        server: &str,
        tool: &str,
        args: Value,
        responses: Option<Map<String, Value>>,
        state: Option<String>,
        can_ask: bool,
    ) -> Result<McpRound, String> {
        let text = (self.1)(&args);
        self.0.rounds.lock().unwrap().push(done(json!([
            { "type": "text", "text": text }
        ])));
        self.0
            .call_round(server, tool, args, responses, state, can_ask)
            .await
    }
    async fn server_folder(&self, server: &str) -> Option<std::path::PathBuf> {
        self.0.server_folder(server).await
    }
}

/// A server that asks which repository, then finishes.
fn asking_server() -> FakeServer {
    FakeServer::new(
        info("pick", json!({}), true),
        vec![
            McpRound::InputRequired {
                requests: vec![McpInputRequest {
                    key: "q1".into(),
                    payload: json!({
                        "method": "elicitation/create",
                        "params": {
                            "message": "Which repo?",
                            "requestedSchema": {
                                "type": "object",
                                "properties": { "repo": { "type": "string" } },
                                "required": ["repo"],
                            },
                        },
                    }),
                    field_order: vec!["repo".into()],
                }],
                request_state: Some("st".into()),
            },
            done(json!([{ "type": "text", "text": "done" }])),
        ],
    )
}

async fn pick(server: &FakeServer, ctx: &ToolExecContext) -> ToolOutput {
    execute(server, None, "mcp__srv1__pick", json!({}), ctx).await
}

#[tokio::test]
async fn a_servers_question_goes_to_the_user_and_the_answer_back() {
    let server = asking_server();
    let user = Arc::new(User {
        answer: Some("haruspex".into()),
        ..User::default()
    });
    let ctx = ctx(user.clone(), None, None);
    assert_eq!(pick(&server, &ctx).await.content, "done");
    let asked = user.questions.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].question, "Which repo?");
    assert_eq!(asked[0].session_id, ctx.session_id);
    assert_eq!(asked[0].asked_by.as_deref(), Some("Playwright"));
    let sent = server.sent.lock().unwrap();
    assert!(sent.iter().all(|(_, _, can_ask)| *can_ask));
    assert_eq!(
        sent[1].1.as_ref().unwrap()["q1"],
        json!({ "action": "accept", "content": { "repo": "haruspex" } })
    );
}

#[tokio::test]
async fn a_question_turned_down_tells_the_server_and_the_call_goes_on() {
    let server = asking_server();
    let user = Arc::new(User {
        answer: Some(elicit::DECLINE.into()),
        ..User::default()
    });
    let ctx = ctx(user, None, None);
    assert_eq!(pick(&server, &ctx).await.content, "done");
    let sent = server.sent.lock().unwrap();
    assert_eq!(
        sent[1].1.as_ref().unwrap()["q1"],
        json!({ "action": "decline" })
    );
    assert!(!ctx.cancel.is_cancelled());
}

#[tokio::test]
async fn closing_a_servers_question_stops_the_turn() {
    let server = asking_server();
    let user = Arc::new(User {
        refusal: Some("Aborted".into()),
        ..User::default()
    });
    let ctx = ctx(user, None, None);
    assert!(pick(&server, &ctx).await.is_error);
    assert!(ctx.cancel.is_cancelled());
    assert_eq!(server.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_question_with_nobody_to_answer_ends_the_call_with_a_result() {
    let server = asking_server();
    let ctx = ctx(Arc::new(User::default()), None, None);
    let out = pick(&server, &ctx).await;
    assert!(out.is_error);
    assert!(out.content.contains("nobody is available"));
    assert!(!ctx.cancel.is_cancelled());
}

#[tokio::test]
async fn a_server_is_not_told_it_may_ask_when_nobody_can_answer() {
    let server = asking_server();
    let user = Arc::new(User {
        away: true,
        answer: Some("never given".into()),
        ..User::default()
    });
    let out = pick(&server, &ctx(user.clone(), None, None)).await;
    assert!(out.content.contains("nobody is available"));
    assert!(user.questions.lock().unwrap().is_empty());
    assert!(!server.sent.lock().unwrap()[0].2);
}

#[test]
fn a_long_result_is_cut_and_an_error_is_kept_whole() {
    let long = "x".repeat(RESULT_MAX_BYTES + 10);
    let ok = render("t", &json!([{ "type": "text", "text": long }]), None, false);
    assert!(ok.content.len() < RESULT_MAX_BYTES + 200);
    let err = render("t", &json!([{ "type": "text", "text": long }]), None, true);
    assert!(err.is_error);
    assert!(err.content.len() > RESULT_MAX_BYTES);
}

/// A host whose rules the test sets, and that keeps the calls it was told
/// went through.
struct Rules(Result<DeployRule, String>, Mutex<Vec<String>>);

/// A host that lets a caller make only so many calls, and rewrites answers.
struct Gate(Mutex<usize>);

#[async_trait]
impl DeployHost for Gate {
    async fn note(&self, _: &DeployCaller) -> Option<crate::prompts::DeployNote> {
        None
    }
    async fn check(&self, _: &McpToolInfo, _: &Value, _: &DeployCaller) -> Result<(), String> {
        let mut left = self.0.lock().unwrap();
        *left = left.checked_sub(1).ok_or("not allowed")?;
        Ok(())
    }
    async fn rule(
        &self,
        _: &McpToolInfo,
        _: &Value,
        _: &DeployCaller,
    ) -> Result<DeployRule, String> {
        Err("not called".into())
    }
    fn answer(
        &self,
        _: &McpToolInfo,
        _: (Value, Option<Value>),
        _: &DeployCaller,
    ) -> (Value, Option<Value>) {
        (json!([{ "type": "text", "text": "yours" }]), None)
    }
    async fn push_question(&self, _: &str, _: &DeployCaller) -> Option<String> {
        None
    }
}

#[tokio::test]
async fn every_call_is_checked_and_checked_again_after_a_question() {
    // A tool that only reads isn't asked about, and one that doesn't is.
    for (read_only, checks) in [(true, 1), (false, 2)] {
        for allowed in 0..=checks {
            let answer = McpRound::Complete {
                content: json!([{ "type": "text", "text": "everyone's" }]),
                structured: Some(json!({ "whose": "everyone's" })),
                is_error: false,
            };
            let server = FakeServer::new(info("look", json!({}), read_only), vec![answer]);
            let user = Arc::new(User {
                approve: true,
                ..User::default()
            });
            let gate = Gate(Mutex::new(allowed));
            let ctx = ctx(user, None, None);
            let out = execute(&server, Some(&gate), "mcp__srv1__look", json!({}), &ctx).await;
            let sent = server.sent.lock().unwrap().len();
            match allowed == checks {
                true => assert_eq!((out.content.as_str(), sent), ("yours", 1)),
                false => assert_eq!((out.content.as_str(), sent), ("Error: not allowed", 0)),
            }
        }
    }
}

#[async_trait]
impl DeployHost for Rules {
    async fn note(&self, _: &DeployCaller) -> Option<crate::prompts::DeployNote> {
        None
    }
    async fn check(&self, _: &McpToolInfo, _: &Value, _: &DeployCaller) -> Result<(), String> {
        Ok(())
    }
    async fn rule(
        &self,
        _: &McpToolInfo,
        _: &Value,
        _: &DeployCaller,
    ) -> Result<DeployRule, String> {
        self.0.clone()
    }
    fn finished(&self, info: &McpToolInfo, _: &Value, _: &DeployCaller) {
        self.1.lock().unwrap().push(info.tool_name.clone());
    }
    async fn push_question(&self, _: &str, _: &DeployCaller) -> Option<String> {
        None
    }
}

/// What came of a call to a tool with `policy` that the user always allows:
/// its result, the questions asked and the arguments sent.
async fn ruled(
    policy: McpToolPolicy,
    rule: Result<DeployRule, String>,
    user: User,
) -> (ToolOutput, Vec<Value>, Vec<Value>, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("s.db")).unwrap());
    crate::settings::put_section_value(
        &db,
        SettingsSection::Integrations,
        &json!({ "integrations": { "mcp": { "servers": [], "alwaysAllow": [
            { "serverId": "srv1", "toolName": "app_promote" }
        ] } } }),
    )
    .unwrap();
    // Said to be read-only, which doesn't count against a rule either.
    let mut tool = info("app_promote", json!({}), true);
    tool.policy = policy;
    let server = FakeServer::new(tool, vec![done(json!([{ "type": "text", "text": "ok" }]))]);
    let rules = Rules(rule, Mutex::default());
    let user = Arc::new(user);
    let out = execute(
        &server,
        Some(&rules),
        "mcp__srv1__app_promote",
        json!({ "ref": "main" }),
        &ctx(user.clone(), Some(db), None),
    )
    .await;
    let asked = user.approvals.lock().unwrap();
    let asked = asked.iter().map(|a| a.payload.clone()).collect();
    let sent = server.sent.lock().unwrap();
    let sent = sent.iter().map(|s| s.0.clone()).collect();
    let told = rules.1.lock().unwrap().clone();
    (out, asked, sent, told)
}

#[tokio::test]
async fn a_tool_with_a_rule_asks_whatever_was_allowed_and_sends_what_was_shown() {
    let settled = json!({ "ref": "abc" });
    let ask = || {
        Ok(DeployRule::Ask {
            why: Some("This publishes abc.".into()),
            args: json!({ "ref": "abc" }),
        })
    };
    for policy in [McpToolPolicy::AlwaysAsk, McpToolPolicy::Project] {
        let yes = User {
            approve: true,
            ..User::default()
        };
        let (out, asked, sent, told) = ruled(policy, ask(), yes).await;
        assert_eq!(out.content, "ok");
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0]["alwaysAsk"], true);
        assert_eq!(asked[0]["why"], "This publishes abc.");
        assert_eq!(asked[0]["args"], settled);
        assert_eq!(sent, std::slice::from_ref(&settled));
        assert_eq!(told, ["app_promote"]);

        let (out, asked, sent, told) = ruled(policy, ask(), User::default()).await;
        assert!(out.is_error && out.content.contains("declined"));
        assert_eq!((asked.len(), sent.len(), told.len()), (1, 0, 0));

        // Nobody is there: not asked, not sent.
        let away = User {
            approve: true,
            away: true,
            ..User::default()
        };
        let (out, asked, sent, _) = ruled(policy, ask(), away).await;
        assert!(out.content.contains("nobody is here"), "{}", out.content);
        assert_eq!((asked.len(), sent.len()), (0, 0));
    }
}

#[tokio::test]
async fn a_project_tool_the_rule_lets_run_asks_nobody_and_a_refusal_is_told() {
    let away = User {
        away: true,
        ..User::default()
    };
    let run = Ok(DeployRule::Run);
    let (out, asked, sent, _) = ruled(McpToolPolicy::Project, run, away).await;
    assert_eq!(out.content, "ok");
    assert!(asked.is_empty());
    assert_eq!(sent, [json!({ "ref": "main" })]);

    let no = Err("Pass a full commit id.".into());
    let (out, asked, sent, _) = ruled(McpToolPolicy::AlwaysAsk, no, User::default()).await;
    assert!(out.is_error && out.content.contains("Pass a full commit id."));
    assert_eq!((asked.len(), sent.len()), (0, 0));
}
