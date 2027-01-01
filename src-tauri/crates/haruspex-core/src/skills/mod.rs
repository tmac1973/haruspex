//! Agent Skills (agentskills.io): folders holding a `SKILL.md` whose YAML
//! frontmatter names and describes the skill, and whose body tells the model
//! how to do something.
//!
//! One reader for every user of them: Settings → Skills and the `/` menu
//! (`catalog`), a turn (`tools::turn_skills`), and the model writing one
//! (`write`) or a project's `AGENTS.md` (`agents_md`). Nothing here knows the
//! settings: whoever asks says which folders to search, and a trusted
//! project's only when the user trusts it. What they trusted is known by its
//! `origin` and its skills' names (`catalog::project_skill_names`).

pub mod agents_md;
pub mod catalog;
pub mod content;
pub mod discover;
pub mod links;
pub mod origin;
pub mod parse;
pub mod write;

pub use catalog::{SkillDoc, SkillNeed, SkillSource, SkillSummary};
