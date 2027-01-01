//! Settings → Skills and Settings → Cameras for a browser on a server with no
//! window: the commands those sections call in the desktop app, over
//! `/api/v1/rpc/{cmd}`. The cameras' are an administrator's
//! (`HostRpcAccess::Admin`).
//!
//! Skills are the caller's own: their folder (`users/<id>/skills` on a server
//! with users), the folders Settings → Skills adds, and `~/.agents/skills` of
//! the account the server runs as. Anyone may list and read them, for `/name`;
//! only an administrator names other folders to search. A server with no users
//! has one skills folder, so there only an administrator changes it.
//!
//! What "Use this repo's instructions?" asks about is looked up here too, in
//! the folders the caller may work in. The answer is a setting of theirs
//! (`skills.trustedRepos`). The desktop answers no such lookup: its window
//! asks (`remote_policy`).
//!
//! Cameras are the server's. A picture comes back as a `data:` URL in the
//! answer, so it reaches the browser through the server's origin and never
//! as a path on the server. A camera the browser names is checked before
//! anything reaches it: a network camera's address is `rtsp://` or
//! `rtsps://`, a webcam is a `/dev/video` device, and its password is a
//! camera's own (`camera:` in the secret store), since the password goes to
//! the address the camera names. An alert email goes from the account as
//! Settings → Integrations → Email saved it, not as the browser sends it.

use std::path::{Path, PathBuf};

use haruspex_core::http_api::{FolderArg, HostRpcAccess, HostRpcCaller};
use haruspex_core::rpc_args::{blocking, parse, to_json};
use haruspex_core::scope::UserScopes;
use haruspex_core::tools::turn_skills;
use haruspex_core::workspaces::{check_folder, Workspaces};
use haruspex_services::camera::commands as cam;
use haruspex_services::camera::rpc_args::*;
use haruspex_services::camera::watcher::WatcherRegistry;
use haruspex_services::camera::{CameraConfig, CameraSource};
use haruspex_services::db::InstanceDb;
use haruspex_services::email::auth::EmailAccount;
use haruspex_services::skills::catalog::SkillsListArgs;
use haruspex_services::skills::catalog::{self, SkillNameArgs, SkillReadArgs, SkillRestoreArgs};
use haruspex_services::skills::{agents_md, project, shipped};
use serde_json::Value;

/// The skills of whoever asks, and the repo they work in.
const SKILLS: &[(&str, HostRpcAccess)] = &[
    ("skills_list", HostRpcAccess::Read),
    ("skill_read", HostRpcAccess::Read),
    ("skills_shipped", HostRpcAccess::Read),
    ("skill_restore_shipped", HostRpcAccess::Drive),
    ("skill_delete_user", HostRpcAccess::Drive),
    ("skills_project_root", HostRpcAccess::Drive),
    ("skills_project_info", HostRpcAccess::Drive),
    ("skills_agents_md", HostRpcAccess::Drive),
];

/// Settings → Cameras.
const CAMERAS: &[&str] = &[
    "camera_position",
    "camera_uvc_supported",
    "camera_usb_devices",
    "camera_onvif_discover",
    "camera_onvif_connect",
    "camera_onvif_presets",
    "camera_calibrate",
    "camera_probe",
    "camera_snapshot",
    "camera_listen",
    "camera_aim",
    "camera_reference_get",
    "camera_reference_set",
    "camera_reference_clear",
    "camera_events_list",
    "camera_event_thumb",
    "camera_event_delete",
    "camera_event_dismiss",
    "camera_events_clear",
    "camera_alert_send",
    "camera_watch_status",
];

/// What `cmd` needs of the caller; `None` when it isn't one of these.
pub fn access(cmd: &str) -> Option<HostRpcAccess> {
    if CAMERAS.contains(&cmd) {
        return Some(HostRpcAccess::Admin);
    }
    SKILLS.iter().find(|(c, _)| *c == cmd).map(|(_, a)| *a)
}

/// The folder `cmd` names, which core checks the caller may work in.
pub fn folder_arg(cmd: &str) -> Option<FolderArg> {
    match cmd {
        "skills_project_root" | "skills_agents_md" => Some(FolderArg::At("cwd")),
        "skills_project_info" => Some(FolderArg::At("root")),
        _ => None,
    }
}

