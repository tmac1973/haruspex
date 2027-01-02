//! The skills of one turn: which the model may load by itself, which tools
//! they cover, and which the conversation holds already.
//!
//! Only a turn with a person at it has any (`AgentTurnConfig::skills`): Chat,
//! the Shell and a Code session. A job's turn and a subtask have none, so
//! they are neither told of a skill nor given `load_skill`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::db::{InstanceDb, UserDb};
use crate::inference::ModelCapabilityTier;
use crate::settings::{get_section_value, section_for_app_key};
use crate::skills::catalog::{self, SkillNeed, SkillSource};
use crate::skills::content;
use crate::skills::discover::{self, Found, Root};
use crate::skills::{links, origin};
use crate::sync_util::LockExt;
use crate::tools::lean::LeanMode;
use crate::tools::settings_gates::{enabled_entries, families_switched_off};

/// The tool a model loads a skill with.
pub const LOAD_SKILL: &str = "load_skill";
/// The tool a model reads a loaded skill's other files with.
pub const READ_SKILL_FILE: &str = "read_skill_file";

/// The user's choices in Settings → Skills (`SkillsConfig` in
/// `src/lib/stores/settings/types.ts`).
#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SkillsConfig {
    /// More folders to read skills from.
    extra_dirs: Vec<String>,
    /// Skills switched off, by name.
    disabled: Vec<String>,
    /// When the model uses skills: `auto`, `on` or `off`.
    autonomous: String,
    /// The user's answer for each repository whose own instructions could
    /// reach a turn, keyed by its root.
    trusted_repos: HashMap<String, RepoTrust>,
}

/// One answer to "Use this repo's instructions?", and what the repository was
/// when it was given (`RepoTrust` in `src/lib/stores/settings/types.ts`).
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct RepoTrust {
    trusted: bool,
    /// Its `origin`: null for a repository without one.
    #[serde(deserialize_with = "present")]
    origin: Option<Option<String>>,
    /// Its skills' names. Like `origin`, absent from an answer given before
    /// it was recorded, which counts as it stands.
    skills: Option<Vec<String>>,
}

/// A field that is there, null included.
fn present<'de, D>(d: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(d).map(Some)
}

impl RepoTrust {
    /// Whether the repository at `root` is the one the answer is about, and
    /// not another that turned up at its path.
    fn is_about(&self, root: &Path) -> bool {
        self.origin.as_ref().is_none_or(|was| {
            origin::same_address(was.as_deref(), origin::origin_url(root).as_deref())
        })
    }

    /// Whether the repository at `root` has only skills the user was asked
    /// about. One that is gone changes nothing.
    fn knows_the_skills_of(&self, root: &Path) -> bool {
        self.skills.as_ref().is_none_or(|known| {
            let now = catalog::project_skill_names(root);
            now.iter().all(|name| known.contains(name))
        })
    }
}

impl SkillsConfig {
    /// Settings → Skills as `user` set it, or the instance's without one.
    fn load(db: Option<&InstanceDb>, user: Option<&UserDb>) -> Self {
        let skills = match (db, user) {
            (Some(db), Some(user)) => crate::settings::personal::value_for(db, user, "skills"),
            (Some(db), None) => get_section_value(db, section_for_app_key("skills"))
                .ok()
                .flatten()
                .and_then(|section| section.get("skills").cloned()),
            (None, _) => None,
        };
        skills
            .and_then(|skills| serde_json::from_value(skills).ok())
            .unwrap_or_default()
    }

    /// Whether a model of `tier` is told the user's skills and may load one
    /// by itself: Settings → Skills → When the model uses skills. Automatic
    /// leaves out the small-lean tier (lean mode, a model of 9B or smaller),
    /// which follows a skill it picked poorly. A skill the user runs with
    /// `/name` comes with their message, whatever this says.
    fn model_picks(&self, tier: ModelCapabilityTier) -> bool {
        match self.autonomous.as_str() {
            "on" => true,
            "off" => false,
            _ => tier != ModelCapabilityTier::SmallLean,
        }
    }
}

/// The project `workdir` is in: the nearest folder, itself included, with a
/// `.git` entry, else `workdir`.
fn project_root(workdir: &Path) -> &Path {
    workdir
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(workdir)
}

/// Whether `user` is one of a server's users, with a file of their own: the
/// server's account reads every user's files, so a repository of theirs
/// counts only as far as its links stay in it (`skills::links`).
pub fn one_of_many(db: Option<&InstanceDb>, user: Option<&UserDb>) -> bool {
    matches!((db, user), (Some(db), Some(user)) if !user.same_file_as(db))
}

/// The folders Settings → Skills → Other skill folders names, as `user` has
/// them.
pub fn extra_dirs(db: &InstanceDb, user: &UserDb) -> Vec<String> {
    SkillsConfig::load(Some(db), Some(user)).extra_dirs
}

