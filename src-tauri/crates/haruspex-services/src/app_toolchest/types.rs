//! What App Toolchest's tools answer, as far as Haruspex reads it.
//!
//! The server is updated apart from Haruspex, so every type takes fields it
//! doesn't know, and a job type, step or status it has never heard of.

use serde::Deserialize;

/// A status word. Kept as sent, so an unknown one can still be shown.
pub type Word = String;

#[derive(Clone, Debug, Deserialize)]
pub struct TemplatesList {
    pub templates: Vec<Template>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Template {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub stack: String,
    /// What keeps the app's data, or none.
    #[serde(default)]
    pub backend: Option<String>,
    /// Whether an app can start without code, for a project that has some.
    #[serde(default)]
    pub supports_empty: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppsList {
    #[serde(default)]
    pub can_create_apps: bool,
    #[serde(default)]
    pub apps: Vec<AppSummary>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSummary {
    pub name: String,
    #[serde(default, rename = "app_id")]
    pub app_id: Option<String>,
    #[serde(default)]
    pub status: Word,
    #[serde(default)]
    pub preview_url: Option<String>,
    #[serde(default)]
    pub live_url: Option<String>,
    #[serde(default)]
    pub preview_commit: Option<String>,
    #[serde(default)]
    pub live_commit: Option<String>,
}

/// What `apps_lookup` knows of an app.
#[derive(Clone, Debug, Deserialize)]
pub struct AppLookup {
    /// `exists`; `no_access`: this connection may not use it; `gone`: no app
    /// has that id; `unknown`: the request made none.
    pub result: Word,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub status: Word,
}

/// A job a tool started: ask [`Job`] for how it goes.
#[derive(Clone, Debug, Deserialize)]
pub struct JobStarted {
    pub job_id: String,
    /// The app it makes, when it makes one.
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub status: Word,
}

/// How to reach an app's repository. It holds a token that can push, so it
/// has no way to be serialized and its `Debug` leaves the token out.
#[derive(Clone, Deserialize)]
pub struct AppConnection {
    pub app: String,
    /// Without the token.
    pub git_url: String,
    pub username: String,
    pub token: String,
}

impl std::fmt::Debug for AppConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppConnection")
            .field("app", &self.app)
            .field("git_url", &self.git_url)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub app: String,
    #[serde(default)]
    pub status: Word,
    #[serde(default)]
    pub status_detail: Option<String>,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub backend: Option<String>,
    /// Whether preview and live have data of their own. None: unknown, as
    /// when the app isn't running or the server is too old to say.
    #[serde(default, rename = "split_data")]
    pub split_data: Option<bool>,
    #[serde(default)]
    pub preview_url: Option<String>,
    #[serde(default)]
    pub live_url: Option<String>,
    #[serde(default)]
    pub preview_commit: Option<String>,
    #[serde(default)]
    pub live_commit: Option<String>,
}

impl AppStatus {
    /// Whether a change to the preview's data may reach a live site.
    pub fn shares_live_data(&self) -> bool {
        self.backend.as_deref() != Some("none")
            && self.split_data != Some(true)
            && self.live_commit.is_some()
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSyncStatus {
    pub app: String,
    /// `synced`, `syncing`, `failed`, `waiting_for_first_push`, or newer.
    #[serde(default)]
    pub state: Word,
    #[serde(default)]
    pub main_head: Option<String>,
    #[serde(default)]
    pub preview_commit: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
    /// What the container did last: a failed sync says why.
    #[serde(default)]
    pub last_job: Option<SyncJob>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncJob {
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub log_tail: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AppPromotions {
    pub promotions: Vec<Promotion>,
}

/// A version that was published, or failed to be.
#[derive(Clone, Debug, Deserialize)]
pub struct Promotion {
    pub id: i64,
    pub commit: String,
    /// `live`, `superseded` (it can be put back), `failed`, or another.
    #[serde(default)]
    pub status: Word,
}

/// A background job as `job_status` reports it.
#[derive(Clone, Debug, Deserialize)]
pub struct Job {
    pub job_id: String,
    #[serde(default, rename = "type")]
    pub kind: Word,
    #[serde(default)]
    pub app: Option<String>,
    pub status: Word,
    #[serde(default)]
    pub cancel_requested: bool,
    #[serde(default)]
    pub step: Option<String>,
    #[serde(default)]
    pub result: Option<serde_json::Value>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub log_tail: Option<String>,
}

impl Job {
    /// Whether the job has ended. A status this build doesn't know counts as
    /// still going: only these three are final.
    pub fn ended(&self) -> bool {
        matches!(self.status.as_str(), "succeeded" | "failed" | "cancelled")
    }

    pub fn succeeded(&self) -> bool {
        self.status == "succeeded"
    }
}