/// What the commands run on.
#[derive(Clone)]
pub struct SettingsRpc {
    pub db: InstanceDb,
    pub scopes: UserScopes,
    /// The server's data folder: the cameras' room references live here.
    pub data: PathBuf,
    pub cameras: WatcherRegistry,
    /// The home folder whose `~/.agents/skills` is searched.
    pub home: Option<PathBuf>,
    /// The users' folders, on a server with users.
    pub workspaces: Option<Workspaces>,
}

/// The secret-store namespace a camera's password is kept in.
const CAMERA_SECRET: &str = "camera:";

/// Refuse a camera whose source isn't one: an RTSP address, a webcam device,
/// a password that is a camera's.
fn check_camera(config: &CameraConfig) -> Result<(), String> {
    match &config.source {
        CameraSource::Rtsp {
            url,
            substream_url,
            password_ref,
            ..
        } => {
            for u in std::iter::once(url).chain(substream_url.iter()) {
                check_rtsp(u)?;
            }
            if let Some(key) = password_ref.as_deref().filter(|k| !k.is_empty()) {
                if !key.starts_with(CAMERA_SECRET) {
                    return Err("That password isn't a camera's.".into());
                }
            }
            Ok(())
        }
        CameraSource::Usb { video_device, .. } => check_device(video_device),
    }
}

/// The folder core checked for this call, never one from its arguments.
fn checked(caller: &HostRpcCaller) -> Result<&Path, String> {
    let folder = caller.folder.as_deref();
    folder.ok_or_else(|| "That folder wasn't checked.".into())
}

fn check_rtsp(url: &str) -> Result<(), String> {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("rtsp://") || lower.starts_with("rtsps://") {
        Ok(())
    } else {
        Err("A network camera's address starts rtsp:// or rtsps://.".into())
    }
}

fn check_device(device: &str) -> Result<(), String> {
    let rest = device.strip_prefix("/dev/video").unwrap_or_default();
    if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
        Ok(())
    } else {
        Err("A webcam is a /dev/video device.".into())
    }
}

fn check_onvif(xaddr: &str) -> Result<(), String> {
    let lower = xaddr.trim().to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Ok(())
    } else {
        Err("A camera's ONVIF address starts http:// or https://.".into())
    }
}

impl SettingsRpc {
    /// The caller's skills folder and the record of the shipped skills in it.
    fn own_skills(&self, caller: &HostRpcCaller) -> Result<(PathBuf, PathBuf), String> {
        let root = self.scopes.get(caller.user_id.as_deref())?.paths.root;
        Ok((
            haruspex_services::skills::user_skills_dir_in(&root),
            haruspex_services::skills::shipped_record_in(&root),
        ))
    }

    /// The caller's skills folder, for a change to it. With no users it is the
    /// server's one folder.
    fn skills_to_change(&self, caller: &HostRpcCaller) -> Result<(PathBuf, PathBuf), String> {
        if caller.user_id.is_none() && !caller.admin {
            return Err("Only an administrator's device changes the server's skills.".into());
        }
        self.own_skills(caller)
    }

    /// The folders searched for the caller's skills. An administrator says
    /// which other folders, as Settings → Skills shows them; anyone else has
    /// the saved ones.
    fn roots(
        &self,
        caller: &HostRpcCaller,
        extra_dirs: Vec<String>,
        project_root: Option<&str>,
    ) -> Result<Vec<haruspex_services::skills::discover::Root>, String> {
        let (user, _) = self.own_skills(caller)?;
        let extra_dirs = if caller.admin {
            extra_dirs
        } else {
            let scope = self.scopes.get(caller.user_id.as_deref())?;
            turn_skills::extra_dirs(&self.db, &scope.db)
        };
        let project = project_root
            .filter(|root| !root.trim().is_empty())
            .map(|root| self.folder(caller, root))
            .transpose()?
            // Its skills may link to another user's (`skills::links`).
            .filter(|root| {
                caller.user_id.is_none()
                    || haruspex_core::skills::links::instructions_stay_in(root, root)
            });
        Ok(catalog::roots_in(
            self.home.as_ref(),
            Some(user),
            &extra_dirs,
            project.as_deref().map(Path::to_string_lossy).as_deref(),
        ))
    }

