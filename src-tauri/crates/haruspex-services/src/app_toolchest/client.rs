//! Calling App Toolchest's tools from Haruspex itself, rather than for a
//! model. Results are decoded into [`super::types`] and never logged:
//! `app_connect` answers with a git token.

use std::fmt;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};

use super::types::{
    AppConnection, AppLookup, AppPromotions, AppStatus, AppSyncStatus, AppsList, Job, JobStarted,
    TemplatesList,
};
use crate::mcp::types::McpCallOutcome;
use crate::mcp::{oauth, process, McpSupervisor};
use crate::sidecar_util::SidecarStatus;

/// How long one `job_status` call lets the server wait for the job to end.
/// Short: it answers at the end only, and its step is shown meanwhile.
const JOB_WAIT_SECS: u32 = 2;

/// Between two `job_status` calls, for a server that answers at once.
const JOB_PAUSE: Duration = Duration::from_secs(1);

/// Why a call has no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientError {
    /// The user has to sign in again.
    SignIn,
    /// The server didn't answer, or isn't connected.
    Offline(String),
    /// The tool said no, in its own words.
    Refused(String),
    /// The answer isn't one this build reads. Names the tool only.
    Unreadable(&'static str),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SignIn => write!(f, "Sign in to App Toolchest in Settings → Code."),
            Self::Offline(why) => write!(f, "App Toolchest doesn't answer: {why}"),
            Self::Refused(why) => f.write_str(why),
            Self::Unreadable(tool) => {
                write!(f, "App Toolchest's answer to {tool} couldn't be read.")
            }
        }
    }
}

impl From<ClientError> for String {
    fn from(e: ClientError) -> Self {
        e.to_string()
    }
}

/// The connected App Toolchest: the running MCP server `id`.
pub struct AppToolchest<'a> {
    supervisor: &'a McpSupervisor,
    id: &'a str,
}

impl<'a> AppToolchest<'a> {
    pub fn new(supervisor: &'a McpSupervisor, id: &'a str) -> Self {
        Self { supervisor, id }
    }

    /// Whether the server has the tool `name`.
    pub async fn has_tool(&self, name: &str) -> Result<bool, ClientError> {
        match self.supervisor.list_tools(self.id).await {
            Ok(tools) => Ok(tools.iter().any(|t| t.name == name)),
            Err(e) => Err(self.failed(e).await),
        }
    }

    pub async fn templates_list(&self) -> Result<TemplatesList, ClientError> {
        self.call("templates_list", json!({})).await
    }

    pub async fn apps_list(&self) -> Result<AppsList, ClientError> {
        self.call("apps_list", json!({})).await
    }

    /// Start making an app. `empty`: without starter code, for a project
    /// that has its own. `request`: an id of Haruspex's own, which
    /// [`Self::lookup_request`] finds the app by.
    pub async fn apps_create(
        &self,
        name: &str,
        template: &str,
        empty: bool,
        request: Option<&str>,
    ) -> Result<JobStarted, ClientError> {
        let mut args = json!({"name": name, "template": template, "empty": empty});
        if let Some(request) = request {
            args["request_id"] = json!(request);
        }
        self.call("apps_create", args).await
    }

    /// The app that has `app_id`, whatever its name.
    pub async fn lookup_app(&self, app_id: &str) -> Result<AppLookup, ClientError> {
        self.call("apps_lookup", json!({"app_id": app_id})).await
    }

    /// The app that `request` made.
    pub async fn lookup_request(&self, request: &str) -> Result<AppLookup, ClientError> {
        self.call("apps_lookup", json!({"request_id": request}))
            .await
    }

    /// A git address and token for `app`. `replace` revokes the ones this
    /// connection got before.
    pub async fn app_connect(
        &self,
        app: &str,
        replace: bool,
    ) -> Result<AppConnection, ClientError> {
        self.call("app_connect", json!({"app": app, "replace": replace}))
            .await
    }

    pub async fn app_status(&self, app: &str) -> Result<AppStatus, ClientError> {
        self.call("app_status", json!({"app": app})).await
    }

    pub async fn app_sync_status(&self, app: &str) -> Result<AppSyncStatus, ClientError> {
        self.call("app_sync_status", json!({"app": app})).await
    }

    /// The app's newest promotions, the newest first.
    pub async fn app_promotions(&self, app: &str) -> Result<AppPromotions, ClientError> {
        self.call("app_promotions", json!({"app": app, "limit": 100}))
            .await
    }

    /// Start publishing `commit` of `app` to its live address.
    pub async fn app_promote(&self, app: &str, commit: &str) -> Result<JobStarted, ClientError> {
        self.call("app_promote", json!({"app": app, "ref": commit}))
            .await
    }

