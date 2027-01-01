//! A loaded skill as the model reads it.
//!
//! Every loaded skill is wrapped in `<skill_content name="…">`, the tag the
//! agentskills.io client guide suggests: the model can tell a skill's
//! instructions from other text, the context budget can leave them alone,
//! and a turn can see which skills its conversation holds. The window writes
//! the same block for `/name` (`src/lib/skills/content.ts`); the two must
//! change together.

use serde_json::Value;

use super::catalog::{self, SkillDoc, SkillNeed};
use super::discover::Root;

const OPEN: &str = "<skill_content name=\"";
const BASE_OPEN: &str = "<base_skill name=\"";

/// What a list of image models is told to do with it, after its lines.
const MODELS_NOTE: &str =
    "These are the image models in Settings → Image generation, in the order the tools use them; \
     the user can add another there. Pass `model` only when the user names one.";

/// Whether a message of `role` carries a loaded skill. A tool's result is
/// one only when it begins as one: a page or a file that quotes the tag
/// isn't a skill.
pub fn holds_skill(role: &str, text: &str) -> bool {
    if role == "tool" {
        text.starts_with(OPEN)
    } else {
        text.contains(OPEN)
    }
}

/// The skills loaded in `text`, and the skills those build on.
pub fn names_in(text: &str) -> (Vec<String>, Vec<String>) {
    (names_after(text, OPEN), names_after(text, BASE_OPEN))
}

fn names_after(text: &str, open: &str) -> Vec<String> {
    text.match_indices(open)
        .filter_map(|(at, _)| {
            let rest = &text[at + open.len()..];
            let end = rest.find('"')?;
            (end > 0 && rest[end..].starts_with("\">")).then(|| rest[..end].to_string())
        })
        .collect()
}

/// The skill `name` under `roots`, read fresh, with the instructions of the
/// skill it builds on ahead of its own, in one block. One level: the model
/// can't save a skill whose base builds on another.
pub fn read_with_base(roots: &[Root], name: &str) -> Result<SkillDoc, String> {
    let mut doc = catalog::read(roots, name)?;
    let Some(base_name) = doc.builds_on.clone() else {
        return Ok(doc);
    };
    let Ok(base) = catalog::read(roots, &base_name) else {
        doc.body = format!(
            "{}\n\nThis skill builds on the \"{base_name}\" skill, which is not installed. Follow \
             the steps above as far as they go, and tell the user it is missing.",
            doc.body.trim_end()
        );
        return Ok(doc);
    };
    doc.body = [
        format!(
            "This skill builds on the \"{}\" skill. Follow its steps, with this skill's changes, \
             which come after them and win where the two differ.",
            base.name
        ),
        format!(
            "{BASE_OPEN}{}\">\n{}\n</base_skill>",
            base.name,
            base.body.trim()
        ),
        format!("Changes for \"{}\":", doc.name),
        doc.body.trim().to_string(),
    ]
    .join("\n\n");
    let own = std::mem::take(&mut doc.needs);
    doc.needs = base.needs;
    for need in own {
        if !doc.needs.contains(&need) {
            doc.needs.push(need);
        }
    }
    Ok(doc)
}

/// `doc` as the model receives it, with `notes` (what is set up now) after
/// its instructions.
pub fn render(doc: &SkillDoc, notes: &[String]) -> String {
    let mut lines = vec![
        format!("{OPEN}{}\">", doc.name),
        doc.body.trim().to_string(),
    ];
    if !notes.is_empty() {
        lines.extend([String::new(), "Set up now:".into()]);
        lines.extend(notes.iter().map(|note| format!("- {note}")));
    }
    if let Some(dir) = &doc.dir {
        lines.extend([
            String::new(),
            format!("Skill directory: {dir}"),
            "Paths in this skill are relative to that directory. Read its files with \
             read_skill_file, or put them into the project with copy_skill_files."
                .into(),
        ]);
    }
    if let Some(compatibility) = &doc.compatibility {
        lines.push(format!("Requirements: {compatibility}"));
    }
    if !doc.files.is_empty() {
        lines.push("<skill_resources>".into());
        lines.extend(doc.files.iter().map(|f| format!("  <file>{f}</file>")));
        if doc.files_truncated {
            lines.push("  (more files not listed)".into());
        }
        lines.push("</skill_resources>".into());
    }
    lines.push("</skill_content>".into());
    lines.join("\n")
}

/// What the image models and upscalers that are on can do, for a skill that
/// needs one (`models` and `upscalers` as Settings saves them). Empty for any
/// other skill.
pub fn image_notes(needs: &[SkillNeed], models: &[Value], upscalers: &[Value]) -> Vec<String> {
    if !needs.contains(&SkillNeed::Image) {
        return Vec::new();
    }
    let mut notes: Vec<String> = models.iter().map(model_line).collect();
    let upscalers: Vec<String> = upscalers
        .iter()
        .map(|u| match u["caps"]["scale"].as_f64() {
            Some(scale) => format!("{} (×{scale})", entry_name(u)),
            None => entry_name(u).to_string(),
        })
        .collect();
    if !upscalers.is_empty() {
        notes.push(format!(
            "Upscalers, which upscale_image tries first: {}.",
            upscalers.join(", ")
        ));
    }
    if models.len() > 1 {
        notes.push(MODELS_NOTE.into());
    }
    notes
}

fn entry_name(entry: &Value) -> &str {
    entry["name"].as_str().unwrap_or("unnamed")
}