    /// `raw` as a folder the caller may work in, canonical.
    fn folder(&self, caller: &HostRpcCaller, raw: &str) -> Result<PathBuf, String> {
        let roots = match (&self.workspaces, caller.user_id.as_deref()) {
            (Some(places), Some(id)) => places.roots_for(&self.db, id)?,
            _ => None,
        };
        check_folder(raw, &self.data, roots.as_deref())
    }

    /// The root of the project the caller's folder is in.
    fn project_root(&self, caller: &HostRpcCaller) -> Result<Option<PathBuf>, String> {
        let cwd = checked(caller)?;
        Ok(project::root_within(cwd, |root| {
            self.folder(caller, &root.to_string_lossy()).is_ok()
        }))
    }

    /// The email account `id` as the caller saved it.
    fn saved_account(&self, caller: &HostRpcCaller, id: &str) -> Result<EmailAccount, String> {
        let scope = self.scopes.get(caller.user_id.as_deref())?;
        let account = haruspex_core::tools::native::email::configured_email_accounts(
            &self.db,
            &scope.db,
            scope.user_id(),
        )
        .into_iter()
        .find(|a| a.get("id").and_then(Value::as_str) == Some(id))
        .ok_or("That email account isn't saved (Settings → Integrations → Email).")?;
        serde_json::from_value(account).map_err(|e| format!("Invalid email account: {e}"))
    }

    pub async fn call(
        &self,
        cmd: &str,
        args: Value,
        caller: HostRpcCaller,
    ) -> Result<Value, String> {
        match cmd {
            "skills_list" => {
                let a: SkillsListArgs = parse(args)?;
                let roots = self.roots(&caller, a.extra_dirs, a.project_root.as_deref())?;
                to_json(blocking(move || Ok(catalog::list(&roots))).await?)
            }
            "skill_read" => {
                let a: SkillReadArgs = parse(args)?;
                let roots = self.roots(&caller, a.extra_dirs, a.project_root.as_deref())?;
                to_json(blocking(move || catalog::read(&roots, &a.name)).await?)
            }
            "skills_shipped" => {
                let (user, record) = self.own_skills(&caller)?;
                to_json(
                    blocking(move || Ok(shipped::status(&user, &record, shipped::SHIPPED))).await?,
                )
            }
            "skill_restore_shipped" => {
                let a: SkillRestoreArgs = parse(args)?;
                let (user, record) = self.skills_to_change(&caller)?;
                blocking(move || {
                    shipped::restore(&user, &record, shipped::SHIPPED, a.name.as_deref())
                })
                .await?;
                Ok(Value::Null)
            }
            "skill_delete_user" => {
                let a: SkillNameArgs = parse(args)?;
                let (user, _) = self.skills_to_change(&caller)?;
                blocking(move || catalog::delete_user_skill(&user, &a.name)).await?;
                Ok(Value::Null)
            }
            "skills_project_root" => to_json(self.project_root(&caller)?),
            "skills_project_info" => {
                let root = checked(&caller)?.to_path_buf();
                let own = caller.user_id.is_some();
                to_json(
                    blocking(move || Ok(project::project_instructions_for_page(&root, own)))
                        .await?,
                )
            }
            "skills_agents_md" => {
                // The root is this folder's own, whatever the browser says.
                let Some(root) = self.project_root(&caller)? else {
                    return Ok(Value::Null);
                };
                let cwd = checked(&caller)?.to_path_buf();
                let own = caller.user_id.is_some();
                let read = if own {
                    agents_md::read_inside
                } else {
                    agents_md::read
                };
                to_json(blocking(move || Ok(read(&root, &cwd))).await?)
            }
            _ => self.camera(cmd, args, &caller).await,
        }
    }

