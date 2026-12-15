//! Skills on disk as Settings → Skills sees them: where each came from,
//! what it needs, and which of two with one name wins. The desktop app's
//! commands and a server's (`haruspex-server`) both list skills from here.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::discover::{self, Found, Root};

/// Skills compiled into the app: (name, SKILL.md text). None today: the
/// skills Haruspex ships are copied into the user's folder instead
/// (`shipped`), where they can be edited and deleted. This stays for a skill
/// that must never change.
pub const BUILTINS: &[(&str, &str)] = &[];

/// Where a skill came from. Declaration order is precedence order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SkillSource {
    Builtin,
    /// A folder the user added in Settings.
    Extra,
    /// `~/.agents/skills/`, shared with other tools.
    Shared,
    /// `<app data>/skills/`, Haruspex's own.
    User,
    /// The trusted repo's `.agents/skills/` or `.claude/skills/`.
    Project,
}

/// Something a skill needs set up before it can do its work, named in
/// `metadata.haruspex-needs` (`image`, `music`, `video`, `video-gen`,
/// separated by commas or spaces). The frontend hides a skill whose need is off, so a turn never
/// carries one it can't run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SkillNeed {
    /// An image backend (Settings → Image generation).
    Image,
    /// A music backend (Settings → Music generation).
    Music,
    /// The video editing tools (Settings → Video editing).
    Video,
    /// A video model (Settings → Video generation).
    #[serde(rename = "video-gen")]
    VideoGen,
}

/// The needs a skill names, and a warning for each word that isn't one.
pub fn needs_of(
    metadata: &std::collections::BTreeMap<String, String>,
) -> (Vec<SkillNeed>, Vec<String>) {
    let mut needs = Vec::new();
    let mut warnings = Vec::new();
    let Some(raw) = metadata.get("haruspex-needs") else {
        return (needs, warnings);
    };
    for word in raw
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|w| !w.is_empty())
    {
        let need = match word.to_ascii_lowercase().as_str() {
            "image" => SkillNeed::Image,
            "music" => SkillNeed::Music,
            "video" => SkillNeed::Video,
            "video-gen" => SkillNeed::VideoGen,
            _ => {
                warnings.push(format!(
                    "metadata \"haruspex-needs\" names \"{word}\", which is not image, music, \
                     video or video-gen; ignored"
                ));
                continue;
            }
        };
        if !needs.contains(&need) {
            needs.push(need);
        }
    }
    (needs, warnings)
}

/// The skill this one builds on (`metadata.haruspex-builds-on`), whose
/// instructions a turn loads ahead of its own. Not itself.
pub fn builds_on_of(
    name: &str,
    metadata: &std::collections::BTreeMap<String, String>,
) -> Option<String> {
    metadata
        .get("haruspex-builds-on")
        .map(|b| b.trim())
        .filter(|b| !b.is_empty() && *b != name)
        .map(String::from)
}

/// The tools a skill covers (`metadata.haruspex-tools`, names separated by
/// commas or spaces), and a warning for each word that can't be a tool name.
/// The first call to one of them in a conversation loads the skill instead of
/// running, so a model that reaches for the tool directly still gets the
/// skill's instructions.
pub fn tools_of(
    metadata: &std::collections::BTreeMap<String, String>,
) -> (Vec<String>, Vec<String>) {
    let mut tools: Vec<String> = Vec::new();
    let mut warnings = Vec::new();
    let Some(raw) = metadata.get("haruspex-tools") else {
        return (tools, warnings);
    };
    for word in raw
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|w| !w.is_empty())
    {
        let valid = word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            warnings.push(format!(
                "metadata \"haruspex-tools\" names \"{word}\", which is not a tool name; ignored"
            ));
        } else if !tools.iter().any(|t| t == word) {
            tools.push(word.to_string());
        }
    }
    (tools, warnings)
}