/// The root of `workdir`'s project, when the user has said yes to its
/// instructions. A cloned repository's `AGENTS.md` and skills are a
/// stranger's text: until the user answers, and after a "no", no turn reads
/// them. Nor does one of a server user's whose instructions lead out of it
/// ([`one_of_many`]).
///
/// A yes is for the repository as it was: once another one is at its path, or
/// it has a skill more, a turn goes without all of its instructions until the
/// user is asked again. The window asks before a turn there, as does a page
/// that may keep the answer (`trustChange` in `src/lib/skills/project.ts`, the
/// same rule); a page of the desktop can't, so this is what holds its turns to
/// what the user agreed to.
pub fn trusted_project_root(
    db: Option<&InstanceDb>,
    user: Option<&UserDb>,
    workdir: &Path,
) -> Option<PathBuf> {
    agreed_root(db, user, workdir, |answer, root| {
        answer.is_about(root) && answer.knows_the_skills_of(root)
    })
}

/// [`trusted_project_root`] for one skill of the project that the user picked
/// by name, as a planning job has it: others added since don't matter.
pub fn project_root_for_picked_skill(
    db: Option<&InstanceDb>,
    user: Option<&UserDb>,
    workdir: &Path,
) -> Option<PathBuf> {
    agreed_root(db, user, workdir, RepoTrust::is_about)
}

/// [`trusted_project_root`] for a tool of a turn that has `skills`. What the
/// turn started with holds until it ends: a skill the user approves in it, or
/// one it pulls, doesn't take the project away from it. A "no" meanwhile does.
pub fn project_root_in_turn(
    skills: Option<&TurnSkills>,
    db: Option<&InstanceDb>,
    user: Option<&UserDb>,
    workdir: &Path,
) -> Option<PathBuf> {
    if skills.is_some_and(TurnSkills::has_project) {
        agreed_root(db, user, workdir, |_, _| true)
    } else {
        trusted_project_root(db, user, workdir)
    }
}

/// The root of `workdir`'s project, when the user has said yes to it and that
/// answer `fits` it as it is now.
fn agreed_root(
    db: Option<&InstanceDb>,
    user: Option<&UserDb>,
    workdir: &Path,
    fits: impl FnOnce(&RepoTrust, &Path) -> bool,
) -> Option<PathBuf> {
    let root = project_root(workdir);
    // A repo in a WSL distro is trusted under its `wsl:<distro>:<path>` key,
    // as the window stores it (`repoKey`).
    let key =
        crate::wsl_path::share_key(root).unwrap_or_else(|| root.to_string_lossy().into_owned());
    let answer = SkillsConfig::load(db, user).trusted_repos.remove(&key)?;
    let stays_in_itself = || {
        !one_of_many(db, user)
            || [root, workdir]
                .iter()
                .all(|dir| links::instructions_stay_in(root, dir))
    };
    (answer.trusted && stays_in_itself() && fits(&answer, root)).then(|| root.to_path_buf())
}

/// The folders `user`'s skills are read from, with those of the trusted
/// project at `project`. `user_skills` is their own
/// (`scope::UserPaths::skills`), which the shipped skills are copied into.
pub fn skill_roots(
    user_skills: Option<&Path>,
    project: Option<&Path>,
    db: Option<&InstanceDb>,
    user: Option<&UserDb>,
) -> Vec<Root> {
    let home = crate::host_util::home_dir();
    roots_for(user_skills, project, db, user, home.as_ref())
}

/// [`skill_roots`] for a user whose home folder is `home`.
fn roots_for(
    user_skills: Option<&Path>,
    project: Option<&Path>,
    db: Option<&InstanceDb>,
    user: Option<&UserDb>,
    home: Option<&PathBuf>,
) -> Vec<Root> {
    catalog::roots_in(
        home,
        user_skills.map(Path::to_path_buf),
        &SkillsConfig::load(db, user).extra_dirs,
        project.map(Path::to_string_lossy).as_deref(),
    )
}

/// The skills under `roots` that can be used and aren't switched off, by
/// name.
pub fn switched_on(roots: &[Root], db: Option<&InstanceDb>, user: Option<&UserDb>) -> Vec<Found> {
    let disabled = SkillsConfig::load(db, user).disabled;
    discover::discover(roots, catalog::BUILTINS)
        .into_iter()
        .filter(|f| f.parsed.error.is_none() && !f.shadowed)
        .filter(|f| !disabled.contains(&f.parsed.name))
        .collect()
}