    async fn camera(
        &self,
        cmd: &str,
        args: Value,
        caller: &HostRpcCaller,
    ) -> Result<Value, String> {
        match cmd {
            "camera_position" => {
                let a: CameraIdArgs = parse(args)?;
                to_json(cam::camera_position(a.camera_id))
            }
            "camera_uvc_supported" => {
                let a: CameraDeviceArgs = parse(args)?;
                check_device(&a.device)?;
                to_json(cam::camera_uvc_supported(a.device).await)
            }
            "camera_usb_devices" => {
                let a: CameraOverridesArgs = parse(args)?;
                to_json(cam::camera_usb_devices(self.overrides(a.overrides)).await?)
            }
            "camera_onvif_discover" => to_json(cam::camera_onvif_discover().await?),
            "camera_onvif_connect" => {
                let a: CameraOnvifConnectArgs = parse(args)?;
                check_onvif(&a.xaddr)?;
                to_json(cam::camera_onvif_connect(a.xaddr, a.username, a.password).await?)
            }
            "camera_onvif_presets" => {
                let a: CameraOnlyArgs = parse(args)?;
                check_camera(&a.config)?;
                to_json(cam::camera_onvif_presets(a.config).await?)
            }
            "camera_calibrate" => {
                let a: CameraConfigArgs = parse(args)?;
                check_camera(&a.config)?;
                to_json(cam::camera_calibrate(a.config, self.overrides(a.overrides)).await?)
            }
            "camera_probe" => {
                let a: CameraConfigArgs = parse(args)?;
                check_camera(&a.config)?;
                to_json(cam::camera_probe(a.config, self.overrides(a.overrides)).await?)
            }
            "camera_snapshot" => {
                let a: CameraSnapshotArgs = parse(args)?;
                check_camera(&a.config)?;
                let overrides = self.overrides(a.overrides);
                to_json(cam::camera_snapshot(a.config, overrides, a.max_width).await?)
            }
            "camera_listen" => {
                let a: CameraListenArgs = parse(args)?;
                check_camera(&a.config)?;
                if a.transcribe {
                    return Err("Settings → Cameras only measures the sound here.".into());
                }
                let overrides = self.overrides(a.overrides);
                to_json(cam::camera_listen_level(a.config, a.seconds.min(30), overrides).await?)
            }
            "camera_aim" => {
                let a: CameraAimArgs = parse(args)?;
                check_camera(&a.config)?;
                let overrides = self.overrides(a.overrides);
                to_json(cam::camera_aim(a.config, a.aim, overrides).await?)
            }
            "camera_reference_get" => {
                let a: CameraIdArgs = parse(args)?;
                to_json(cam::camera_reference_get(&self.data, &a.camera_id).await?)
            }
            "camera_reference_set" => {
                let a: CameraReferenceSetArgs = parse(args)?;
                to_json(cam::camera_reference_set(&self.data, &a.camera_id, &a.jpeg).await?)
            }
            "camera_reference_clear" => {
                let a: CameraReferenceClearArgs = parse(args)?;
                cam::camera_reference_clear(&self.data, &a.camera_id, a.light)?;
                Ok(Value::Null)
            }
            "camera_events_list" => {
                let a: CameraEventsListArgs = parse(args)?;
                to_json(
                    cam::camera_events_list(&self.db, a.camera_id, a.since, a.until, a.limit)
                        .await?,
                )
            }
            "camera_event_thumb" => {
                let a: CameraEventIdArgs = parse(args)?;
                to_json(cam::camera_event_thumb(&self.db, a.id).await?)
            }
            "camera_event_delete" => {
                let a: CameraEventIdArgs = parse(args)?;
                cam::camera_event_delete(&self.db, a.id).await?;
                Ok(Value::Null)
            }
            "camera_event_dismiss" => {
                let a: CameraEventDismissArgs = parse(args)?;
                cam::camera_event_dismiss(&self.db, a.id, a.note).await?;
                Ok(Value::Null)
            }
            "camera_events_clear" => {
                let a: CameraEventsClearArgs = parse(args)?;
                to_json(cam::camera_events_clear(&self.db, a.camera_id).await?)
            }
            "camera_alert_send" => {
                let a: CameraAlertSendArgs = parse(args)?;
                let account = self.saved_account(caller, &a.account.id)?;
                to_json(cam::camera_alert_send(&self.db, account, a.to, a.alert).await?)
            }
            "camera_watch_status" => to_json(cam::camera_watch_status(&self.cameras).await?),
            _ => Err(format!("Unknown RPC command: {cmd}")),
        }
    }