/// One skill as Settings and the autocomplete see it.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SkillSummary {
    pub name: String,
    pub description: String,
    pub source: SkillSource,
    /// The skill's folder; None for a built-in.
    pub dir: Option<String>,
    pub license: Option<String>,
    pub compatibility: Option<String>,
    pub allowed_tools: Option<String>,
    /// Problems that leave the skill usable.
    pub warnings: Vec<String>,
    /// Why the skill can't be used. Such a skill is listed, never offered.
    pub error: Option<String>,
    /// A higher-precedence skill has the same name.
    pub shadowed: bool,
    /// Written by Haruspex's model (`metadata.created-by: haruspex`).
    pub created_by_model: bool,
    /// Only for Code mode (`metadata.haruspex-mode: code`), such as `init`.
    pub code_mode_only: bool,
    /// What must be set up for it to run (`metadata.haruspex-needs`).
    pub needs: Vec<SkillNeed>,
    /// Written for guided planning (`metadata.haruspex-job: guided-planning`),
    /// which lists these first in its skill picker.
    pub for_guided_planning: bool,
    /// Tools whose first call loads this skill (`metadata.haruspex-tools`).
    pub tools: Vec<String>,
}

/// A skill's instructions, as loaded into a turn.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SkillDoc {
    pub name: String,
    pub body: String,
    pub dir: Option<String>,
    pub compatibility: Option<String>,
    /// Other files in the skill's folder, `/`-separated and relative to it.
    pub files: Vec<String>,
    /// The file list stopped at its cap.
    pub files_truncated: bool,
    /// What must be set up for it to run (`metadata.haruspex-needs`).
    pub needs: Vec<SkillNeed>,
    /// The skill whose instructions come first (`metadata.haruspex-builds-on`).
    pub builds_on: Option<String>,
}

impl From<&Found> for SkillSummary {
    fn from(f: &Found) -> Self {
        let p = &f.parsed;
        let (needs, need_warnings) = needs_of(&p.metadata);
        let (tools, tool_warnings) = tools_of(&p.metadata);
        SkillSummary {
            name: p.name.clone(),
            description: p.description.clone(),
            source: f.source,
            dir: f.dir.as_ref().map(|d| d.to_string_lossy().into_owned()),
            license: p.license.clone(),
            compatibility: p.compatibility.clone(),
            allowed_tools: p.allowed_tools.clone(),
            warnings: p
                .warnings
                .iter()
                .cloned()
                .chain(need_warnings)
                .chain(tool_warnings)
                .collect(),
            error: p.error.clone(),
            shadowed: f.shadowed,
            created_by_model: p.metadata.get("created-by").map(String::as_str) == Some("haruspex"),
            code_mode_only: p.metadata.get("haruspex-mode").map(String::as_str) == Some("code"),
            for_guided_planning: p.metadata.get("haruspex-job").map(String::as_str)
                == Some("guided-planning"),
            needs,
            tools,
        }
    }
}

/// `~` and `~/…` against the home directory.
pub fn expand_home(path: &str, home: Option<&PathBuf>) -> PathBuf {
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(path),
    }
}

pub fn delete_user_skill(user_dir: &Path, name: &str) -> Result<(), String> {
    let all = discover::discover(
        &[Root {
            source: SkillSource::User,
            dir: user_dir.to_path_buf(),
        }],
        &[],
    );
    let skill = all
        .iter()
        .find(|f| f.parsed.name == name)
        .ok_or_else(|| format!("no skill named \"{name}\" in the Haruspex skills folder"))?;
    let dir = skill
        .dir
        .as_ref()
        .ok_or("built-in skills can't be deleted")?;
    // A linked-in skill: remove the link, never what it points at.
    if fs::symlink_metadata(dir)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_symlink()
    {
        return fs::remove_file(dir).map_err(|e| e.to_string());
    }
    fs::remove_dir_all(dir).map_err(|e| e.to_string())
}

