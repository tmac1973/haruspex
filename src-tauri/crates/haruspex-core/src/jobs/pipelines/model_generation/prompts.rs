//! Prompts for the 3D models job, and the module rules every creation
//! prompt carries.

use crate::jobs::specs::assets::js_number_string;

use super::route::ModelsFrom;
use super::spec::{clip_flags, ModelClip, ModelEntry, ModelSpec, MAX_ENTRIES, RIG_PARTS_LINES};
use super::tools::SUBMIT_MODEL_SPEC_TOOL;
use super::write::json_string;

/// The code-drawn texture tool the creation model may be offered.
pub const DRAW_TEXTURE_TOOL: &str = "draw_texture";

// The module rules: shared with the 3D delegate (`code::delegate_3d`).
pub use crate::model_rules::{build_module_rules, ANIM_MODULE_RULES, CLIP_MOTION_RULES, RIG_RULE};

// ---------------------------------------------------------------------------
// The spec stage.
// ---------------------------------------------------------------------------

/// How the spec stage is told which models are made from pictures, after the
/// rules for one made in code. Nothing when none are.
fn picture_lines(from: ModelsFrom) -> Vec<String> {
    let which: &[&str] = match from {
        ModelsFrom::Code => return Vec::new(),
        ModelsFrom::Characters => &[
            "   - body: \"humanoid\" for each character with a head, two arms and two legs",
            "     that stands upright. Those are made from a picture, in one piece, and get",
            "     a skeleton of their own: give them clips and no parts. Every other model",
            "     is built in code.",
        ],
        ModelsFrom::All => &[
            "   - made_from: \"picture\" for most models: a picture is drawn and turned into",
            "     a model in one piece, with no parts. \"code\" for flat, simple shapes that",
            "     must fit together exactly (a wall, a floor tile), and for an animal or a",
            "     machine that moves.",
            "   - body: \"humanoid\" for each character with a head, two arms and two legs",
            "     that stands upright. It gets a skeleton of its own: give it clips and no",
            "     parts.",
        ],
    };
    let held: &[&str] = &[
        "   - A character's hands are empty. A weapon, a tool or a shield is an entry of",
        "     its own, with held_by: who holds it and in which hand. Its height_m is its",
        "     length, standing on end. Say nothing about it in the character's",
        "     description, not even that the hands are free for it.",
    ];
    which.iter().chain(held).map(|l| l.to_string()).collect()
}

/// The spec stage's system prompt: list the models from the user's
/// description (`modelSpecPrompt`). `textures` is the job's Allow textures,
/// and `from` what it makes from pictures.
pub fn model_spec_prompt(
    description: &str,
    spec_path: &str,
    textures: bool,
    from: ModelsFrom,
) -> String {
    let made = match from {
        ModelsFrom::Code => "built in code",
        ModelsFrom::Characters | ModelsFrom::All => "made",
    };
    let mut lines: Vec<String> = vec![
        format!("You are listing the 3D models a project needs, so they can be {made}."),
        String::new(),
        format!("What the user asked for: {description}"),
        String::new(),
        "Process:".into(),
        "1. Look at the working directory first. If there is content on disk (a plan,".into(),
        "   data files, source that loads models), read it and let it decide the list.".into(),
        "2. Decide one shared style line: polygon level, proportions and palette,".into(),
        "   e.g. \"low-poly, warm earthy palette, chunky proportions\". No subject.".into(),
        format!("3. List one entry per distinct model, at most {MAX_ENTRIES}. Each entry:"),
        "   - title: what it is, two or three words.".into(),
        "   - description: its shape, main parts and colours, in one or two sentences.".into(),
        "     Keep every material the user named (\"real bark\", \"rusty hoops\").".into(),
        "   - height_m: its overall height in metres, so the set shares one scale".into(),
        "     (a door is about 2, a person 1.8, a crate 0.6).".into(),
        "   - parts and clips only for a model that moves. parts are the pivot names".into(),
    ];
    lines.extend(RIG_PARTS_LINES.iter().map(|l| l.to_string()));
    lines.extend([
        "   - clips: name, seconds (0.2 to 10), loop, and action (what happens). Set".into(),
        "     airborne: true on a clip that leaves the floor on purpose, unless its".into(),
        "     name already says so (Fly, Hover, Jump, Run).".into(),
        "   - A static prop (crate, tree, rock) has no parts and no clips.".into(),
    ]);
    lines.extend(picture_lines(from));
    if textures {
        lines.extend([
            "4. The models can have drawn textures. For each surface that shows a material,".into(),
            "   name it in the description. Never call the style flat or plain in colour,".into(),
            "   unless the user asked for that.".into(),
        ]);
    }
    lines.extend([
        String::new(),
        format!("The runner writes the result to {spec_path}, gives each entry its id and"),
        format!("folder, and checks it. Call `{SUBMIT_MODEL_SPEC_TOOL}` once, at the end."),
    ]);
    lines.join("\n")
}