    /// Settings → Video editing's ffmpeg as stored, not the browser's: a path
    /// is a program to run.
    fn overrides(
        &self,
        _from_browser: haruspex_services::video::binaries::BinaryOverrides,
    ) -> haruspex_services::video::binaries::BinaryOverrides {
        haruspex_services::host_tools::media::job_media::video_overrides(&self.db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::events::EventBus;
    use serde_json::json;
    use std::sync::Arc;

    fn rpc(name: &str) -> (SettingsRpc, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "haruspex-settings-rpc-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = InstanceDb::open_in_memory();
        let scopes = UserScopes::new(Arc::new(db.clone()), EventBus::new(16), dir.clone());
        (
            SettingsRpc {
                db,
                scopes,
                data: dir.clone(),
                cameras: WatcherRegistry::default(),
                home: None,
                workspaces: None,
            },
            dir,
        )
    }

    fn admin() -> HostRpcCaller {
        HostRpcCaller {
            user_id: None,
            admin: true,
            ..Default::default()
        }
    }

    /// A server with an admin, Ann, and Bob, who isn't one, each with a repo
    /// in their folder.
    struct Users {
        rpc: SettingsRpc,
        base: PathBuf,
        ann: String,
        bob: String,
    }

    fn users(name: &str) -> Users {
        let (mut rpc, _) = rpc(name);
        let base = rpc.data.with_extension("folders");
        let _ = std::fs::remove_dir_all(&base);
        for user in ["ann", "bob"] {
            std::fs::create_dir_all(base.join(user).join("repo/.git")).unwrap();
            std::fs::write(
                base.join(user).join("repo/AGENTS.md"),
                format!("{user}'s rules"),
            )
            .unwrap();
        }
        let base = base.canonicalize().unwrap();
        let ann = rpc.db.create_user("ann", "hash", true, 1).unwrap().id;
        let bob = rpc.db.create_user("bob", "hash", false, 2).unwrap().id;
        rpc.scopes = UserScopes::with_user_files(
            Arc::new(rpc.db.clone()),
            EventBus::new(16),
            rpc.data.clone(),
            None,
        );
        rpc.workspaces = Some(Workspaces::new(&base));
        Users {
            rpc,
            base,
            ann,
            bob,
        }
    }

    impl Users {
        /// A call as core makes it: the folder `cmd` names is checked first.
        async fn call(&self, who: &str, cmd: &str, args: Value) -> Result<Value, String> {
            let mut caller = HostRpcCaller {
                user_id: Some(who.to_string()),
                admin: who == self.ann,
                ..Default::default()
            };
            if let Some(FolderArg::At(field)) = folder_arg(cmd) {
                let raw = args[field].as_str().unwrap_or("");
                caller.folder = Some(self.rpc.folder(&caller, raw)?);
            }
            self.rpc.call(cmd, args, caller).await
        }
    }

    #[test]
    fn a_users_own_skills_are_open_to_them_and_the_cameras_to_an_admin() {
        assert_eq!(access("camera_probe"), Some(HostRpcAccess::Admin));
        assert_eq!(access("skills_list"), Some(HostRpcAccess::Read));
        assert_eq!(access("skill_delete_user"), Some(HostRpcAccess::Drive));
        assert_eq!(access("user_add"), None);
        // Every lookup in a repo names its folder, so core checks it.
        for cmd in [
            "skills_project_root",
            "skills_project_info",
            "skills_agents_md",
        ] {
            assert_eq!(access(cmd), Some(HostRpcAccess::Drive), "{cmd}");
            assert!(folder_arg(cmd).is_some(), "{cmd}");
        }
    }

    #[tokio::test]
    async fn a_repo_is_looked_up_only_in_the_callers_folders() {
        let u = users("repos");
        let repo = |who: &str| u.base.join(who).join("repo").to_string_lossy().into_owned();
        let (anns, bobs) = (repo("ann"), repo("bob"));
        std::fs::create_dir_all(u.base.join("bob/repo/src")).unwrap();
        let inside = format!("{bobs}/src");
        let root = u
            .call(&u.bob, "skills_project_root", json!({ "cwd": inside }))
            .await;
        assert_eq!(root, Ok(json!(bobs)));
        let info = u
            .call(&u.bob, "skills_project_info", json!({ "root": bobs }))
            .await
            .unwrap();
        assert_eq!(
            info,
            json!({ "skillNames": [], "agentsMd": true, "origin": null })
        );
        // The root is the folder's own, not the one the browser names.
        let args = json!({ "root": anns, "cwd": inside });
        let md = u.call(&u.bob, "skills_agents_md", args).await.unwrap();
        assert_eq!(md["text"], "From AGENTS.md:\nbob's rules");

        for (cmd, args) in [
            ("skills_project_root", json!({ "cwd": anns })),
            ("skills_project_info", json!({ "root": anns })),
            ("skills_agents_md", json!({ "root": anns, "cwd": anns })),
            ("skills_list", json!({ "projectRoot": anns })),
            (
                "skill_read",
                json!({ "name": "init", "projectRoot": format!("{bobs}/../../ann/repo") }),
            ),
        ] {
            let refused = u.call(&u.bob, cmd, args.clone()).await.unwrap_err();
            assert!(refused.contains("outside your folders"), "{cmd}: {refused}");
            assert!(u.call(&u.ann, cmd, args).await.is_ok() || cmd == "skill_read");
        }
        // Unchecked, a folder is refused.
        let caller = HostRpcCaller::default();
        let args = json!({ "cwd": bobs });
        assert!(u
            .rpc
            .call("skills_project_root", args, caller)
            .await
            .is_err());
        // A repo around the users' folders is nobody's.
        std::fs::create_dir(u.base.join(".git")).unwrap();
        std::fs::remove_dir(u.base.join("bob/repo/.git")).unwrap();
        std::fs::remove_file(u.base.join("bob/repo/AGENTS.md")).unwrap();
        let root = u
            .call(&u.bob, "skills_project_root", json!({ "cwd": inside }))
            .await;
        assert_eq!(root, Ok(Value::Null));
    }

    #[tokio::test]
    async fn only_an_admin_names_other_skill_folders() {
        let u = users("extra");
        let extra = u.base.join("more");
        std::fs::create_dir_all(extra.join("tidy")).unwrap();
        std::fs::write(
            extra.join("tidy/SKILL.md"),
            "---\nname: tidy\ndescription: d\n---\nSteps.",
        )
        .unwrap();
        let has = |list: Value| {
            let list = list.as_array().unwrap().clone();
            list.iter().any(|s| s["name"] == "tidy")
        };
        let args = json!({ "extraDirs": [extra] });
        assert!(has(u
            .call(&u.ann, "skills_list", args.clone())
            .await
            .unwrap()));
        assert!(!has(u
            .call(&u.bob, "skills_list", args.clone())
            .await
            .unwrap()));
        // Saved for everyone, it is Bob's too.
        haruspex_core::settings::put_section_value(
            &u.rpc.db,
            haruspex_core::settings::SettingsSection::Code,
            &json!({ "skills": { "extraDirs": [extra] } }),
        )
        .unwrap();
        assert!(has(u.call(&u.bob, "skills_list", json!({})).await.unwrap()));
    }

    #[tokio::test]
    async fn the_servers_one_skills_folder_is_changed_by_an_admin() {
        let (rpc, data) = rpc("one-folder");
        haruspex_services::skills::seed_shipped_in(&data);
        for cmd in ["skill_delete_user", "skill_restore_shipped"] {
            let refused = rpc
                .call(cmd, json!({ "name": "init" }), HostRpcCaller::default())
                .await
                .unwrap_err();
            assert!(refused.contains("administrator"), "{cmd}: {refused}");
        }
        assert!(data.join("skills/init/SKILL.md").is_file());
    }

    fn rtsp(url: &str, password_ref: Option<&str>) -> Value {
        json!({
            "id": "cam1",
            "name": "Porch",
            "permission": "ask",
            "ptz": "none",
            "source": {"kind": "rtsp", "url": url, "passwordRef": password_ref}
        })
    }

    #[tokio::test]
    async fn lists_deletes_and_restores_the_callers_shipped_skills() {
        let (rpc, data) = rpc("skills");
        haruspex_services::skills::seed_shipped_in(&data);
        let list = rpc
            .call("skills_list", json!({ "extraDirs": [] }), admin())
            .await
            .unwrap();
        let names: Vec<&str> = list
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["name"].as_str())
            .collect();
        assert!(names.contains(&"init"), "{names:?}");
        let doc = rpc
            .call("skill_read", json!({ "name": "init" }), admin())
            .await
            .unwrap();
        assert!(!doc["body"].as_str().unwrap().is_empty());

        rpc.call("skill_delete_user", json!({ "name": "init" }), admin())
            .await
            .unwrap();
        let shipped = rpc
            .call("skills_shipped", json!({}), admin())
            .await
            .unwrap();
        let init = shipped
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "init")
            .unwrap();
        assert_eq!(init["state"], "deleted");

        rpc.call("skill_restore_shipped", json!({ "name": null }), admin())
            .await
            .unwrap();
        assert!(data.join("skills/init/SKILL.md").is_file());
    }