/// The folders to search, lowest precedence first: `extra_dirs` (with `~`
/// against `home`), `~/.agents/skills`, the user's own folder `user`, and a
/// trusted project's `.agents/skills` and `.claude/skills`.
pub fn roots_in(
    home: Option<&PathBuf>,
    user: Option<PathBuf>,
    extra_dirs: &[String],
    project_root: Option<&str>,
) -> Vec<Root> {
    let mut roots: Vec<Root> = extra_dirs
        .iter()
        .filter(|d| !d.trim().is_empty())
        .map(|d| Root {
            source: SkillSource::Extra,
            dir: expand_home(d.trim(), home),
        })
        .collect();
    if let Some(home) = home {
        roots.push(Root {
            source: SkillSource::Shared,
            dir: home.join(".agents").join("skills"),
        });
    }
    if let Some(dir) = user {
        roots.push(Root {
            source: SkillSource::User,
            dir,
        });
    }
    if let Some(project) = project_root.filter(|p| !p.trim().is_empty()) {
        let project = PathBuf::from(project);
        for sub in [".agents", ".claude"] {
            roots.push(Root {
                source: SkillSource::Project,
                dir: project.join(sub).join("skills"),
            });
        }
    }
    roots
}

/// Every skill under `roots`, including unusable and shadowed ones, sorted
/// by name.
pub fn list(roots: &[Root]) -> Vec<SkillSummary> {
    discover::discover(roots, BUILTINS)
        .iter()
        .map(SkillSummary::from)
        .collect()
}

/// The instructions of the skill `name` means under `roots`, read fresh.
pub fn read(roots: &[Root], name: &str) -> Result<SkillDoc, String> {
    let all = discover::discover(roots, BUILTINS);
    let skill = discover::find(&all, name).ok_or_else(|| format!("no skill named \"{name}\""))?;
    let (files, files_truncated) = skill
        .dir
        .as_deref()
        .map(discover::list_files)
        .unwrap_or_default();
    Ok(SkillDoc {
        name: skill.parsed.name.clone(),
        body: skill.parsed.body.clone(),
        dir: skill.dir.as_ref().map(|d| d.to_string_lossy().into_owned()),
        compatibility: skill.parsed.compatibility.clone(),
        files,
        files_truncated,
        needs: needs_of(&skill.parsed.metadata).0,
        builds_on: builds_on_of(&skill.parsed.name, &skill.parsed.metadata),
    })
}

/// Arguments for `skills_list`: the folders the window wants searched.
#[derive(Clone, Debug, Default, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct SkillsListArgs {
    #[serde(default)]
    pub extra_dirs: Vec<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub project_root: Option<String>,
}

/// Arguments for `skill_read`.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct SkillReadArgs {
    pub name: String,
    #[serde(default)]
    pub extra_dirs: Vec<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub project_root: Option<String>,
}

/// Arguments for `skill_delete_user`.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct SkillNameArgs {
    pub name: String,
}

