//! Clips for jobs: the core's [`JobVideoHost`] over the video router.
//!
//! What the window's video sequence job reaches in `src/lib/videogen/`, as
//! Rust, for when the job runs in the core. It uses the same video models of
//! Settings → Video generation that `generate_video` uses with no window,
//! and the same backends.
//!
//! - [`JobVideoHost::models`] is `videoEntries`: the models that are on.
//! - [`JobVideoHost::capabilities`] is `readyEntry`: the model asked now.
//!   What it says is not saved to Settings, as the window does; the window
//!   saves it the next time it asks.
//! - [`JobVideoHost::generate`] with a model is that model's `generate`; with
//!   none it is `routeVideo` and `generatePassingOn`.
//! - [`JobVideoHost::resume`] and [`JobVideoHost::release`] go to the server
//!   the handle names.
//!
//! A job's clips belong to no chat, so the cache keeps them as it keeps any
//! clip nothing links.

use std::sync::Arc;

use async_trait::async_trait;
use haruspex_core::db::{Database, UserDb};
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_video::{
    need_of, VideoCaps, VideoError, VideoErrorKind, VideoJobHandle, VideoModel, VideoRequest,
    VideoResult, VideoUpdate,
};
use haruspex_core::scope::UserScope;

use super::setting;
use super::video::{
    app_env, entries_on, generate_on, generate_passing_on, read_entries, ready_caps, release_on,
    resume_on, route, Entry, Env, Owner, Run,
};
use super::MediaHost;

/// The app's video models, as a job makes clips with them.
pub struct AppJobVideo {
    host: MediaHost,
    db: Database,
    /// Whose tables what a job makes is kept in: the run's owner.
    user: UserDb,
}

impl AppJobVideo {
    pub fn new(host: MediaHost, db: Database, user: UserDb) -> Self {
        Self { host, db, user }
    }

    fn env(&self) -> Result<Env, VideoError> {
        app_env(&self.host, &self.db, &self.user)
            .map_err(|e| VideoError::new(VideoErrorKind::Unconfigured, e))
    }
}

/// The host the core is given: one for each run's owner.
pub fn host(
    host: MediaHost,
    db: Database,
) -> haruspex_core::HostFor<dyn haruspex_core::job_video::JobVideoHost> {
    Arc::new(move |scope: &UserScope| {
        Arc::new(AppJobVideo::new(
            host.for_user(scope.user_id()),
            db.clone(),
            scope.db.clone(),
        )) as Arc<dyn haruspex_core::job_video::JobVideoHost>
    })
}

/// The video models that are on, as a job sees them.
pub fn models_of(saved: Option<&serde_json::Value>) -> Vec<VideoModel> {
    read_entries(saved)
        .iter()
        .filter(|e| !e.disabled)
        .map(Entry::as_model)
        .collect()
}

fn gone() -> VideoError {
    VideoError::new(
        VideoErrorKind::Unconfigured,
        "The job's video model is no longer in Settings → Video generation; choose another in the job.",
    )
}

/// What the model `id` among `on` can do now.
pub async fn capabilities_with(on: &[Entry], id: &str, env: &Env) -> Result<VideoCaps, VideoError> {
    let entry = on.iter().find(|e| e.id == id).ok_or_else(gone)?;
    ready_caps(entry, env, &CancellationToken::new()).await
}

/// One clip on the model `id` among `on`, or with `None` on the first that
/// can make it.
pub async fn generate_with(
    on: &[Entry],
    id: Option<&str>,
    request: &VideoRequest,
    run: Run<'_>,
) -> Result<(VideoResult, Option<VideoJobHandle>), VideoError> {
    if let Some(id) = id {
        let entry = on.iter().find(|e| e.id == id).ok_or_else(gone)?;
        return generate_on(entry, request, run).await;
    }
    let need = need_of(request, false);
    let routed = route(on, &need, None, &[], run.env, run.cancel).await?;
    let passed = generate_passing_on(on, routed, request, false, false, run).await?;
    Ok((passed.made, passed.handle))
}

/// Follow `handle`'s job, naming the model it was sent for when `on` still
/// has it.
pub async fn resume_with(
    on: &[Entry],
    handle: &VideoJobHandle,
    request: &VideoRequest,
    run: Run<'_>,
) -> Result<VideoResult, VideoError> {
    let entry = on
        .iter()
        .find(|e| e.id == handle.entry_id && e.backend == handle.backend);
    resume_on(entry, handle, request, run).await
}

#[async_trait]
impl haruspex_core::job_video::JobVideoHost for AppJobVideo {
    fn models(&self) -> Vec<VideoModel> {
        models_of(setting(&self.db, "videoModels").as_ref())
    }

    async fn capabilities(&self, model_id: &str) -> Result<VideoCaps, VideoError> {
        let env = self.env()?;
        capabilities_with(&entries_on(&self.db).await, model_id, &env).await
    }

    async fn generate(
        &self,
        model_id: Option<&str>,
        request: &VideoRequest,
        on: &(dyn Fn(VideoUpdate) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<(VideoResult, Option<VideoJobHandle>), VideoError> {
        let env = self.env()?;
        let owner = Owner::default();
        let run = Run {
            owner: &owner,
            on,
            cancel,
            env: &env,
        };
        generate_with(&entries_on(&self.db).await, model_id, request, run).await
    }

    async fn resume(
        &self,
        handle: &VideoJobHandle,
        request: &VideoRequest,
        on: &(dyn Fn(VideoUpdate) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<VideoResult, VideoError> {
        let env = self.env()?;
        let owner = Owner::default();
        let run = Run {
            owner: &owner,
            on,
            cancel,
            env: &env,
        };
        resume_with(&entries_on(&self.db).await, handle, request, run).await
    }

    async fn release(&self, handle: &VideoJobHandle) {
        match self.env() {
            Ok(env) => release_on(handle, &env).await,
            Err(e) => log::warn!("kept clip not released: {e}"),
        }
    }
}