    #[tokio::test]
    async fn refuses_a_camera_that_isnt_one() {
        let (rpc, _) = rpc("cameras");
        let overrides = json!({});
        for (config, why) in [
            (rtsp("file:///etc/passwd", None), "rtsp://"),
            (rtsp("rtsp://cam/ch0", Some("apikey:openai")), "camera's"),
            (
                json!({"id": "c", "name": "W", "permission": "ask", "ptz": "none",
                    "source": {"kind": "usb", "videoDevice": "/etc/shadow"}}),
                "/dev/video",
            ),
        ] {
            let err = rpc
                .call(
                    "camera_snapshot",
                    json!({ "config": config, "overrides": overrides }),
                    admin(),
                )
                .await
                .unwrap_err();
            assert!(err.contains(why), "{err}");
        }
        let err = rpc
            .call(
                "camera_onvif_connect",
                json!({ "xaddr": "file:///x", "username": "", "password": "" }),
                admin(),
            )
            .await
            .unwrap_err();
        assert!(err.contains("http://"), "{err}");
        assert!(check_camera(
            &serde_json::from_value(rtsp("RTSP://cam/ch0", Some("camera:cam1"))).unwrap()
        )
        .is_ok());
        assert!(check_device("/dev/video0").is_ok());
        assert!(check_device("/dev/video").is_err());
    }

