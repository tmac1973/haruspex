//! What is being done to each person's apps right now, so that it can be
//! stopped when an app is taken from them ([`super::takeover`]).

use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use haruspex_core::inference::CancellationToken;

use super::client::{AppToolchest, ClientError};
use crate::sync_util::LockExt;

/// How long stopped work may take to end.
pub(super) const ENDS_WITHIN: Duration = Duration::from_secs(30);
const PAUSE: Duration = Duration::from_millis(50);

struct Work {
    id: uuid::Uuid,
    user: String,
    app: String,
    cancel: CancellationToken,
}

/// A job a person's agent started on App Toolchest.
#[derive(Clone, PartialEq)]
struct Started {
    user: String,
    app: String,
    job: String,
}

static UNDER_WAY: LazyLock<Mutex<Vec<Work>>> = LazyLock::new(Mutex::default);
static JOBS: LazyLock<Mutex<Vec<Started>>> = LazyLock::new(Mutex::default);

/// How many of a person's latest jobs are remembered. More are never running
/// at once.
const MOST_JOBS: usize = 50;

/// Work under way, until this is dropped.
pub(super) struct Guard(uuid::Uuid);

impl Drop for Guard {
    fn drop(&mut self) {
        UNDER_WAY.lock_or_recover().retain(|w| w.id != self.0);
    }
}

/// `user` works on `app`, and stops when `cancel` says so. Whether they may
/// is checked after this, so that no change in between is missed.
pub(super) fn begin(user: Option<&str>, app: &str, cancel: &CancellationToken) -> Guard {
    let id = uuid::Uuid::new_v4();
    if let Some(user) = user {
        UNDER_WAY.lock_or_recover().push(Work {
            id,
            user: user.to_string(),
            app: app.to_string(),
            cancel: cancel.clone(),
        });
    }
    Guard(id)
}

/// `user`'s agent started `job` for `app`.
pub(super) fn started(user: &str, app: &str, job: &str) {
    let mut jobs = JOBS.lock_or_recover();
    jobs.push(Started {
        user: user.into(),
        app: app.into(),
        job: job.into(),
    });
    let theirs = jobs.iter().filter(|j| j.user == user).count();
    if theirs > MOST_JOBS {
        if let Some(oldest) = jobs.iter().position(|j| j.user == user) {
            jobs.remove(oldest);
        }
    }
}

/// Stop what `user` does to `app`, and wait until it has.
pub(super) async fn stop(user: &str, app: &str) -> Result<(), String> {
    let until = tokio::time::Instant::now() + ENDS_WITHIN;
    loop {
        let mut busy = false;
        for work in UNDER_WAY.lock_or_recover().iter() {
            if work.user == user && work.app == app {
                work.cancel.cancel();
                busy = true;
            }
        }
        if !busy {
            return Ok(());
        }
        if tokio::time::Instant::now() >= until {
            return Err(format!("work on {app} is still ending"));
        }
        tokio::time::sleep(PAUSE).await;
    }
}

/// Stop the jobs `user`'s agent started for `app`. One that ended is no error.
pub(super) async fn stop_jobs(
    at: &AppToolchest<'_>,
    user: &str,
    app: &str,
) -> Result<(), ClientError> {
    let mut theirs = JOBS.lock_or_recover().clone();
    theirs.retain(|j| j.user == user && j.app == app);
    for job in theirs {
        match at.job_cancel(&job.job).await {
            Ok(_) | Err(ClientError::Refused(_)) => {}
            Err(e) => return Err(e),
        }
        JOBS.lock_or_recover().retain(|j| *j != job);
    }
    Ok(())
}