    /// How a job goes, waiting up to `wait_sec` for it to end.
    pub async fn job_status(&self, job_id: &str, wait_sec: u32) -> Result<Job, ClientError> {
        self.call(
            "job_status",
            json!({"job_id": job_id, "wait_sec": wait_sec}),
        )
        .await
    }

    pub async fn job_cancel(&self, job_id: &str) -> Result<Job, ClientError> {
        self.call("job_cancel", json!({"job_id": job_id})).await
    }

    /// Wait for a job to end, however long it takes, telling `progress` how
    /// it goes. The server ends every job itself; the caller drops this to
    /// stop waiting.
    pub async fn wait_for_job(
        &self,
        job_id: &str,
        mut progress: impl FnMut(&Job) + Send,
    ) -> Result<Job, ClientError> {
        loop {
            let job = self.job_status(job_id, JOB_WAIT_SECS).await?;
            progress(&job);
            if job.ended() {
                return Ok(job);
            }
            tokio::time::sleep(JOB_PAUSE).await;
        }
    }

    async fn call<T: DeserializeOwned>(
        &self,
        tool: &'static str,
        args: Value,
    ) -> Result<T, ClientError> {
        let args: Option<Map<String, Value>> = args.as_object().cloned();
        let outcome = self
            .supervisor
            .call_tool(self.id, tool, args, None, None, false)
            .await;
        match outcome {
            Ok(McpCallOutcome::Complete {
                content, is_error, ..
            }) => {
                let text = text_of(&content);
                if is_error {
                    return Err(ClientError::Refused(text));
                }
                // The parser's own message can quote the answer: dropped.
                serde_json::from_str(&text).map_err(|_| ClientError::Unreadable(tool))
            }
            // Nobody is there to answer, and it was told so.
            Ok(McpCallOutcome::InputRequired { .. }) => Err(ClientError::Unreadable(tool)),
            Err(e) => Err(self.failed(e).await),
        }
    }

    /// What a failed round trip means: a call refused for want of a sign-in
    /// leaves the server stopped with that as its reason.
    async fn failed(&self, error: String) -> ClientError {
        let reason = match self.supervisor.status(self.id).await {
            SidecarStatus::Error(reason) => reason,
            _ => error,
        };
        if reason.starts_with(oauth::SIGN_IN_REQUIRED) || process::is_auth_required(&reason) {
            ClientError::SignIn
        } else {
            ClientError::Offline(reason)
        }
    }
}

/// The text parts of a tool's `content`.
pub(super) fn text_of(content: &Value) -> String {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::super::mock::{connected, Mock};
    use super::*;

    #[tokio::test]
    async fn answers_are_decoded_with_words_this_build_doesnt_know() {
        let (sup, _server) = connected(Mock::default()).await;
        let at = AppToolchest::new(&sup, "at");

        let apps = at.apps_list().await.unwrap();
        assert_eq!(apps.apps[0].status, "hibernating");
        assert_eq!(at.templates_list().await.unwrap().templates[0].id, "static");
        assert_eq!(at.app_status("notes").await.unwrap().split_data, Some(true));
        assert_eq!(at.app_sync_status("notes").await.unwrap().state, "synced");

        let job = at.job_status("odd", 0).await.unwrap();
        assert_eq!(
            (job.kind.as_str(), job.status.as_str()),
            ("teleport", "folding")
        );
        assert_eq!(job.step.as_deref(), Some("unfold"));
        assert!(!job.ended());
    }

    #[tokio::test]
    async fn a_job_is_waited_for_until_it_ends() {
        let (sup, _server) = connected(Mock::default()).await;
        let at = AppToolchest::new(&sup, "at");
        let started = at
            .apps_create("notes", "static", false, None)
            .await
            .unwrap();
        let mut steps = Vec::new();
        let job = at
            .wait_for_job(&started.job_id, |j| steps.push(j.status.clone()))
            .await
            .unwrap();
        assert!(job.succeeded());
        assert_eq!(steps, ["running", "succeeded"]);
    }

    #[tokio::test]
    async fn a_tools_refusal_is_its_own_words() {
        let (sup, _server) = connected(Mock::default()).await;
        let err = AppToolchest::new(&sup, "at")
            .app_promote("notes", "main")
            .await
            .unwrap_err();
        assert_eq!(err, ClientError::Refused("Nothing to promote.".into()));
    }

    #[tokio::test]
    async fn a_git_token_is_in_no_message() {
        let (sup, _server) = connected(Mock::default()).await;
        let at = AppToolchest::new(&sup, "at");
        let got = at.app_connect("notes", false).await.unwrap();
        assert_eq!(got.token, "s3cret-token");
        assert!(!format!("{got:?}").contains("s3cret"));
        // An answer of another shape, whose parse error would quote it.
        let err = at.app_connect("odd", false).await.unwrap_err();
        assert_eq!(err, ClientError::Unreadable("app_connect"));
        assert!(!sup.logs("at").await.join("\n").contains("s3cret"));
    }
}