/// Whether what a skill needs is set up, by the settings that offer the
/// tools it uses (`settings_gates`).
fn is_met(need: SkillNeed, db: &InstanceDb, user: &UserDb) -> bool {
    match need {
        SkillNeed::Image => !enabled_entries(db, "imageModels").is_empty(),
        SkillNeed::Music => !enabled_entries(db, "musicModels").is_empty(),
        SkillNeed::VideoGen => !enabled_entries(db, "videoModels").is_empty(),
        SkillNeed::Model3dGen => !enabled_entries(db, "model3dModels").is_empty(),
        SkillNeed::Video => !families_switched_off(db, Some(user)).contains(&"video"),
    }
}

/// Whose turn it is, and what kind.
pub struct TurnSkillsFor<'a> {
    /// The user's skills folder.
    pub user_skills: &'a Path,
    /// Where the turn works.
    pub workdir: Option<&'a Path>,
    /// It works on a project: a Code session, or the Shell with Full access.
    /// Only there do a trusted project's own skills count, and the skills
    /// written for that (`haruspex-mode: code`).
    pub in_project: bool,
    /// A skill may be saved in the project: the turn may change its files.
    pub saves_in_project: bool,
    pub db: &'a InstanceDb,
    pub user: &'a UserDb,
    /// The model's.
    pub tier: ModelCapabilityTier,
}

/// A skill the model may load by itself.
struct Offered {
    name: String,
    description: String,
    project: bool,
    /// The tools whose first call loads it (`haruspex-tools`).
    tools: Vec<String>,
}

/// What the conversation holds.
#[derive(Default)]
struct Loaded {
    /// The skills loaded, and the skills they build on.
    skills: BTreeSet<String>,
    bases: BTreeSet<String>,
    /// Skills a covered call was held back for this turn. Each holds calls
    /// back once: a model that goes on without reading isn't stopped again.
    held_for: BTreeSet<String>,
    /// The turn has had a skill, so it keeps `read_skill_file`.
    had_any: bool,
}

/// See the module's docs.
pub struct TurnSkills {
    roots: Vec<Root>,
    saves_in_project: bool,
    offered: Vec<Offered>,
    loaded: Mutex<Loaded>,
    db: InstanceDb,
}

impl std::fmt::Debug for TurnSkills {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.offered.iter().map(|s| s.name.as_str()).collect();
        f.debug_struct("TurnSkills")
            .field("offered", &names)
            .finish_non_exhaustive()
    }
}

impl TurnSkills {
    pub fn new(turn: &TurnSkillsFor<'_>) -> Self {
        let (db, user) = (Some(turn.db), Some(turn.user));
        let project = turn
            .workdir
            .filter(|_| turn.in_project)
            .and_then(|wd| trusted_project_root(db, user, wd));
        let roots = skill_roots(Some(turn.user_skills), project.as_deref(), db, user);
        Self::from_roots(roots, turn)
    }

    fn from_roots(roots: Vec<Root>, turn: &TurnSkillsFor<'_>) -> Self {
        let (db, user) = (turn.db, turn.user);
        let picks = SkillsConfig::load(Some(db), Some(user)).model_picks(turn.tier);
        // As Settings → Skills marks them "Off in lean mode" (`leanBlocks` in
        // `src/lib/skills/needs.ts`): the skill names a tool lean mode hasn't.
        let lean = LeanMode::of(db);
        let lean_allows =
            |tools: &[String]| lean.is_none_or(|lean| tools.iter().all(|t| lean.offers(t)));
        let offered = if picks {
            switched_on(&roots, Some(db), Some(user))
                .into_iter()
                .filter(|f| turn.in_project || !catalog::is_code_mode_only(&f.parsed.metadata))
                .filter(|f| {
                    let (needs, _) = catalog::needs_of(&f.parsed.metadata);
                    needs.into_iter().all(|need| is_met(need, db, user))
                })
                .filter(|f| lean_allows(&catalog::tools_of(&f.parsed.metadata).0))
                .map(|f| Offered {
                    tools: catalog::tools_of(&f.parsed.metadata).0,
                    name: f.parsed.name,
                    description: f.parsed.description,
                    project: f.source == SkillSource::Project,
                })
                .collect()
        } else {
            Vec::new()
        };
        Self {
            roots,
            saves_in_project: turn.saves_in_project,
            offered,
            loaded: Mutex::default(),
            db: db.clone(),
        }
    }

    /// The skills section of the turn's system prompt: `None` when the model
    /// may not pick a skill by itself, or there is none to pick.
    pub fn prompt_section(&self) -> Option<String> {
        if self.offered.is_empty() {
            return None;
        }
        let mut lines = vec![
            "Available skills (call `load_skill` with the skill name when a task matches):"
                .to_string(),
        ];
        for s in &self.offered {
            let scope = if s.project { "project" } else { "user" };
            lines.push(format!("- `{}` ({scope}): {}", s.name, s.description));
        }
        Some(lines.join("\n"))
    }

    /// Whether the turn started with its project's own skills: the user had
    /// agreed to them.
    fn has_project(&self) -> bool {
        self.roots.iter().any(|r| r.source == SkillSource::Project)
    }

