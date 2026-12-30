//! The apps on the connected App Toolchest: a person's own, and for the
//! admins of a server with users, whose each one is.

use std::collections::{HashMap, HashSet};

use haruspex_core::db::DeployOwner;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::access;
use super::client::AppToolchest;
use super::credentials::scrub;
use super::provision::plainly;
use super::takeover;
use super::targets::Deploy;

/// The caller's apps, to open one as a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployApps {
    pub apps: Vec<String>,
    /// How many apps they may have; none without a limit.
    pub limit: Option<u32>,
    /// How many count towards it, the ones being made included.
    pub used: u32,
}

/// One of everyone's apps, as Settings lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployedApp {
    pub app: String,
    /// None when this App Toolchest gives apps no id: nobody can be given it.
    pub app_id: Option<String>,
    /// The user it belongs to; none for the admins.
    pub owner: Option<String>,
    /// App Toolchest's word for it; none while it doesn't answer.
    pub status: Option<String>,
    pub preview_url: Option<String>,
    pub live_url: Option<String>,
    /// The access of the one before is still to be ended.
    pub ending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployedApps {
    pub apps: Vec<DeployedApp>,
    /// Why there may be more than are listed.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct GiveAppArgs {
    pub app_id: String,
    /// Who gets it; none for the admins.
    #[ts(optional = nullable)]
    pub to: Option<String>,
}

/// The apps the caller may open.
pub async fn mine(d: &Deploy) -> Result<DeployApps, String> {
    let held = access::held(d)?.map(str::to_string);
    let server = d.server()?;
    let listed = AppToolchest::new(&d.mcp, &server).apps_list().await;
    let listed = listed.map_err(|e| scrub(&plainly(e)))?;
    let (rows, limit) = match &held {
        Some(user) => {
            let (rows, limit) = access::places(d, user).await?;
            (rows, Some(limit))
        }
        None => (Vec::new(), None),
    };
    let own = |id: Option<&String>| {
        held.is_none()
            || rows
                .iter()
                .any(|r| r.app_id.is_some() && r.app_id.as_ref() == id)
    };
    let apps = listed.apps.into_iter();
    Ok(DeployApps {
        apps: apps
            .filter(|a| own(a.app_id.as_ref()))
            .map(|a| a.name)
            .collect(),
        limit,
        used: u32::try_from(rows.len()).unwrap_or(u32::MAX),
    })
}

/// Every app and whose it is. For admins: who asks is the caller's to check.
pub async fn everyones(d: &Deploy) -> Result<DeployedApps, String> {
    let server = d.connection()?;
    let db = d.scopes.instance();
    let mut owners: HashMap<String, DeployOwner> = HashMap::new();
    let mut ending = Vec::new();
    if let Some(id) = server.toolchest_id() {
        for row in db.deploy_owners(id)? {
            if let Some(app) = row.app_id.clone() {
                owners.insert(app, row);
            }
        }
        ending = db.deploy_cleanups(id)?;
    }
    let ending_ids: HashSet<String> = ending.iter().map(|c| c.app_id.clone()).collect();
    let is_ending = |id: &str| ending_ids.contains(id);
    let listed = AppToolchest::new(&d.mcp, &server.id).apps_list().await;
    let (listed, problem) = match listed {
        Ok(listed) => (listed.apps, None),
        Err(e) => (Vec::new(), Some(scrub(&plainly(e)))),
    };
    let mut apps = Vec::new();
    for app in listed {
        let id = app.app_id;
        apps.push(DeployedApp {
            owner: id
                .as_ref()
                .and_then(|i| owners.remove(i))
                .map(|r| r.user_id),
            ending: id.as_deref().is_some_and(is_ending),
            app: app.name,
            app_id: id,
            status: Some(app.status).filter(|s| !s.is_empty()),
            preview_url: app.preview_url,
            live_url: app.live_url,
        });
    }
    // Known here, and not listed: it doesn't answer, or gives no access.
    let mut rest: Vec<DeployOwner> = owners.into_values().collect();
    rest.sort_by(|a, b| a.app.cmp(&b.app));
    apps.extend(rest.into_iter().map(|row| DeployedApp {
        ending: row.app_id.as_deref().is_some_and(is_ending),
        app: row.app,
        app_id: row.app_id,
        owner: Some(row.user_id),
        status: None,
        preview_url: None,
        live_url: None,
    }));
    // The admins' have no owner to know them by, but what is still to be
    // done for one stays in sight.
    for row in ending {
        if !apps.iter().any(|a| a.app_id.as_ref() == Some(&row.app_id)) {
            apps.push(DeployedApp {
                app: row.app,
                app_id: Some(row.app_id),
                owner: None,
                ending: true,
                status: None,
                preview_url: None,
                live_url: None,
            });
        }
    }
    Ok(DeployedApps { apps, problem })
}

/// Give an app to someone, whose it is at once. For admins, as
/// [`everyones`]. Their limit doesn't count here.
pub async fn give(d: &Deploy, args: GiveAppArgs) -> Result<(), String> {
    let server = d.connection()?;
    let server_id = server.toolchest_id().ok_or(access::TOO_OLD)?;
    let db = d.scopes.instance();
    let at = AppToolchest::new(&d.mcp, &server.id);
    let mut rows = db.deploy_owners(server_id)?.into_iter();
    let known = rows.find(|r| r.app_id.as_ref() == Some(&args.app_id));
    let app = match at.lookup_app(&args.app_id).await {
        Ok(found) if found.status == "creating" => {
            return Err("The app is still being made. Try again in a moment.".into())
        }
        Ok(found) if found.result == "exists" => found.app,
        Ok(found) if found.result == "gone" => return Err("The app is gone.".into()),
        Ok(_) => None,
        // One with an owner can change hands without App Toolchest.
        Err(e) => match &known {
            Some(row) => Some(row.app.clone()),
            None => return Err(scrub(&plainly(e))),
        },
    };
    let app = app.ok_or("Haruspex may not use this app. Allow it on App Toolchest first.")?;
    let row = DeployOwner {
        request_id: uuid::Uuid::new_v4().to_string(),
        server_id: server_id.to_string(),
        app_id: Some(args.app_id),
        app,
        user_id: String::new(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    if db.give_deploy_app(&row, args.to.as_deref())? {
        log::info!("[app-toolchest] {} changed hands", row.app);
        for user in known.map(|r| r.user_id).iter().chain(&args.to) {
            takeover::tell(d, user);
        }
        takeover::finish_soon(d);
    }
    Ok(())
}