/// The spec stage's first user message.
pub fn model_spec_user_message() -> String {
    format!("List the 3D models this project needs, then call {SUBMIT_MODEL_SPEC_TOOL}.")
}

/// The retry message: the problems the last submission had
/// (`modelSpecRetryPrompt`).
pub fn model_spec_retry_prompt(problems: &[String]) -> String {
    let mut lines: Vec<String> = vec!["That spec has problems:".into(), String::new()];
    lines.extend(problems.iter().map(|p| format!("- {p}")));
    lines.extend([
        String::new(),
        format!(
            "Call `{SUBMIT_MODEL_SPEC_TOOL}` again with the whole list corrected. Do not explain;"
        ),
        "submit.".into(),
    ]);
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// The creation stage.
// ---------------------------------------------------------------------------

/// What the creation model may colour with: the job's Allow textures and
/// Noise colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColourOptions {
    pub textures: bool,
    pub noise_colour: bool,
}

/// How to colour a model, in the creation prompt.
fn colour_rule(colour: ColourOptions) -> String {
    let base = if colour.noise_colour {
        "Colour with materials and vertex colours, kit.createNoise for variation."
    } else {
        "Colour each part with a plain material colour: no noise or speckle in colours."
    };
    if !colour.textures {
        return format!("{base} No textures.");
    }
    [
        base.to_string(),
        "A material the description names (bark, planks, brick, rust) is a texture, not a plain"
            .into(),
        "colour, whatever the style line says.".into(),
        format!("For each surface like that, call `{DRAW_TEXTURE_TOOL}` with path"),
        "`<folder>textures/<name>.png`, <folder> being the model's folder, then use".into(),
        "`kit.texture('textures/<name>.png')` in the module (a string literal). Start it from"
            .into(),
        "one of the tool's presets, with `changes` for the colours this model needs. Pass".into(),
        "`style: \"smooth\"`, and where the surface isn't flat `maps: [\"normal\", \"roughness\"]`"
            .into(),
        "(`metalness` too for metal): its result gives the lines that load them.".into(),
    ]
    .join("\n")
}

/// The creation stage's system prompt, the same for every entry and every
/// round (`createSystemPrompt`): what a build module is, the units, the rig
/// rule and the check loop. The entry itself goes in the user message.
pub fn create_system_prompt(spec: &ModelSpec, colour: ColourOptions) -> String {
    let mut lines: Vec<String> = vec![
        "You build one 3D model in code: a Three.js build module, checked with `check_3d`.".into(),
        String::new(),
        "The build module:".into(),
    ];
    lines.extend(build_module_rules(colour.textures));
    lines.push("- No clips: build returns the object only. Another stage animates it.".into());
    if !spec.style.is_empty() {
        lines.push(String::new());
        lines.push(format!("Style for every model in this set: {}", spec.style));
    }
    lines.extend([
        String::new(),
        format!("Rig: {RIG_RULE}"),
        String::new(),
        colour_rule(colour),
        String::new(),
        "Process:".into(),
        "1. Write the module with `fs_write_text`.".into(),
        "2. Call `check_3d` with `path` = the .js and `out` = the .glb.".into(),
        "3. Fix everything it reports and check again. Look at the render sheet: the".into(),
        "   shape, proportions and colours must match the description.".into(),
        "4. Stop when the check is clean and the model looks right. Write files only in".into(),
        "   the model's folder.".into(),
    ]);
    lines.join("\n")
}

