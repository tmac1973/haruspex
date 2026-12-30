//! Who may deploy, and to which apps: the one place that decides.
//!
//! App Toolchest has one sign-in and sees no difference between Haruspex's
//! users, so this does. An admin, the desktop and a server without users may
//! do everything. Anyone else needs `users.may_deploy`, and reaches only the
//! apps `deploy_owners` says are theirs ("held", below). Nothing here is
//! remembered between calls, so a change holds from the next one on.
//!
//! An app is known by the id App Toolchest gave it, never by its name: a name
//! is free again once its app is deleted, and the next app that has it may be
//! anyone's. The server's id is its own as well, so owners stay through a
//! reconnect and a new address.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use haruspex_core::db::{DeployCleanup, DeployOwner, InstanceDb};
use haruspex_core::settings::{get_section_value, SettingsSection};
use serde_json::{json, Value};

use super::client::{AppToolchest, ClientError};
use super::provision::plainly;
use super::targets::Deploy;
use super::{AppToolchestState, AppToolchestStatus};
use crate::sync_util::LockExt;

pub const NOT_PERMITTED: &str = "An admin hasn't given you permission to deploy.";
pub const SOMEONE_ELSES: &str = "This app belongs to someone else.";
pub(super) const TOO_OLD: &str =
    "An admin has to update App Toolchest before others can deploy to it.";

/// Settings' limit on the apps of each user who isn't an admin.
const LIMIT_KEY: &str = "deployMaxAppsPerUser";
const DEFAULT_LIMIT: u32 = 5;

/// Whether `user` is a server user who isn't an admin, whose git runs in the
/// sandbox and whose apps are counted. Fails for one who was removed.
pub fn is_held(db: &InstanceDb, user: Option<&str>) -> Result<bool, String> {
    let Some(id) = user else {
        return Ok(false);
    };
    let user = db.get_user(id)?.ok_or("This user was removed.")?;
    Ok(!user.admin)
}

/// The caller, when they are held; an error when they may not deploy.
pub(super) fn held(d: &Deploy) -> Result<Option<&str>, String> {
    let db = d.scopes.instance();
    match d.user.as_deref() {
        Some(id) if is_held(db, Some(id))? => {
            match db.get_user(id)?.is_some_and(|u| u.may_deploy) {
                true => Ok(Some(id)),
                false => Err(NOT_PERMITTED.into()),
            }
        }
        _ => Ok(None),
    }
}

/// That the caller may deploy at all.
pub fn may_deploy(d: &Deploy) -> Result<(), String> {
    held(d).map(|_| ())
}

/// How the caller stands to the app that has a name now.
#[derive(Debug)]
pub(super) enum Standing {
    Theirs,
    SomeoneElses,
    /// Theirs, and App Toolchest doesn't let Haruspex use it.
    NoAccess,
    /// App Toolchest didn't say.
    Unknown(ClientError),
}

/// How the caller stands to `app`, asked of App Toolchest itself.
pub(super) async fn standing(d: &Deploy, app: &str) -> Result<Standing, String> {
    let Some(user) = held(d)? else {
        return Ok(Standing::Theirs);
    };
    let Ok(server) = d.connection() else {
        return Ok(Standing::Unknown(ClientError::Offline(
            "it isn't connected".into(),
        )));
    };
    let Some(server_id) = server.toolchest_id() else {
        return Err(TOO_OLD.into());
    };
    let at = AppToolchest::new(&d.mcp, &server.id);
    let mut unknown = None;
    for row in rows(d, server_id, user)?
        .into_iter()
        .filter(|r| r.app == app)
    {
        let Some(id) = &row.app_id else {
            continue;
        };
        match at.lookup_app(id).await {
            // Names are unique there, so the app that has this one is it.
            Ok(found) if found.result == "exists" && found.app.as_deref() == Some(app) => {
                return Ok(Standing::Theirs);
            }
            Ok(found) if found.result == "no_access" => return Ok(Standing::NoAccess),
            Ok(found) if found.result == "gone" => forget(d, &row)?,
            Ok(_) => {}
            Err(e) => unknown = Some(e),
        }
    }
    Ok(unknown.map_or(Standing::SomeoneElses, Standing::Unknown))
}

/// That the caller may use `app`. No answer is a no.
pub(super) async fn may_use(d: &Deploy, app: &str) -> Result<(), String> {
    match standing(d, app).await? {
        Standing::Theirs => Ok(()),
        Standing::SomeoneElses => Err(SOMEONE_ELSES.into()),
        Standing::NoAccess => Err(no_access(app)),
        Standing::Unknown(e) => Err(plainly(e)),
    }
}

