//! A planning skill in a guided planning run:
//! one skill the user picked in the editor, whose `## Questions` the overview
//! interview covers and whose `## Plan requirements` the outline and the
//! verifier hold the plan to.
//!
//! Read once when the run starts and kept for the whole run, so editing the
//! skill mid-run changes nothing a later stage sees.

use std::path::Path;

use crate::db::InstanceDb;
use crate::tools::turn_skills::{project_root_for_picked_skill, skill_roots, switched_on};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanningSkill {
    pub name: String,
    pub body: String,
}

/// The skill `name`, as a turn in `workdir` sees the skills: a trusted
/// project's first. Errs with a message fit for the run's error.
pub fn load(
    user_skills: &Path,
    workdir: &Path,
    db: &InstanceDb,
    user: &crate::db::UserDb,
    name: &str,
) -> Result<PlanningSkill, String> {
    let fail = |why: String| {
        format!(
            "Couldn't read the planning skill \"{name}\": {why}. Pick another in the job editor, or none."
        )
    };
    let project = project_root_for_picked_skill(Some(db), Some(user), workdir);
    let roots = skill_roots(Some(user_skills), project.as_deref(), Some(db), Some(user));
    let found = switched_on(&roots, Some(db), Some(user))
        .into_iter()
        .find(|f| f.parsed.name == name)
        .ok_or_else(|| fail(format!("no skill named \"{name}\"")))?;
    Ok(PlanningSkill {
        name: found.parsed.name,
        body: found.parsed.body,
    })
}

fn is_heading(line: &str) -> bool {
    line.strip_prefix("##")
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

/// The skill's `## Plan requirements` section, without its heading, or
/// `None` when it has none. Runs to the next `## ` heading or the end.
pub fn plan_requirements(body: &str) -> Option<String> {
    let mut lines = body.lines();
    lines.by_ref().find(|l| {
        let l = l.trim();
        is_heading(l) && l[2..].trim().eq_ignore_ascii_case("plan requirements")
    })?;
    let section = lines
        .take_while(|l| !is_heading(l))
        .collect::<Vec<_>>()
        .join("\n");
    let section = section.trim();
    (!section.is_empty()).then(|| section.to_string())
}

/// For the overview interview: the whole skill, and how to use it.
pub fn interview_section(skill: &PlanningSkill) -> String {
    [
        String::new(),
        format!(
            "PLANNING SKILL \"{}\" (chosen by the user for this kind of project):",
            skill.name
        ),
        "In step 2, ALSO settle every topic under its Questions that the project".into(),
        "description does not already answer, on top of the topics listed there.".into(),
        "Offer the skill's usual options, recommended first, adapted to choices".into(),
        "already made. Skip a topic that clearly does not apply. Under ## Decisions,".into(),
        "list a topic the description already answered as \"(from the description)\".".into(),
        "\"Proceed\" from the user still ends the interview at once.".into(),
        "Its Plan requirements apply to the plan written in stage 2; the overview".into(),
        "must not contradict them unless the user chose otherwise.".into(),
        String::new(),
        format!("<skill_content name=\"{}\">", skill.name),
        skill.body.trim().to_string(),
        "</skill_content>".into(),
    ]
    .join("\n")
}

/// For the outline turns: the requirements every phase list must meet.
pub fn outline_requirements_section(skill: &PlanningSkill) -> String {
    let Some(req) = plan_requirements(&skill.body) else {
        return String::new();
    };
    [
        String::new(),
        format!(
            "PLAN REQUIREMENTS (from the \"{}\" planning skill the user chose):",
            skill.name
        ),
        "The phases must meet every one of these, in the phase the requirement".into(),
        "names, unless the overview's ## Decisions records the user choosing".into(),
        "otherwise. Say in a phase summary which requirement it meets when that is".into(),
        "not obvious.".into(),
        req,
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::parse::parse_skill;
    use crate::tools::turn_skills::tests::Fixture;
    use serde_json::json;

    const SKILL: &str = "---\nname: web-game\ndescription: x\n---\n\n# Web game\n\n## Questions\n\n- Engine?\n\n## Plan requirements\n\n- Phase 1 sets up tests.\n- Keep it under 60 fps.\n\n## Notes\n\nNone.\n";

    #[test]
    fn a_projects_skill_counts_while_it_is_the_repository_the_user_trusted() {
        let f = Fixture::new("planning_skill_trust");
        f.repo_skill("web-game");
        f.set_origin("https://example.com/r.git");
        let origin = "https://example.com/r.git";
        f.answer(json!({ "trusted": true, "origin": origin, "skills": ["web-game"] }));
        let user = f.db.user();
        let read = || load(&f.user_skills, &f.repo, &f.db, &user, "web-game");
        assert_eq!(read().unwrap().body.trim(), "The repo's.");
        // The user picked this one: another the repository gained is not read.
        f.repo_skill("pulled");
        assert!(read().is_ok());
        f.set_origin("https://example.com/other.git");
        assert!(read().unwrap_err().contains("no skill named"));
    }

    #[test]
    fn the_requirements_run_to_the_next_heading() {
        let body = parse_skill(SKILL, "web-game").body;
        assert!(body.starts_with("# Web game"), "{body}");
        assert_eq!(
            plan_requirements(&body).as_deref(),
            Some("- Phase 1 sets up tests.\n- Keep it under 60 fps.")
        );
        assert_eq!(plan_requirements("## Questions\n- x"), None);
        assert_eq!(plan_requirements("## Plan requirements\n\n## Next"), None);
    }

    #[test]
    fn the_sections_carry_the_skill() {
        let skill = PlanningSkill {
            name: "web-game".into(),
            body: parse_skill(SKILL, "web-game").body,
        };
        let interview = interview_section(&skill);
        assert!(interview.contains("PLANNING SKILL \"web-game\""));
        assert!(interview.contains("<skill_content name=\"web-game\">\n# Web game"));
        let outline = outline_requirements_section(&skill);
        assert!(outline.ends_with("- Keep it under 60 fps."), "{outline}");
        let none = PlanningSkill {
            name: "n".into(),
            body: "# N".into(),
        };
        assert_eq!(outline_requirements_section(&none), "");
    }
}