/// The first message for one entry: what to build and where
/// (`createEntryPrompt`). A review note makes it a rebuild.
pub fn create_entry_prompt(entry: &ModelEntry, note: Option<&str>) -> String {
    let f = entry.files();
    let height = js_number_string(entry.height_m);
    let note = note.filter(|n| !n.is_empty());
    let mut lines: Vec<String> = Vec::new();
    if let Some(n) = note {
        lines.push(format!(
            "The user reviewed this model and asked for a change: {n}"
        ));
        lines.push(String::new());
    }
    lines.extend([
        format!("Build: {}", entry.title),
        String::new(),
        entry.description.clone(),
        String::new(),
        format!("Folder: {}", entry.dir),
        format!("Height: {height} m."),
        if entry.parts.is_empty() {
            "Parts: none; a static model.".to_string()
        } else {
            format!(
                "Parts (pivots, named exactly so): {}.",
                entry.parts.join(", ")
            )
        },
        String::new(),
        format!(
            "Write {}, then check it with check_3d (path {}, out {}, spec_height {height}).",
            f.build, f.build, f.glb
        ),
    ]);
    if note.is_some() {
        lines.push(String::new());
        lines.push(format!(
            "{} may already exist: read it, then change what the note asks.",
            f.build
        ));
    }
    lines.join("\n")
}

/// The next round's message: what the last check found, for a fresh turn
/// (`createRepairPrompt`).
pub fn create_repair_prompt(entry: &ModelEntry, problems: &[String]) -> String {
    let f = entry.files();
    let mut lines: Vec<String> = vec![
        format!(
            "{} ({}) is not done yet. The last check found:",
            entry.title, f.build
        ),
        String::new(),
    ];
    lines.extend(problems.iter().map(|p| format!("- {p}")));
    let parts = if entry.parts.is_empty() {
        String::new()
    } else {
        format!(" Parts: {}.", entry.parts.join(", "))
    };
    lines.extend([
        String::new(),
        format!("Height: {} m.{parts}", js_number_string(entry.height_m)),
        String::new(),
        format!(
            "Read {}. Fix {}.js and check it again (path {}, out {}).",
            f.build, entry.id, f.build, f.glb
        ),
    ]);
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// The animation stage.
// ---------------------------------------------------------------------------

/// The animation stage's system prompt (`animateSystemPrompt`): what an
/// animation module is, which nodes it may move, and that the build module
/// is not its to change.
pub fn animate_system_prompt() -> String {
    let mut lines: Vec<String> = vec![
        "You animate one 3D model that is already built, with a Three.js animation module".into(),
        "checked by `check_3d`.".into(),
        String::new(),
        "The animation module:".into(),
    ];
    lines.extend(ANIM_MODULE_RULES.iter().map(|l| l.to_string()));
    lines.push("- One clip per name in the list, with that name and length in seconds.".into());
    lines.extend(CLIP_MOTION_RULES.iter().map(|l| l.to_string()));
    lines.extend([
        "- Units are metres, y is up, the front faces +z.".into(),
        String::new(),
        "The build module is not yours: do not edit it. A changed build module is put back.".into(),
        String::new(),
        "Process:".into(),
        "1. Write the animation module with `fs_write_text`.".into(),
        "2. For each clip, call `check_3d` with `path` = the build module, `anim` = the".into(),
        "   animation module, `out` = the .glb and `clip` = the clip name.".into(),
        "3. Fix what it reports and look at the motion sheet: the poses must do what the".into(),
        "   clip says. Check again after each change.".into(),
        "4. Stop when every clip checks clean: the turn ends on its own once they pass.".into(),
        "   Write files only in the model’s folder.".into(),
    ]);
    lines.join("\n")
}

/// What the spec says of a clip leaving the floor, when it says anything.
fn airborne_word(c: &ModelClip) -> &'static str {
    match c.airborne {
        None => "",
        Some(true) => ", leaves the floor",
        Some(false) => ", stays on the floor",
    }
}

/// Whether `key` is an array index, which a JavaScript object lists first,
/// in numeric order.
fn is_array_index(key: &str) -> bool {
    let canonical = key == "0" || (!key.starts_with('0') && !key.is_empty());
    canonical
        && key.bytes().all(|b| b.is_ascii_digit())
        && key.parse::<u64>().is_ok_and(|n| n < u64::from(u32::MAX))
}