/// [`may_use`], as an agent hears it: someone else's app and one that isn't
/// there sound the same.
pub(super) async fn agent_may_use(d: &Deploy, app: &str) -> Result<(), String> {
    match standing(d, app).await? {
        Standing::SomeoneElses => Err(format!(
            "The user has no app called '{app}' on App Toolchest. apps_list shows theirs."
        )),
        Standing::Theirs => Ok(()),
        Standing::NoAccess => Err(no_access(app)),
        Standing::Unknown(e) => Err(plainly(e)),
    }
}

/// `listed`, the answer of `apps_list`, with only the caller's own apps, by
/// their ids. Nothing else in it is passed on.
pub(super) fn own_apps(d: &Deploy, listed: &str) -> Result<String, String> {
    let user = held(d)?.ok_or("they aren't kept apart for an admin.")?;
    let connection = d.connection()?;
    let server_id = connection.toolchest_id().ok_or(TOO_OLD)?;
    let own: HashSet<String> = rows(d, server_id, user)?
        .into_iter()
        .filter_map(|r| r.app_id)
        .collect();
    let mut listed: Value = serde_json::from_str(listed)
        .map_err(|_| "App Toolchest's answer couldn't be read.".to_string())?;
    let mut apps = match listed.get_mut("apps").map(Value::take) {
        Some(Value::Array(apps)) => apps,
        _ => return Err("App Toolchest's answer couldn't be read.".into()),
    };
    apps.retain(|a| {
        let id = a.get("app_id").and_then(Value::as_str);
        id.is_some_and(|id| own.contains(id))
    });
    Ok(json!({ "apps": apps }).to_string())
}

/// What someone who can't change it hears when a grant is missing.
pub(super) fn no_access(app: &str) -> String {
    format!("App Toolchest gives Haruspex no access to {app}. Ask an admin to allow it there.")
}

/// Whether projects of `user` may have a token for `app`: an admin's, and
/// its owner's while they may deploy. Fails while App Toolchest doesn't say.
pub(super) async fn entitled(d: &Deploy, user: Option<&str>, app: &str) -> Result<bool, String> {
    let of = Deploy {
        user: user.map(str::to_string),
        ..d.clone()
    };
    if held(&of).is_err() {
        return Ok(false);
    }
    match standing(&of, app).await? {
        Standing::Theirs => Ok(true),
        Standing::Unknown(e) => Err(plainly(e)),
        Standing::SomeoneElses | Standing::NoAccess => Ok(false),
    }
}

/// `user`'s places among the apps, and how many they may have.
pub(super) async fn places(d: &Deploy, user: &str) -> Result<(Vec<DeployOwner>, u32), String> {
    let server = d.connection()?;
    let limit = limit(d.scopes.instance());
    let Some(id) = server.toolchest_id() else {
        return Ok((Vec::new(), limit));
    };
    let mut own = rows(d, id, user)?;
    if own.len() >= limit as usize {
        // Some may have been deleted on App Toolchest's own pages.
        let at = AppToolchest::new(&d.mcp, &server.id);
        for row in &own {
            tidy(d, &at, row).await;
        }
        own = rows(d, id, user)?;
    }
    Ok((own, limit))
}

/// Whether `user`, from whom the app of `row` was taken, has one of its name
/// all the same: they are an admin now, got it back, or made another.
pub(super) fn still_has(d: &Deploy, user: &str, row: &DeployCleanup) -> Result<bool, String> {
    let db = d.scopes.instance();
    let Some(now) = db.get_user(user)? else {
        return Ok(false);
    };
    let theirs = rows(d, &row.server_id, user)?;
    Ok(now.admin || (now.may_deploy && theirs.iter().any(|r| r.app == row.app)))
}

fn rows(d: &Deploy, server_id: &str, user: &str) -> Result<Vec<DeployOwner>, String> {
    let mut all = d.scopes.instance().deploy_owners(server_id)?;
    all.retain(|r| r.user_id == user);
    Ok(all)
}

fn forget(d: &Deploy, row: &DeployOwner) -> Result<(), String> {
    log::info!("[app-toolchest] {} is gone, and so is its owner", row.app);
    d.scopes.instance().drop_deploy_app(&row.request_id)
}

/// What held users see of the connection: its state, and nothing that says
/// where it is.
pub async fn status(d: &Deploy) -> Result<AppToolchestStatus, String> {
    may_deploy(d)?;
    let server = d.connection()?;
    let mut state = super::status(&d.mcp, &server.id).await.state;
    if state == AppToolchestState::Ready && ready(d).await.is_err() {
        state = AppToolchestState::TooOld;
    }
    Ok(AppToolchestStatus {
        state,
        detail: None,
    })
}