/// Arguments for `skill_restore_shipped`: one skill, or every deleted one.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct SkillRestoreArgs {
    #[serde(default)]
    #[ts(optional = nullable)]
    pub name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::super::{parse, shipped};
    use super::*;
    use crate::test_util::temp_dir;

    #[test]
    fn init_ships_on_disk_and_only_for_code_mode() {
        let base = temp_dir("shipped_init");
        let record = base.join("shipped-skills.json");
        let user = base.join("skills");
        fs::create_dir_all(&user).unwrap();
        assert!(shipped::seed(&user, &record, shipped::SHIPPED).is_empty());
        let roots = [Root {
            source: SkillSource::User,
            dir: user,
        }];
        let all = discover::discover(&roots, BUILTINS);
        let init = SkillSummary::from(discover::find(&all, "init").expect("init"));
        assert_eq!(init.source, SkillSource::User);
        assert!(init.code_mode_only);
        assert!(!init.for_guided_planning);
        let plan = SkillSummary::from(discover::find(&all, "plan-2d-game").unwrap());
        assert!(!plan.code_mode_only);
        assert!(plan.for_guided_planning);
        assert!(plan.needs.is_empty());
        let fix = SkillSummary::from(discover::find(&all, "fix-picture").unwrap());
        assert_eq!(fix.needs, vec![SkillNeed::Image]);
        assert!(fix.warnings.is_empty(), "{:?}", fix.warnings);
        assert!(!fix.code_mode_only);
    }

    #[test]
    fn reads_the_skill_one_builds_on_but_not_itself() {
        let meta = |v: &str| {
            std::collections::BTreeMap::from([("haruspex-builds-on".to_string(), v.to_string())])
        };
        assert_eq!(builds_on_of("mine", &Default::default()), None);
        assert_eq!(
            builds_on_of("mine", &meta(" cut-video ")).as_deref(),
            Some("cut-video")
        );
        assert_eq!(builds_on_of("mine", &meta("mine")), None);
        assert_eq!(builds_on_of("mine", &meta("  ")), None);
    }

    #[test]
    fn reads_needs_and_warns_on_unknown_ones() {
        let meta = |v: &str| {
            std::collections::BTreeMap::from([("haruspex-needs".to_string(), v.to_string())])
        };
        assert_eq!(needs_of(&Default::default()), (vec![], vec![]));
        let (needs, warnings) = needs_of(&meta("image, Music video image video-gen"));
        assert_eq!(
            needs,
            vec![
                SkillNeed::Image,
                SkillNeed::Music,
                SkillNeed::Video,
                SkillNeed::VideoGen
            ]
        );
        assert!(warnings.is_empty());
        let (needs, warnings) = needs_of(&meta("image,lasers"));
        assert_eq!(needs, vec![SkillNeed::Image]);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("\"lasers\""), "{warnings:?}");
    }

    #[test]
    fn reads_the_tools_a_skill_covers() {
        let meta = |v: &str| {
            std::collections::BTreeMap::from([("haruspex-tools".to_string(), v.to_string())])
        };
        assert_eq!(tools_of(&Default::default()), (vec![], vec![]));
        let (tools, warnings) = tools_of(&meta("edit_image, upscale_image edit_image"));
        assert_eq!(tools, vec!["edit_image", "upscale_image"]);
        assert!(warnings.is_empty());
        let (tools, warnings) = tools_of(&meta("edit_image a/b"));
        assert_eq!(tools, vec!["edit_image"]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn expands_home() {
        let home = PathBuf::from("/home/u");
        assert_eq!(expand_home("~", Some(&home)), home);
        assert_eq!(
            expand_home("~/.claude/skills", Some(&home)),
            home.join(".claude/skills")
        );
        assert_eq!(
            expand_home("~other/x", Some(&home)),
            PathBuf::from("~other/x")
        );
        assert_eq!(expand_home("/abs", Some(&home)), PathBuf::from("/abs"));
        assert_eq!(expand_home("~/x", None), PathBuf::from("~/x"));
    }

    #[test]
    fn precedence_follows_declaration_order() {
        use SkillSource::*;
        assert!(Builtin < Extra && Extra < Shared && Shared < User && User < Project);
    }

    #[test]
    fn summary_flags_model_written_skills() {
        let mut parsed = parse::parse_skill(
            "---\nname: x\ndescription: d\nmetadata:\n  created-by: haruspex\n---\n",
            "x",
        );
        parsed.body.clear();
        let found = Found {
            source: SkillSource::User,
            dir: None,
            parsed,
            shadowed: false,
        };
        assert!(SkillSummary::from(&found).created_by_model);
    }

    fn write_skill(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        let name = dir.file_name().unwrap().to_string_lossy();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: d\n---\n"),
        )
        .unwrap();
    }

    #[test]
    fn deletes_only_from_the_user_folder() {
        let base = temp_dir("delete");
        let user = base.join("user");
        write_skill(&user.join("mine"));
        delete_user_skill(&user, "mine").unwrap();
        assert!(!user.join("mine").exists());
        assert!(delete_user_skill(&user, "mine")
            .unwrap_err()
            .contains("no skill"));
    }

    #[cfg(unix)]
    #[test]
    fn deleting_a_linked_skill_removes_only_the_link() {
        let base = temp_dir("delete_link");
        let (user, elsewhere) = (base.join("user"), base.join("elsewhere/linked"));
        write_skill(&elsewhere);
        fs::create_dir_all(&user).unwrap();
        std::os::unix::fs::symlink(&elsewhere, user.join("linked")).unwrap();
        delete_user_skill(&user, "linked").unwrap();
        assert!(!user.join("linked").exists());
        assert!(elsewhere.join("SKILL.md").exists());
    }
}