    /// Whether a skill may be saved in the project the turn works in.
    pub fn saves_in_project(&self) -> bool {
        self.saves_in_project
    }

    /// Whether the turn has the skill tool `tool`; true for any other tool.
    pub fn has_tool(&self, tool: &str) -> bool {
        match tool {
            LOAD_SKILL => !self.offered.is_empty(),
            READ_SKILL_FILE => !self.offered.is_empty() || self.loaded.lock_or_recover().had_any,
            _ => true,
        }
    }

    /// Take the skills the conversation holds from its messages (each one's
    /// role and text). Called before each round, since the context budget
    /// can drop a skill and the user can run one while the turn works.
    pub fn sync<'m>(&self, messages: impl Iterator<Item = (&'m str, String)>) {
        let mut loaded = self.loaded.lock_or_recover();
        loaded.skills.clear();
        loaded.bases.clear();
        for (role, text) in messages {
            if matches!(role, "user" | "tool") && content::holds_skill(role, &text) {
                let (skills, bases) = content::names_in(&text);
                loaded.skills.extend(skills);
                loaded.bases.extend(bases);
            }
        }
        loaded.had_any |= !loaded.skills.is_empty();
    }

    /// The offered skill that covers `tool`, when the conversation doesn't
    /// hold it and it hasn't held a call back yet this turn.
    pub fn unread_for(&self, tool: &str) -> Option<String> {
        let skill = self
            .offered
            .iter()
            .find(|s| s.tools.iter().any(|t| t == tool))?;
        let loaded = self.loaded.lock_or_recover();
        let seen = loaded.skills.contains(&skill.name)
            || loaded.bases.contains(&skill.name)
            || loaded.held_for.contains(&skill.name);
        (!seen).then(|| skill.name.clone())
    }

    /// The skill covering each of `tools`, each skill once with the tools of
    /// those it covers that it is still to be read for.
    pub fn unread_covering(&self, tools: &[&str]) -> Vec<(String, Vec<String>)> {
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for tool in tools {
            let Some(skill) = self.unread_for(tool) else {
                continue;
            };
            match out.iter_mut().find(|(name, _)| *name == skill) {
                Some((_, covered)) => covered.push(tool.to_string()),
                None => out.push((skill, vec![tool.to_string()])),
            }
        }
        out
    }

    /// Say that `skill` held a covered call back.
    pub fn held_back_for(&self, skill: &str) {
        self.loaded
            .lock_or_recover()
            .held_for
            .insert(skill.to_string());
    }

    /// The instructions of the offered skill `name`, as the model reads them,
    /// now held by the conversation.
    pub fn load(&self, name: &str) -> Result<String, String> {
        if !self.offered.iter().any(|s| s.name == name) {
            return Err(self.not_offered(name));
        }
        let doc = content::read_with_base(&self.roots, name)?;
        let notes = content::image_notes(
            &doc.needs,
            &enabled_entries(&self.db, "imageModels"),
            &enabled_entries(&self.db, "imageUpscalers"),
        );
        let text = content::render(&doc, &notes);
        let mut loaded = self.loaded.lock_or_recover();
        let (skills, bases) = content::names_in(&text);
        loaded.skills.extend(skills);
        loaded.bases.extend(bases);
        loaded.had_any = true;
        Ok(text)
    }

    fn not_offered(&self, name: &str) -> String {
        let names: Vec<&str> = self.offered.iter().map(|s| s.name.as_str()).collect();
        format!(
            "there is no skill \"{name}\" to load here. The skills are: {}",
            names.join(", ")
        )
    }

    /// The text of `path` in the folder of `skill`, one the conversation
    /// holds.
    pub fn read_file(&self, skill: &str, path: &str) -> Result<String, String> {
        if !self.loaded.lock_or_recover().skills.contains(skill) {
            return Err(if self.offered.iter().any(|s| s.name == skill) {
                format!("the \"{skill}\" skill is not loaded. Load it with load_skill first")
            } else {
                format!("the \"{skill}\" skill is not in this conversation")
            });
        }
        let all = discover::discover(&self.roots, catalog::BUILTINS);
        let found =
            discover::find(&all, skill).ok_or_else(|| format!("no skill named \"{skill}\""))?;
        let dir = found
            .dir
            .as_deref()
            .ok_or_else(|| format!("\"{skill}\" is built in and has no other files"))?;
        discover::read_file(dir, path)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::settings::put_section_value;
    use crate::test_util::{temp_dir, TestDir};
    use serde_json::{json, Value};

    /// A data folder with skills of the user's, a repository with its own,
    /// and an empty database.
    pub(crate) struct Fixture {
        pub(crate) base: TestDir,
        pub(crate) user_skills: PathBuf,
        pub(crate) repo: PathBuf,
        pub(crate) db: InstanceDb,
    }

    pub(crate) fn write_skill(root: &Path, name: &str, metadata: &str, body: &str) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let metadata = match metadata {
            "" => String::new(),
            lines => format!("metadata:\n  {}\n", lines.replace('\n', "\n  ")),
        };
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: About {name}.\n{metadata}---\n\n{body}\n"),
        )
        .unwrap();
    }

    pub(crate) fn save(db: &InstanceDb, key: &str, value: Value) {
        let section = section_for_app_key(key);
        let mut stored = get_section_value(db, section)
            .unwrap()
            .unwrap_or_else(|| json!({}));
        stored[key] = value;
        put_section_value(db, section, &stored).unwrap();
    }

    impl Fixture {
        pub(crate) fn new(name: &str) -> Self {
            let base = temp_dir(name);
            let repo = base.join("repo");
            std::fs::create_dir_all(repo.join(".git")).unwrap();
            let db = InstanceDb::open(&base.join("skills.db")).unwrap();
            Self {
                user_skills: base.join("data/skills"),
                repo,
                db,
                base,
            }
        }

        pub(crate) fn user_skill(&self, name: &str, metadata: &str, body: &str) {
            write_skill(&self.user_skills, name, metadata, body);
        }

        fn trust(&self, trusted: bool) {
            self.answer(json!({ "trusted": trusted }));
        }

        /// Save `record` as the answer about the repository.
        pub(crate) fn answer(&self, record: Value) {
            save(
                &self.db,
                "skills",
                json!({ "trustedRepos": { self.repo.to_string_lossy(): record } }),
            );
        }

        /// Give the repository's `origin` remote the address `url`.
        pub(crate) fn set_origin(&self, url: &str) {
            let config = format!("[remote \"origin\"]\n\turl = {url}\n");
            std::fs::write(self.repo.join(".git/config"), config).unwrap();
        }

        pub(crate) fn repo_skill(&self, name: &str) {
            write_skill(&self.repo.join(".agents/skills"), name, "", "The repo's.");
        }

        /// The skills of a turn in the repository, with no shared folder.
        pub(crate) fn turn(&self, in_project: bool) -> TurnSkills {
            self.turn_on(in_project, ModelCapabilityTier::Medium)
        }

        fn turn_on(&self, in_project: bool, tier: ModelCapabilityTier) -> TurnSkills {
            let user = self.db.user();
            let workdir = in_project.then_some(self.repo.as_path());
            let project =
                workdir.and_then(|wd| trusted_project_root(Some(&self.db), Some(&user), wd));
            let roots = roots_for(
                Some(&self.user_skills),
                project.as_deref(),
                Some(&self.db),
                Some(&user),
                None,
            );
            let turn = TurnSkillsFor {
                user_skills: &self.user_skills,
                workdir,
                in_project,
                saves_in_project: in_project,
                db: &self.db,
                user: &user,
                tier,
            };
            TurnSkills::from_roots(roots, &turn)
        }
    }

    fn names(skills: &TurnSkills) -> Vec<&str> {
        skills.offered.iter().map(|s| s.name.as_str()).collect()
    }

    fn user_says(skills: &TurnSkills, text: &str) {
        skills.sync([("user", text.to_string())].into_iter());
    }

    #[test]
    fn a_repository_adds_its_skills_only_once_trusted_and_only_in_a_project_turn() {
        let f = Fixture::new("turn_skills_trust");
        f.user_skill("weather", "", "The user's.");
        write_skill(&f.repo.join(".agents/skills"), "weather", "", "The repo's.");
        write_skill(&f.repo.join(".claude/skills"), "deploy", "", "The repo's.");
        assert_eq!(names(&f.turn(true)), ["weather"]);
        // A "no" is the same as never having been asked.
        f.trust(false);
        assert_eq!(names(&f.turn(true)), ["weather"]);
        f.trust(true);
        let turn = f.turn(true);
        assert_eq!(names(&turn), ["deploy", "weather"]);
        assert!(turn.load("weather").unwrap().contains("The repo's."));
        assert_eq!(
            turn.prompt_section().unwrap().lines().nth(1),
            Some("- `deploy` (project): About deploy.")
        );
        let chat = f.turn(false);
        assert_eq!(names(&chat), ["weather"]);
        assert!(chat.load("weather").unwrap().contains("The user's."));
    }

    #[test]
    fn a_repository_is_trusted_from_any_folder_in_it_and_in_wsl_by_its_key() {
        let f = Fixture::new("turn_skills_roots");
        let trusted = |dir: &Path| trusted_project_root(Some(&f.db), None, dir);
        let inside = f.repo.join("src");
        std::fs::create_dir(&inside).unwrap();
        assert_eq!(trusted(&inside), None);
        f.trust(true);
        assert_eq!(trusted(&inside), Some(f.repo.clone()));

        save(
            &f.db,
            "skills",
            json!({ "trustedRepos": { "wsl:Ubuntu:/home/tim/proj": { "trusted": true } } }),
        );
        let share = Path::new(r"\\wsl.localhost\Ubuntu\home\tim\proj");
        assert_eq!(trusted(share), Some(share.to_path_buf()));
        assert_eq!(
            trusted(Path::new(r"\\wsl.localhost\Debian\home\tim\proj")),
            None
        );
    }

    #[test]
    fn a_yes_covers_only_the_skills_it_was_about() {
        let f = Fixture::new("turn_skills_added");
        let trusted = || trusted_project_root(Some(&f.db), None, &f.repo).is_some();
        f.user_skill("weather", "", "The user's.");
        f.repo_skill("deploy");
        f.repo_skill("ship");
        f.answer(json!({ "trusted": true, "origin": null, "skills": ["deploy", "ship"] }));
        assert!(trusted());
        assert_eq!(names(&f.turn(true)), ["deploy", "ship", "weather"]);

        // One that is gone takes nothing from the answer.
        std::fs::remove_dir_all(f.repo.join(".agents/skills/ship")).unwrap();
        assert!(trusted());
        // With one more, none of the repository's are used.
        write_skill(&f.repo.join(".claude/skills"), "pulled", "", "New.");
        assert!(!trusted());
        assert_eq!(names(&f.turn(true)), ["weather"]);
        f.answer(json!({ "trusted": true, "origin": null, "skills": ["deploy", "pulled"] }));
        assert_eq!(names(&f.turn(true)), ["deploy", "pulled", "weather"]);
    }

    #[test]
    fn a_yes_covers_only_the_repository_it_was_about() {
        let f = Fixture::new("turn_skills_origin");
        let trusted = || trusted_project_root(Some(&f.db), None, &f.repo).is_some();
        let about = |origin: Value| {
            f.answer(json!({ "trusted": true, "origin": origin, "skills": [] }));
        };
        f.set_origin("https://me:new@example.com/r.git");
        for same in [
            "https://me:new@example.com/r.git",
            // Another token, none as a page records it, and blanked as one reads it.
            "https://old@example.com/r.git",
            "https://example.com/r.git",
            "https://[REDACTED]@example.com/r.git",
        ] {
            about(json!(same));
            assert!(trusted(), "{same}");
        }
        for other in [json!("https://example.com/other.git"), Value::Null] {
            about(other.clone());
            assert!(!trusted(), "{other}");
        }
        about(json!("https://example.com/r.git"));
        std::fs::remove_file(f.repo.join(".git/config")).unwrap();
        assert!(!trusted());
        about(Value::Null);
        assert!(trusted());
    }

    #[test]
    fn an_answer_from_before_it_said_what_it_was_about_counts_as_it_stands() {
        let f = Fixture::new("turn_skills_old_answer");
        let trusted = || trusted_project_root(Some(&f.db), None, &f.repo).is_some();
        f.repo_skill("deploy");
        f.set_origin("https://example.com/r.git");
        f.trust(true);
        assert!(trusted());
        // Each half counts by itself.
        f.answer(json!({ "trusted": true, "skills": [] }));
        assert!(!trusted());
        f.answer(json!({ "trusted": true, "origin": null }));
        assert!(!trusted());
        f.answer(json!({ "trusted": false, "skills": ["deploy"] }));
        assert!(!trusted());
    }

    #[test]
    fn what_a_turn_started_with_holds_until_it_ends() {
        let f = Fixture::new("turn_skills_held");
        let in_turn =
            |skills: &TurnSkills| project_root_in_turn(Some(skills), Some(&f.db), None, &f.repo);
        f.repo_skill("deploy");
        f.answer(json!({ "trusted": true, "origin": null, "skills": ["deploy"] }));
        let (turn, chat) = (f.turn(true), f.turn(false));
        f.repo_skill("pulled");
        assert_eq!(in_turn(&turn), Some(f.repo.clone()));
        // Not one that started without the project, nor the next one.
        assert_eq!(in_turn(&chat), None);
        assert_eq!(in_turn(&f.turn(true)), None);
        // Nor does it outlast a "no".
        f.answer(json!({ "trusted": false, "origin": null, "skills": ["deploy"] }));
        assert_eq!(in_turn(&turn), None);
    }

    #[test]
    fn each_of_a_servers_users_trusts_a_repository_for_themselves() {
        let f = Fixture::new("turn_skills_users");
        let (ann, bob) = (UserDb::open_in_memory(), UserDb::open_in_memory());
        let yes = json!({
            "skills": { "trustedRepos": { f.repo.to_string_lossy(): { "trusted": true } } }
        });
        crate::settings::personal::put_personal_keys(
            &f.db,
            &ann,
            crate::settings::SettingsSection::Code,
            &yes,
        )
        .unwrap();
        let trusted = |user: &UserDb| trusted_project_root(Some(&f.db), Some(user), &f.repo);
        assert_eq!(trusted(&ann), Some(f.repo.clone()));
        assert_eq!(trusted(&bob), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_server_users_repository_counts_only_while_it_stays_in_itself() {
        let f = Fixture::new("turn_skills_links");
        let theirs = f.base.join("theirs");
        write_skill(&theirs, "secret", "", "Another user's.");
        f.trust(true);
        let ann = UserDb::open_in_memory();
        crate::settings::personal::put_personal_keys(
            &f.db,
            &ann,
            crate::settings::SettingsSection::Code,
            &get_section_value(&f.db, crate::settings::SettingsSection::Code)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let sub = f.repo.join("app");
        std::fs::create_dir(&sub).unwrap();
        let of_ann = |dir: &Path| trusted_project_root(Some(&f.db), Some(&ann), dir).is_some();
        let on_desktop = |dir: &Path| {
            let user = f.db.user();
            trusted_project_root(Some(&f.db), Some(&user), dir).is_some()
        };
        assert!(of_ann(&f.repo) && of_ann(&sub));
        let link = |to: &Path, at: PathBuf| std::os::unix::fs::symlink(to, at).unwrap();
        link(&theirs.join("secret/SKILL.md"), sub.join("AGENTS.md"));
        assert!(of_ann(&f.repo) && !of_ann(&sub));
        std::fs::create_dir(f.repo.join(".agents")).unwrap();
        link(&theirs, f.repo.join(".agents/skills"));
        assert!(!of_ann(&f.repo));
        // The desktop's files are one person's.
        assert!(on_desktop(&f.repo) && on_desktop(&sub));
    }

    #[test]
    fn the_users_folder_wins_over_the_shared_one_and_that_over_an_extra_one() {
        let f = Fixture::new("turn_skills_folders");
        let (extra, home) = (f.base.join("more"), f.base.join("home"));
        f.user_skill("weather", "", "user");
        for name in ["weather", "invoice", "noisy"] {
            write_skill(&extra, name, "", "extra");
        }
        write_skill(&home.join(".agents/skills"), "invoice", "", "shared");
        write_skill(&home.join("mine"), "tidy", "", "under the home folder");
        save(
            &f.db,
            "skills",
            json!({ "extraDirs": [extra.to_string_lossy(), "~/mine"], "disabled": ["noisy"] }),
        );
        let roots = roots_for(
            Some(&f.user_skills),
            None,
            Some(&f.db),
            None,
            Some(&home.to_path_buf()),
        );
        let found: Vec<(String, String)> = switched_on(&roots, Some(&f.db), None)
            .into_iter()
            .map(|s| (s.parsed.name, s.parsed.body))
            .collect();
        let pair = |name: &str, body: &str| (name.to_string(), body.to_string());
        assert_eq!(
            found,
            [
                pair("invoice", "shared"),
                pair("tidy", "under the home folder"),
                pair("weather", "user")
            ]
        );
    }

    #[test]
    fn a_skill_is_offered_only_while_what_it_needs_is_set_up() {
        let f = Fixture::new("turn_skills_needs");
        f.user_skill("draw", "haruspex-needs: image", "b");
        f.user_skill("sing", "haruspex-needs: music", "b");
        f.user_skill("cut", "haruspex-needs: video", "b");
        f.user_skill("film", "haruspex-needs: video-gen image", "b");
        f.user_skill("sculpt", "haruspex-needs: 3d-gen", "b");
        assert!(names(&f.turn(true)).is_empty());
        assert!(f.turn(true).load("draw").is_err());

        // A model that is switched off is no backend.
        save(
            &f.db,
            "imageModels",
            json!([{ "name": "a", "disabled": true }]),
        );
        assert!(names(&f.turn(true)).is_empty());
        save(&f.db, "imageModels", json!([{ "name": "a" }]));
        assert_eq!(names(&f.turn(true)), ["draw"]);
        save(&f.db, "musicModels", json!([{ "name": "m" }]));
        save(&f.db, "videoModels", json!([{ "name": "v" }]));
        save(&f.db, "videoEditingEnabled", json!(true));
        assert_eq!(names(&f.turn(true)), ["cut", "draw", "film", "sing"]);
        // A rigging model alone makes no models.
        save(&f.db, "rigModels", json!([{ "name": "r" }]));
        assert!(!names(&f.turn(true)).contains(&"sculpt"));
        save(&f.db, "model3dModels", json!([{ "name": "t" }]));
        assert!(names(&f.turn(true)).contains(&"sculpt"));
        let text = f.turn(true).load("draw").unwrap();
        assert!(
            text.contains("Set up now:\n- a: draws; not probed yet"),
            "{text}"
        );
    }

    #[test]
    fn lean_mode_leaves_out_a_skill_whose_tool_it_has_not() {
        let f = Fixture::new("turn_skills_lean");
        f.user_skill("song", "haruspex-tools: generate_music", "b");
        f.user_skill(
            "report",
            "haruspex-tools: fs_write_document web_search",
            "b",
        );
        f.user_skill("notes", "", "b");
        assert_eq!(names(&f.turn(true)), ["notes", "report", "song"]);
        save(&f.db, "leanMode", json!(true));
        assert_eq!(names(&f.turn(true)), ["notes"]);
        save(&f.db, "leanFileWrites", json!(true));
        assert_eq!(names(&f.turn(true)), ["notes", "report"]);
    }

    #[test]
    fn a_skill_for_projects_is_offered_only_there() {
        let f = Fixture::new("turn_skills_mode");
        f.user_skill("init", "haruspex-mode: code", "b");
        f.user_skill("notes", "", "b");
        assert_eq!(names(&f.turn(true)), ["init", "notes"]);
        assert_eq!(names(&f.turn(false)), ["notes"]);
        let e = f.turn(false).load("init").unwrap_err();
        assert!(e.ends_with("The skills are: notes"), "{e}");
    }

    #[test]
    fn the_setting_decides_whether_the_model_picks_and_never_what_the_user_ran() {
        let f = Fixture::new("turn_skills_setting");
        f.user_skill("waves", "haruspex-tools: draw_texture", "b");
        std::fs::write(f.user_skills.join("waves/a.js"), "code").unwrap();
        let small = f.turn_on(true, ModelCapabilityTier::SmallLean);
        assert!(!small.has_tool(LOAD_SKILL) && !small.has_tool(READ_SKILL_FILE));
        assert_eq!(small.prompt_section(), None);
        assert_eq!(small.unread_for("draw_texture"), None);

        // Run with `/waves`, its files can be read, and the tool stays when
        // the context budget drops the message.
        user_says(
            &small,
            "<skill_content name=\"waves\">\nb\n</skill_content>\n\ngo",
        );
        assert!(!small.has_tool(LOAD_SKILL) && small.has_tool(READ_SKILL_FILE));
        assert_eq!(small.read_file("waves", "a.js").as_deref(), Ok("code"));
        user_says(&small, "hello");
        assert!(small.has_tool(READ_SKILL_FILE));
        assert!(small.read_file("waves", "a.js").is_err());

        save(&f.db, "skills", json!({ "autonomous": "on" }));
        assert!(f
            .turn_on(true, ModelCapabilityTier::SmallLean)
            .has_tool(LOAD_SKILL));
        save(&f.db, "skills", json!({ "autonomous": "off" }));
        assert!(!f.turn(true).has_tool(LOAD_SKILL));
    }

    #[test]
    fn only_a_loaded_skills_files_are_read() {
        let f = Fixture::new("turn_skills_files");
        for name in ["waves", "secrets"] {
            f.user_skill(name, "", "b");
            std::fs::write(f.user_skills.join(name).join("a.js"), name).unwrap();
        }
        let turn = f.turn(true);
        let e = turn.read_file("waves", "a.js").unwrap_err();
        assert!(e.contains("Load it with load_skill first"), "{e}");
        turn.load("waves").unwrap();
        assert_eq!(turn.read_file("waves", "a.js").as_deref(), Ok("waves"));
        assert!(turn.read_file("secrets", "a.js").is_err());
        assert!(turn
            .read_file("nothing", "a.js")
            .unwrap_err()
            .contains("not in this"));
        assert!(turn.read_file("waves", "../secrets/a.js").is_err());
        assert!(turn
            .read_file("waves", "b.js")
            .unwrap_err()
            .contains("Its files: a.js"));
    }

    #[test]
    fn a_covered_tool_waits_for_its_skill_once() {
        let f = Fixture::new("turn_skills_cover");
        f.user_skill("cut-video", "haruspex-tools: video_cut video_render", "b");
        f.user_skill("my-cut", "haruspex-builds-on: cut-video", "mine");
        let turn = f.turn(true);
        assert_eq!(turn.unread_for("run_command"), None);
        assert_eq!(turn.unread_for("video_cut").as_deref(), Some("cut-video"));
        let covering = turn.unread_covering(&["video_cut", "run_command", "video_render"]);
        assert_eq!(
            covering,
            [(
                "cut-video".to_string(),
                vec!["video_cut".to_string(), "video_render".to_string()]
            )]
        );
        // Loaded as the base of another, it is as read as by itself.
        turn.load("my-cut").unwrap();
        assert_eq!(turn.unread_for("video_cut"), None);

        let turn = f.turn(true);
        turn.held_back_for("cut-video");
        assert_eq!(turn.unread_for("video_render"), None);
    }
}
