//! Settings → Skills and Settings → Cameras for an administrator's browser
//! on a server with no window: the commands those sections call in the
//! desktop app, over `/api/v1/rpc/{cmd}`. Every one is an administrator's
//! (`HostRpcAccess::Admin`).
//!
//! Skills are the caller's own: their folder (`users/<id>/skills` on a server
//! with users), the folders Settings → Skills adds, and `~/.agents/skills` of
//! the account the server runs as.
//!
//! Cameras are the server's. A picture comes back as a `data:` URL in the
//! answer, so it reaches the browser through the server's origin and never
//! as a path on the server. A camera the browser names is checked before
//! anything reaches it: a network camera's address is `rtsp://` or
//! `rtsps://`, a webcam is a `/dev/video` device, and its password is a
//! camera's own (`camera:` in the secret store), since the password goes to
//! the address the camera names. An alert email goes from the account as
//! Settings → Integrations → Email saved it, not as the browser sends it.

use std::path::PathBuf;

use haruspex_core::http_api::HostRpcCaller;
use haruspex_core::scope::UserScopes;
use haruspex_services::camera::commands as cam;
use haruspex_services::camera::rpc_args::*;
use haruspex_services::camera::watcher::WatcherRegistry;
use haruspex_services::camera::{CameraConfig, CameraSource};
use haruspex_services::db::InstanceDb;
use haruspex_services::email::auth::EmailAccount;
use haruspex_services::skills::catalog::SkillsListArgs;
use haruspex_services::skills::catalog::{self, SkillNameArgs, SkillReadArgs, SkillRestoreArgs};
use haruspex_services::skills::shipped;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

pub const COMMANDS: &[&str] = &[
    // Settings → Skills.
    "skills_list",
    "skill_read",
    "skills_shipped",
    "skill_restore_shipped",
    "skill_delete_user",
    // Settings → Cameras.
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
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("Invalid arguments: {e}"))
}

fn to_json<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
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

    fn roots(
        &self,
        caller: &HostRpcCaller,
        extra_dirs: &[String],
        project_root: Option<&str>,
    ) -> Result<Vec<haruspex_services::skills::discover::Root>, String> {
        let (user, _) = self.own_skills(caller)?;
        Ok(catalog::roots_in(
            self.home.as_ref(),
            Some(user),
            extra_dirs,
            project_root,
        ))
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
                let roots = self.roots(&caller, &a.extra_dirs, a.project_root.as_deref())?;
                to_json(blocking(move || Ok(catalog::list(&roots))).await?)
            }
            "skill_read" => {
                let a: SkillReadArgs = parse(args)?;
                let roots = self.roots(&caller, &a.extra_dirs, a.project_root.as_deref())?;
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
                let (user, record) = self.own_skills(&caller)?;
                blocking(move || {
                    shipped::restore(&user, &record, shipped::SHIPPED, a.name.as_deref())
                })
                .await?;
                Ok(Value::Null)
            }
            "skill_delete_user" => {
                let a: SkillNameArgs = parse(args)?;
                let (user, _) = self.own_skills(&caller)?;
                blocking(move || catalog::delete_user_skill(&user, &a.name)).await?;
                Ok(Value::Null)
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
            },
            dir,
        )
    }

    fn admin() -> HostRpcCaller {
        HostRpcCaller {
            user_id: None,
            admin: true,
        }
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
            err.contains("isn't saved") || err.contains("Invalid arguments"),
            "{err}"
        );
        let events = rpc
            .call("camera_events_list", json!({ "limit": 10 }), admin())
            .await
            .unwrap();
        assert_eq!(events, json!([]));
    }
}