/// One image model in a few words: "klein: draws, edits up to 4 pictures,
/// upscales." Mirrors `entryLine` in `src/lib/image/capabilityLine.ts`.
fn model_line(entry: &Value) -> String {
    let name = entry_name(entry);
    let caps = &entry["caps"];
    if !caps.is_object() {
        return format!("{name}: draws; not probed yet, so what else it can do is unknown.");
    }
    let has = |key: &str| caps[key].as_bool() == Some(true);
    let mut can = vec!["draws".to_string()];
    if has("edit") {
        can.push(match caps["maxEditImages"].as_u64().unwrap_or(1) {
            0 | 1 => "edits one picture".into(),
            most => format!("edits up to {most} pictures"),
        });
    }
    // A toolchest server's upscalers are entries of their own.
    if has("upscale") && entry["backend"].as_str() != Some("llama-toolchest") {
        can.push("upscales".into());
    }
    for (key, said) in [
        ("inpaint", "extends pictures"),
        ("transparency", "transparent backgrounds"),
        ("seamlessTiling", "tiling textures"),
    ] {
        if has(key) {
            can.push(said.into());
        }
    }
    format!("{name}: {}.", can.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::SkillSource;
    use crate::test_util::{temp_dir, TestDir};
    use serde_json::json;

    fn skills(name: &str, skills: &[(&str, &str, &str)]) -> (TestDir, Vec<Root>) {
        let base = temp_dir(name);
        for (folder, metadata, body) in skills {
            let dir = base.join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!(
                    "---\nname: {folder}\ndescription: d\nmetadata:\n  x: y\n{metadata}---\n{body}\n"
                ),
            )
            .unwrap();
        }
        let roots = vec![Root {
            source: SkillSource::User,
            dir: base.to_path_buf(),
        }];
        (base, roots)
    }

    #[test]
    fn a_skill_is_wrapped_and_names_its_folder_and_files() {
        let (base, roots) = skills("content_plain", &[("waves", "", "Steps.")]);
        std::fs::write(base.join("waves/a.js"), "x").unwrap();
        let doc = read_with_base(&roots, "waves").unwrap();
        let text = render(&doc, &["klein: draws.".into()]);
        let dir = base.join("waves");
        assert_eq!(
            text,
            format!(
                "<skill_content name=\"waves\">\nSteps.\n\nSet up now:\n- klein: draws.\n\n\
                 Skill directory: {}\nPaths in this skill are relative to that directory. Read its \
                 files with read_skill_file, or put them into the project with \
                 copy_skill_files.\n<skill_resources>\n  <file>a.js</file>\n</skill_resources>\n\
                 </skill_content>",
                dir.display()
            )
        );
        assert_eq!(names_in(&text), (vec!["waves".to_string()], vec![]));
    }

    #[test]
    fn a_skills_base_comes_first_with_its_needs() {
        let (_base, roots) = skills(
            "content_base",
            &[
                ("cut-video", "  haruspex-needs: video\n", "Base steps."),
                (
                    "my-episode",
                    "  haruspex-needs: image\n  haruspex-builds-on: cut-video\n",
                    "My changes.",
                ),
                ("orphan", "  haruspex-builds-on: gone\n", "Own steps."),
            ],
        );
        let doc = read_with_base(&roots, "my-episode").unwrap();
        assert_eq!(doc.needs, [SkillNeed::Video, SkillNeed::Image]);
        let text = render(&doc, &[]);
        let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what}: {text}"));
        assert!(
            at("<base_skill name=\"cut-video\">\nBase steps.\n</base_skill>") < at("My changes.")
        );
        assert_eq!(
            names_in(&text),
            (
                vec!["my-episode".to_string()],
                vec!["cut-video".to_string()]
            )
        );

        let orphan = read_with_base(&roots, "orphan").unwrap();
        assert!(orphan
            .body
            .starts_with("Own steps.\n\nThis skill builds on the \"gone\" skill"));
    }

    #[test]
    fn only_a_result_that_begins_as_a_skill_is_one() {
        let skill = "<skill_content name=\"waves\">\nSteps.\n</skill_content>";
        assert!(holds_skill("tool", skill));
        assert!(!holds_skill("tool", &format!("A page that quotes {skill}")));
        // A terminal note can come before what the user ran.
        assert!(holds_skill("user", &format!("[terminal]\n\n{skill}")));
        assert!(names_in("<skill_content name=\"\">").0.is_empty());
        assert!(names_in("<skill_content name=\"half").0.is_empty());
    }

    #[test]
    fn an_image_skill_is_told_what_the_models_can_do() {
        let models = [
            json!({ "name": "klein", "backend": "comfyui", "caps": {
                "edit": true, "maxEditImages": 4, "upscale": true, "inpaint": true,
                "transparency": false, "seamlessTiling": false } }),
            json!({ "name": "tc", "backend": "llama-toolchest", "caps": {
                "edit": true, "upscale": true, "transparency": true, "seamlessTiling": true } }),
            json!({ "name": "new" }),
        ];
        let upscalers = [
            json!({ "name": "4x", "caps": { "scale": 4 } }),
            json!({ "name": "u" }),
        ];
        let notes = image_notes(&[SkillNeed::Image], &models, &upscalers);
        assert_eq!(
            notes[..4],
            [
                "klein: draws, edits up to 4 pictures, upscales, extends pictures.",
                "tc: draws, edits one picture, transparent backgrounds, tiling textures.",
                "new: draws; not probed yet, so what else it can do is unknown.",
                "Upscalers, which upscale_image tries first: 4x (×4), u."
            ]
        );
        assert!(notes[4].starts_with("These are the image models"));
        // One model leaves nothing to choose.
        assert_eq!(image_notes(&[SkillNeed::Image], &models[..1], &[]).len(), 1);
        assert!(image_notes(&[SkillNeed::Music], &models, &upscalers).is_empty());
    }
}
