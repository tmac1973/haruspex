//! Skills for a browser, over `/api/v1/rpc/{cmd}`: what `/name` runs, what
//! Settings → Skills shows on a server, and the repo a turn works in.
//!
//! Skills are the caller's own: their folder (`users/<id>/skills` on a server
//! with users), the folders Settings → Skills adds, and `~/.agents/skills` of
//! the account Haruspex runs as. Anyone may list and read them; only a
//! server's administrator names other folders to search. Where there are no
//! users there is one skills folder, so there only an administrator changes
//! it. The desktop has no administrator: its window changes its skills.
//!
//! The repo's lookups are what "Use this repo's instructions?" asks about, in
//! the folders the caller may work in. On a server, each user and the
//! administrator answer for their own turns (`skills.trustedRepos`), so they
//! see a repo before they have. Anyone else, and every browser on the
//! desktop, goes by the answer that is saved: a repo without a yes, or one
//! that has changed since (`turn_skills::trusted_project_root`), has no skills
//! and no instructions for them.

use std::path::{Path, PathBuf};

use haruspex_core::http_api::{FolderArg, HostRpcAccess, HostRpcCaller};
use haruspex_core::rpc_args::{blocking, parse, to_json};
use haruspex_core::scope::UserScopes;
use haruspex_core::skills::links;
use haruspex_core::tools::turn_skills;
use haruspex_core::workspaces::{check_folder, Workspaces};
use serde_json::Value;

use crate::db::InstanceDb;
use crate::skills::catalog::{
    self, SkillNameArgs, SkillReadArgs, SkillRestoreArgs, SkillsListArgs,
};
use crate::skills::project::{
    self, SkillsAgentsMdArgs, SkillsProjectInfoArgs, SkillsProjectRootArgs,
};
use crate::skills::{agents_md, discover, shipped};

const COMMANDS: &[(&str, HostRpcAccess)] = &[
    ("skills_list", HostRpcAccess::Read),
    ("skill_read", HostRpcAccess::Read),
    ("skills_shipped", HostRpcAccess::Read),
    ("skill_restore_shipped", HostRpcAccess::Drive),
    ("skill_delete_user", HostRpcAccess::Drive),
    ("skills_project_root", HostRpcAccess::Drive),
    ("skills_project_info", HostRpcAccess::Drive),
    ("skills_agents_md", HostRpcAccess::Drive),
];