/// `JSON.stringify(Object.fromEntries(pairs))`: a repeated key keeps its
/// first place and its last value, and array-index keys come first.
fn js_object_text(pairs: Vec<(String, String)>) -> String {
    let mut fields: Vec<(String, String)> = Vec::new();
    for (k, v) in pairs {
        match fields.iter_mut().find(|(key, _)| *key == k) {
            Some(field) => field.1 = v,
            None => fields.push((k, v)),
        }
    }
    let (mut indices, rest): (Vec<_>, Vec<_>) =
        fields.into_iter().partition(|(k, _)| is_array_index(k));
    indices.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(0));
    let body: Vec<String> = indices
        .into_iter()
        .chain(rest)
        .map(|(k, v)| format!("{}:{v}", json_string(&k)))
        .collect();
    format!("{{{}}}", body.join(","))
}

/// `check_3d`'s `clips` argument for the spec's flags its clip names do not
/// imply, so the agent's own checks judge each clip as the verdict will
/// (`clipsArg`). Empty when every clip is what its name says.
fn clips_arg(entry: &ModelEntry) -> String {
    let pairs: Vec<(String, String)> = entry
        .clips
        .iter()
        .filter(|c| {
            !clip_flags(&c.name, Some(c.looping), c.airborne)
                .declared
                .is_empty()
        })
        .map(|c| {
            let airborne = c
                .airborne
                .map(|a| format!(",\"airborne\":{a}"))
                .unwrap_or_default();
            (
                c.name.clone(),
                format!("{{\"loop\":{}{airborne}}}", c.looping),
            )
        })
        .collect();
    if pairs.is_empty() {
        return String::new();
    }
    format!(", clips {}", js_object_text(pairs))
}

/// The first animation message: the clips, and the build module so the
/// hierarchy is in view (`animateEntryPrompt`).
pub fn animate_entry_prompt(entry: &ModelEntry, build_source: &str) -> String {
    let f = entry.files();
    let mut lines: Vec<String> = vec![
        format!("Animate: {}", entry.title),
        String::new(),
        entry.description.clone(),
        String::new(),
        format!("Folder: {}", entry.dir),
        format!("Height: {} m.", js_number_string(entry.height_m)),
        format!("Pivots: {}.", entry.parts.join(", ")),
        String::new(),
        "Clips:".into(),
    ];
    lines.extend(entry.clips.iter().map(|c| {
        format!(
            "- {}: {} s, {}{}. {}",
            c.name,
            js_number_string(c.seconds),
            if c.looping { "loops" } else { "plays once" },
            airborne_word(c),
            c.action
        )
    }));
    lines.extend([
        String::new(),
        format!(
            "Write {}. Check each clip with check_3d (path {}, anim {},",
            f.anim, f.build, f.anim
        ),
        format!(
            "out {}, clip <name>{}). Do not edit {}.js.",
            f.glb,
            clips_arg(entry),
            entry.id
        ),
        String::new(),
        format!("{}:", f.build),
        "```js".into(),
        build_source.to_string(),
        "```".into(),
    ]);
    lines.join("\n")
}