/// That the connected server can keep the apps of held users apart: it has
/// an id of its own, and finds an app by its id.
pub(super) async fn ready(d: &Deploy) -> Result<(), String> {
    let server = d.connection()?;
    let at = AppToolchest::new(&d.mcp, &server.id);
    match server.toolchest_id() {
        Some(_) if at.has_tool("apps_lookup").await.map_err(plainly)? => Ok(()),
        _ => Err(TOO_OLD.into()),
    }
}

// ── Making an app ───────────────────────────────────────────────────────

/// The requests App Toolchest is being asked right now. It may not know of
/// them yet, which says nothing about them.
static ASKING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// A request for an app of a held user's, while it is being asked.
pub(super) struct Claim(pub String);

impl Drop for Claim {
    fn drop(&mut self) {
        ASKING.lock_or_recover().remove(&self.0);
    }
}

fn limit(db: &InstanceDb) -> u32 {
    get_section_value(db, SettingsSection::Code)
        .ok()
        .flatten()
        .and_then(|v| v.get(LIMIT_KEY)?.as_u64())
        .map_or(DEFAULT_LIMIT, |n| {
            u32::try_from(n).unwrap_or(u32::MAX).max(1)
        })
}

/// Keep a place among `user`'s apps for a new one called `app`, before App
/// Toolchest hears of it.
pub(super) async fn claim(d: &Deploy, user: &str, app: &str) -> Result<Claim, String> {
    let server = d.connection()?;
    let server_id = server.toolchest_id().ok_or(TOO_OLD)?;
    let claim = Claim(uuid::Uuid::new_v4().to_string());
    ASKING.lock_or_recover().insert(claim.0.clone());
    let row = DeployOwner {
        request_id: claim.0.clone(),
        server_id: server_id.to_string(),
        app_id: None,
        app: app.to_string(),
        user_id: user.to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    let db = d.scopes.instance();
    let limit = limit(db);
    if db.claim_deploy_app(&row, limit)? {
        return Ok(claim);
    }
    // Some may have been deleted on App Toolchest's own pages.
    let at = AppToolchest::new(&d.mcp, &server.id);
    for row in rows(d, server_id, user)? {
        tidy(d, &at, &row).await;
    }
    match db.claim_deploy_app(&row, limit)? {
        true => Ok(claim),
        false => Err(match limit {
            1 => "You already have an app, and each person may have one.".into(),
            n => format!("You already have {n} apps, the most each person may have."),
        }),
    }
}

/// Free `row`'s place if it stands for no app any more. Without an answer it
/// stays.
async fn tidy(d: &Deploy, at: &AppToolchest<'_>, row: &DeployOwner) {
    let done = match &row.app_id {
        Some(id) => match at.lookup_app(id).await {
            Ok(found) if found.result == "gone" => forget(d, row),
            Ok(_) => Ok(()),
            Err(e) => Err(e.to_string()),
        },
        None if ASKING.lock_or_recover().contains(&row.request_id) => Ok(()),
        None => settle(d, at, &row.request_id).await.map(|_| ()),
    };
    if let Err(e) = done {
        log::warn!(
            "[app-toolchest] whether {} is there isn't known: {}",
            row.app,
            super::credentials::scrub(&e)
        );
    }
}

/// The app is the claimant's: App Toolchest took the request.
pub(super) fn own(d: &Deploy, request: &str, app_id: &str) -> Result<(), String> {
    d.scopes.instance().own_deploy_app(request, app_id)
}

/// App Toolchest said no, so there is no app.
pub(super) fn refused(d: &Deploy, claim: &Claim) -> Result<(), String> {
    d.scopes.instance().drop_deploy_app(&claim.0)
}

/// Find out what came of `request`: the id of the app it made, which is its
/// user's from here on, or none, which frees the place. Fails while App
/// Toolchest doesn't say, and the place is kept.
pub(super) async fn settle(
    d: &Deploy,
    at: &AppToolchest<'_>,
    request: &str,
) -> Result<Option<String>, String> {
    let found = at.lookup_request(request).await.map_err(plainly)?;
    match (found.result.as_str(), found.app_id) {
        ("exists" | "no_access", Some(id)) => {
            own(d, request, &id)?;
            Ok(Some(id))
        }
        ("unknown", _) => {
            d.scopes.instance().drop_deploy_app(request)?;
            Ok(None)
        }
        _ => Err("App Toolchest's answer to apps_lookup couldn't be read.".into()),
    }
}

/// Free the place of an app that couldn't be set up, once App Toolchest says
/// it removed it.
pub(super) async fn gave_up(d: &Deploy, at: &AppToolchest<'_>, request: &str, app_id: &str) {
    let gone = matches!(at.lookup_app(app_id).await, Ok(found) if found.result == "gone");
    if gone {
        if let Err(e) = d.scopes.instance().drop_deploy_app(request) {
            log::warn!("[app-toolchest] {e}");
        }
    }
}