/// What `cmd` needs of the caller; `None` when it isn't one of these.
pub fn access(cmd: &str) -> Option<HostRpcAccess> {
    COMMANDS.iter().find(|(c, _)| *c == cmd).map(|(_, a)| *a)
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
pub struct SkillsRpc {
    pub db: InstanceDb,
    pub scopes: UserScopes,
    /// Haruspex's own data folder, which no repo may be in.
    pub data: PathBuf,
    /// The home folder whose `~/.agents/skills` is searched.
    pub home: Option<PathBuf>,
    /// The users' folders, on a server with users.
    pub workspaces: Option<Workspaces>,
}

/// The folder core checked for this call, never one from its arguments.
fn checked(caller: &HostRpcCaller) -> Result<&Path, String> {
    let folder = caller.folder.as_deref();
    folder.ok_or_else(|| "That folder wasn't checked.".into())
}

/// Whether the caller says which repos are trusted, on a server.
fn answers(caller: &HostRpcCaller) -> bool {
    caller.admin || caller.user_id.is_some()
}

impl SkillsRpc {
    /// The caller's skills folder and the record of the shipped skills in it.
    fn own_skills(&self, caller: &HostRpcCaller) -> Result<(PathBuf, PathBuf), String> {
        let root = self.scopes.get(caller.user_id.as_deref())?.paths.root;
        Ok((
            crate::skills::user_skills_dir_in(&root),
            crate::skills::shipped_record_in(&root),
        ))
    }

    /// The caller's skills folder, for a change to it. With no users it is
    /// the one folder there is.
    fn skills_to_change(&self, caller: &HostRpcCaller) -> Result<(PathBuf, PathBuf), String> {
        if !answers(caller) {
            return Err("Only an administrator's device changes these skills.".into());
        }
        self.own_skills(caller)
    }

    /// The folders searched for the caller's skills. A server's administrator
    /// says which other folders, as Settings → Skills shows them; anyone else
    /// has the saved ones.
    fn roots(
        &self,
        caller: &HostRpcCaller,
        extra_dirs: Vec<String>,
        project_root: Option<&str>,
    ) -> Result<Vec<discover::Root>, String> {
        let (user, _) = self.own_skills(caller)?;
        let extra_dirs = if caller.admin {
            extra_dirs
        } else {
            let scope = self.scopes.get(caller.user_id.as_deref())?;
            turn_skills::extra_dirs(&self.db, &scope.db)
        };
        let project = match project_root.map(str::trim).filter(|root| !root.is_empty()) {
            Some(root) => self.repo(caller, root)?,
            None => None,
        };
        Ok(catalog::roots_in(
            self.home.as_ref(),
            Some(user),
            &extra_dirs,
            project.as_deref().map(Path::to_string_lossy).as_deref(),
        ))
    }

    /// `root` as a repo whose skills the caller's turns may have; `None` for
    /// one whose skills they don't get.
    fn repo(&self, caller: &HostRpcCaller, root: &str) -> Result<Option<PathBuf>, String> {
        let canonical = self.folder(caller, root)?;
        Ok(if caller.user_id.is_some() {
            // Its skills may link to another user's (`skills::links`).
            links::instructions_stay_in(&canonical, &canonical).then_some(canonical)
        } else if answers(caller) || self.is_trusted(caller, Path::new(root))? {
            Some(root.into())
        } else {
            None
        })
    }

    /// Whether the saved answer trusts the repo at `root` as it is now, named
    /// as the window or the page that asked named it.
    fn is_trusted(&self, caller: &HostRpcCaller, root: &Path) -> Result<bool, String> {
        let scope = self.scopes.get(caller.user_id.as_deref())?;
        let trusted = turn_skills::trusted_project_root(Some(&self.db), Some(&scope.db), root);
        Ok(trusted.as_deref() == Some(root))
    }

    /// `raw` as a folder the caller may work in, canonical.
    fn folder(&self, caller: &HostRpcCaller, raw: &str) -> Result<PathBuf, String> {
        let roots = match (&self.workspaces, caller.user_id.as_deref()) {
            (Some(places), Some(id)) => places.roots_for(&self.db, id)?,
            _ => None,
        };
        check_folder(raw, &self.data, roots.as_deref())
    }

    /// Where a turn in `cwd` works, by the name its repo is trusted under. A
    /// user's is canonical, so that no link leads out of their folders; where
    /// there are no users it is `cwd` as the window would have it, links and
    /// all.
    fn place(&self, caller: &HostRpcCaller, cwd: &str) -> Result<PathBuf, String> {
        let canonical = checked(caller)?;
        Ok(if caller.user_id.is_some() {
            canonical.to_path_buf()
        } else {
            cwd.trim().into()
        })
    }

    /// The root of the project `place` is in.
    fn project_root(&self, caller: &HostRpcCaller, place: &Path) -> Option<PathBuf> {
        project::root_within(place, |root| {
            self.folder(caller, &root.to_string_lossy()).is_ok()
        })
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
            "skills_project_root" => {
                let a: SkillsProjectRootArgs = parse(args)?;
                let place = self.place(&caller, &a.cwd)?;
                to_json(self.project_root(&caller, &place))
            }
            "skills_project_info" => {
                let _: SkillsProjectInfoArgs = parse(args)?;
                let root = checked(&caller)?.to_path_buf();
                let own = caller.user_id.is_some();
                to_json(
                    blocking(move || Ok(project::project_instructions_for_page(&root, own)))
                        .await?,
                )
            }
            "skills_agents_md" => {
                let a: SkillsAgentsMdArgs = parse(args)?;
                let cwd = self.place(&caller, &a.cwd)?;
                // The root is this folder's own, whatever the browser says.
                let Some(root) = self.project_root(&caller, &cwd) else {
                    return Ok(Value::Null);
                };
                if !answers(&caller) && !self.is_trusted(&caller, &root)? {
                    return Ok(Value::Null);
                }
                let read = if caller.user_id.is_some() {
                    agents_md::read_inside
                } else {
                    agents_md::read
                };
                to_json(blocking(move || Ok(read(&root, &cwd))).await?)
            }
            _ => Err(format!("Unknown RPC command: {cmd}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::events::EventBus;
    use serde_json::json;
    use std::sync::Arc;

    fn rpc(name: &str) -> (SkillsRpc, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("haruspex-skills-rpc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = InstanceDb::open_in_memory();
        let scopes = UserScopes::new(Arc::new(db.clone()), EventBus::new(16), dir.clone());
        (
            SkillsRpc {
                db,
                scopes,
                data: dir.clone(),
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
        rpc: SkillsRpc,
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
    fn a_users_own_skills_are_open_to_them() {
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
        crate::skills::seed_shipped_in(&data);
        for cmd in ["skill_delete_user", "skill_restore_shipped"] {
            let refused = rpc
                .call(cmd, json!({ "name": "init" }), HostRpcCaller::default())
                .await
                .unwrap_err();
            assert!(refused.contains("administrator"), "{cmd}: {refused}");
        }
        assert!(data.join("skills/init/SKILL.md").is_file());
    }

    #[tokio::test]
    async fn lists_deletes_and_restores_the_callers_shipped_skills() {
        let (rpc, data) = rpc("skills");
        crate::skills::seed_shipped_in(&data);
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

    /// A browser on the desktop: no users, and no administrator.
    fn desktop(name: &str) -> (SkillsRpc, PathBuf) {
        let (rpc, _) = rpc(name);
        let base = rpc.data.with_extension("repos");
        let _ = std::fs::remove_dir_all(&base);
        for repo in ["yes", "no"] {
            let skill = base.join(repo).join(".agents/skills").join(repo);
            std::fs::create_dir_all(base.join(repo).join(".git")).unwrap();
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(base.join(repo).join("AGENTS.md"), format!("Say {repo}.")).unwrap();
            write_skill(&skill, repo);
        }
        (rpc, base.canonicalize().unwrap())
    }

    fn write_skill(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: d\n---\nSteps."),
        )
        .unwrap();
    }

    fn save(rpc: &SkillsRpc, skills: Value) {
        haruspex_core::settings::put_section_value(
            &rpc.db,
            haruspex_core::settings::SettingsSection::Code,
            &json!({ "skills": skills }),
        )
        .unwrap();
    }

    /// `cmd` from a browser on the desktop, its folder checked as core does.
    async fn page(rpc: &SkillsRpc, cmd: &str, args: Value) -> Result<Value, String> {
        let mut caller = HostRpcCaller::default();
        if let Some(FolderArg::At(field)) = folder_arg(cmd) {
            caller.folder = Some(rpc.folder(&caller, args[field].as_str().unwrap_or(""))?);
        }
        rpc.call(cmd, args, caller).await
    }

    fn names(list: &Value) -> Vec<&str> {
        let list = list.as_array().unwrap();
        list.iter().filter_map(|s| s["name"].as_str()).collect()
    }

    #[tokio::test]
    async fn a_browser_on_the_desktop_has_the_skills_settings_names() {
        let (rpc, base) = desktop("desktop-skills");
        write_skill(&base.join("more/tidy"), "tidy");
        write_skill(&base.join("private/hidden"), "hidden");
        save(&rpc, json!({ "extraDirs": [base.join("more")] }));
        // The folders are the saved ones, whatever the browser names.
        let args = json!({ "extraDirs": [base.join("private")] });
        let list = page(&rpc, "skills_list", args.clone()).await.unwrap();
        assert!(names(&list).contains(&"tidy"), "{list}");
        assert!(!names(&list).contains(&"hidden"), "{list}");
        let mut hidden = args;
        hidden["name"] = json!("hidden");
        assert!(page(&rpc, "skill_read", hidden).await.is_err());
        let doc = page(&rpc, "skill_read", json!({ "name": "tidy" })).await;
        assert!(doc.unwrap()["body"].as_str().unwrap().contains("Steps."));
    }

    #[tokio::test]
    async fn a_browser_on_the_desktop_goes_by_the_answer_given_in_the_window() {
        let (rpc, base) = desktop("desktop-trust");
        let repo = |name: &str| base.join(name).to_string_lossy().into_owned();
        let (yes, no) = (repo("yes"), repo("no"));
        save(
            &rpc,
            json!({ "trustedRepos": {
                yes.as_str(): { "trusted": true },
                no.as_str(): { "trusted": false }
            } }),
        );
        for (root, trusted) in [(&yes, true), (&no, false)] {
            let args = json!({ "cwd": root });
            let found = page(&rpc, "skills_project_root", args).await;
            assert_eq!(found, Ok(json!(root)));
            let args = json!({ "projectRoot": root });
            let list = page(&rpc, "skills_list", args).await.unwrap();
            assert_eq!(names(&list).iter().any(|n| root.ends_with(n)), trusted);
            let args = json!({ "root": yes, "cwd": root });
            let md = page(&rpc, "skills_agents_md", args).await.unwrap();
            assert_eq!(md.is_object(), trusted, "{md}");
        }
        // Nor does it read a folder no turn may work in.
        for dir in ["/etc", &rpc.data.to_string_lossy()] {
            let args = json!({ "projectRoot": dir });
            assert!(page(&rpc, "skills_list", args).await.is_err(), "{dir}");
        }
    }

    #[tokio::test]
    async fn a_browser_on_the_desktop_goes_without_a_repo_that_changed_since() {
        let (rpc, base) = desktop("desktop-changed");
        let root = base.join("yes").to_string_lossy().into_owned();
        let answer = json!({ "trusted": true, "origin": null, "skills": ["yes"] });
        save(&rpc, json!({ "trustedRepos": { root.as_str(): answer } }));
        // Whether `/` offers its skill, `/yes` runs it, and AGENTS.md is read.
        let used = || async {
            let args = json!({ "projectRoot": root, "name": "yes", "cwd": root, "root": root });
            let list = page(&rpc, "skills_list", args.clone()).await.unwrap();
            let read = page(&rpc, "skill_read", args.clone()).await;
            let md = page(&rpc, "skills_agents_md", args).await.unwrap();
            [names(&list).contains(&"yes"), read.is_ok(), md.is_object()]
        };
        assert_eq!(used().await, [true; 3]);
        let config = base.join("yes/.git/config");
        std::fs::write(&config, "[remote \"origin\"]\n\turl = https://h/r.git\n").unwrap();
        assert_eq!(used().await, [false; 3]);
        std::fs::remove_file(&config).unwrap();
        assert_eq!(used().await, [true; 3]);
        write_skill(&base.join("yes/.claude/skills/pulled"), "pulled");
        assert_eq!(used().await, [false; 3]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_repo_reached_by_a_link_is_known_by_the_name_the_window_trusted() {
        let (rpc, base) = desktop("desktop-link");
        let link = base.join("link");
        std::os::unix::fs::symlink(base.join("yes"), &link).unwrap();
        std::fs::create_dir(base.join("yes/src")).unwrap();
        let link = link.to_string_lossy().into_owned();
        save(
            &rpc,
            json!({ "trustedRepos": { link.as_str(): { "trusted": true } } }),
        );
        let cwd = format!("{link}/src");
        let root = page(&rpc, "skills_project_root", json!({ "cwd": cwd })).await;
        assert_eq!(root, Ok(json!(link)));
        let args = json!({ "root": link, "cwd": cwd });
        let md = page(&rpc, "skills_agents_md", args).await.unwrap();
        assert_eq!(md["text"], "From AGENTS.md:\nSay yes.");
        let list = page(&rpc, "skills_list", json!({ "projectRoot": link })).await;
        assert!(names(&list.unwrap()).contains(&"yes"));
    }
}