    #[tokio::test]
    async fn keeps_and_clears_a_cameras_room_reference() {
        let (rpc, _) = rpc("refs");
        let none = rpc
            .call(
                "camera_reference_get",
                json!({ "cameraId": "cam1" }),
                admin(),
            )
            .await
            .unwrap();
        assert_eq!(none["day"], Value::Null);
        assert_eq!(none["night"], Value::Null);
        rpc.call(
            "camera_reference_clear",
            json!({ "cameraId": "cam1", "light": null }),
            admin(),
        )
        .await
        .unwrap();
        let err = rpc
            .call(
                "camera_reference_set",
                json!({ "cameraId": "cam1", "jpeg": "data:image/jpeg;base64,!!" }),
                admin(),
            )
            .await
            .unwrap_err();
        assert!(err.contains("base64"), "{err}");
    }

    #[tokio::test]
    async fn an_alert_goes_only_from_a_saved_account() {
        let (rpc, _) = rpc("alert");
        let err = rpc
            .call(
                "camera_alert_send",
                json!({
                    "account": { "id": "made-up", "label": "x", "host": "evil.example", "port": 993,
                        "username": "u", "password": "", "passwordRef": "apikey:openai" },
                    "to": ["me@example.com"],
                    "alert": { "kind": "test", "lines": [], "eventIds": [] }
                }),
                admin(),
            )
            .await
            .unwrap_err();
        // Refused for the account before it is parsed for sending.
        assert!(
            err.contains("isn't saved") || err.contains("Invalid RPC arguments"),
            "{err}"
        );
        let events = rpc
            .call("camera_events_list", json!({ "limit": 10 }), admin())
            .await
            .unwrap();
        assert_eq!(events, json!([]));
    }
}