/// The next animation round's message: what the last check found
/// (`animateRepairPrompt`).
pub fn animate_repair_prompt(entry: &ModelEntry, problems: &[String]) -> String {
    let f = entry.files();
    let clips: Vec<String> = entry
        .clips
        .iter()
        .map(|c| {
            format!(
                "{} ({} s, {}{})",
                c.name,
                js_number_string(c.seconds),
                if c.looping { "loops" } else { "once" },
                airborne_word(c)
            )
        })
        .collect();
    let mut lines: Vec<String> = vec![
        format!(
            "The clips for {} ({}) are not done yet. The last check found:",
            entry.title, f.anim
        ),
        String::new(),
    ];
    lines.extend(problems.iter().map(|p| format!("- {p}")));
    lines.extend([
        String::new(),
        format!("Clips: {}.", clips.join(", ")),
        String::new(),
        format!(
            "Read {} and {}. Fix {}.anim.js only, and check each clip",
            f.anim, f.build, entry.id
        ),
        format!(
            "again (path {}, anim {}, out {}, clip <name>{}).",
            f.build,
            f.anim,
            f.glb,
            clips_arg(entry)
        ),
    ]);
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::spec::fixtures::entry;

    fn imp(clips: Vec<ModelClip>) -> ModelEntry {
        ModelEntry {
            id: "imp".into(),
            title: "Imp".into(),
            description: "A small winged imp.".into(),
            height_m: 0.5,
            parts: vec!["Wing_L".into()],
            clips,
            dir: "assets/generated/model/imp/".into(),
            ..ModelEntry::default()
        }
    }

    fn clip(name: &str, seconds: f64, airborne: Option<bool>, action: &str) -> ModelClip {
        ModelClip {
            name: name.into(),
            seconds,
            looping: true,
            airborne,
            action: action.into(),
        }
    }

    #[test]
    fn hands_check_3d_the_specs_flags_its_clip_names_dont_imply() {
        let e = imp(vec![
            clip("Idle", 2.0, None, "breathes"),
            clip("Levitate", 1.0, Some(true), "floats"),
        ]);
        let arg = r#"clips {"Levitate":{"loop":true,"airborne":true}}"#;
        assert!(animate_entry_prompt(&e, "").contains(arg));
        assert!(animate_entry_prompt(&e, "")
            .contains("- Levitate: 1 s, loops, leaves the floor. floats"));
        assert!(animate_repair_prompt(&e, &["x".into()]).contains(arg));
    }

    #[test]
    fn leaves_clips_out_when_every_clip_is_what_its_name_says() {
        let e = imp(vec![clip("Walk", 1.0, None, "walks")]);
        assert!(!animate_entry_prompt(&e, "").contains("clips {"));
    }

    #[test]
    fn writes_the_clips_argument_as_a_javascript_object_does() {
        let pairs = |p: &[(&str, &str)]| {
            p.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        assert_eq!(
            js_object_text(pairs(&[
                ("b", "1"),
                ("2", "2"),
                ("a", "3"),
                ("b", "4"),
                ("1", "5")
            ])),
            r#"{"1":5,"2":2,"b":4,"a":3}"#
        );
        assert!(!is_array_index("01"));
        assert!(!is_array_index("4294967295"));
        assert!(is_array_index("4294967294"));
    }

    #[test]
    fn offers_textures_and_noise_only_when_the_job_does() {
        let spec = crate::jobs::pipelines::model_generation::spec::fixtures::spec();
        let off = create_system_prompt(
            &spec,
            ColourOptions {
                textures: false,
                noise_colour: false,
            },
        );
        assert!(!off.contains("draw_texture") && !off.contains("is a texture"));
        assert!(off.contains("plain material colour"));
        assert!(off.contains("Style for every model in this set: low-poly"));
        let on = create_system_prompt(
            &spec,
            ColourOptions {
                textures: true,
                noise_colour: true,
            },
        );
        assert!(on.contains("kit.texture('textures/<name>.png')"));
        assert!(on.contains("kit.createNoise for variation"));
        // The fixture's style says "flat colours".
        assert!(on.contains("whatever the style line says"));
        assert!(on.contains("each in [-1, 1]), texture(path)."));
    }

    #[test]
    fn the_spec_keeps_the_materials_and_hears_of_textures_only_when_allowed() {
        let ask = |textures| {
            model_spec_prompt(
                "a stump with real bark",
                "m.json",
                textures,
                ModelsFrom::Code,
            )
        };
        for prompt in [ask(false), ask(true)] {
            assert!(prompt.contains("Keep every material the user named"));
            // A model copies its example word for word.
            assert!(!prompt.contains("flat colours"));
        }
        assert!(ask(true).contains("drawn textures"));
        assert!(!ask(false).contains("texture"));
    }

    #[test]
    fn the_spec_hears_of_pictures_only_when_the_job_uses_them() {
        let ask = |from| model_spec_prompt("an arena", "m.json", false, from);
        let code = ask(ModelsFrom::Code);
        for word in ["picture", "humanoid", "held_by"] {
            assert!(!code.contains(word), "{word}");
        }
        assert!(code.starts_with(
            "You are listing the 3D models a project needs, so they can be built in code.\n"
        ));
        let characters = ask(ModelsFrom::Characters);
        assert!(characters.contains("held_by") && !characters.contains("made_from"));
        assert!(ask(ModelsFrom::All).contains("made_from"));
        // The rest is the same prompt.
        let kept: Vec<&str> = characters
            .lines()
            .filter(|l| code.lines().any(|c| c == *l))
            .collect();
        assert_eq!(kept, code.lines().skip(1).collect::<Vec<_>>());
    }

    #[test]
    fn a_rebuild_names_the_note_first() {
        let e = entry("knight");
        let first = create_entry_prompt(&e, Some("Taller."));
        assert!(first.starts_with("The user reviewed this model and asked for a change: Taller."));
        assert!(first.ends_with("may already exist: read it, then change what the note asks."));
        assert!(create_entry_prompt(&e, None).starts_with("Build: Fox"));
    }
}
