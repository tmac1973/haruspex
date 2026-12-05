//! Checking a parsed spec against what the run will use (`validate.ts`): the
//! video instance (its limits and capabilities), whether an image and a
//! music backend are set up, and the files in the episode folder.
//!
//! What can't work is an error, naming the section. What can work another
//! way is changed and said in a note: a transition the instance can't end on
//! becomes a 1 s crossfade, re-anchoring it can't do (or with no stills to
//! end on) is turned off, and clip sound an instance doesn't make is
//! dropped. There is no length cap.

use std::collections::HashSet;

use super::spec::{
    preset_ids, ExistingSection, Join, JoinKind, Section, SequenceSpec, SpeakingSection,
};
use crate::job_video::VideoLimits;

/// The instance speaking sections use (Wan2.2 S2V).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeakingInstance {
    /// Its id, for messages.
    pub instance: String,
    pub limits: VideoLimits,
    /// Its capabilities, as words: `start_image`, `audio`, …
    pub capabilities: Vec<String>,
}

/// What the run will use (`ValidateContext`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ValidateContext {
    /// The video instance's id, for messages.
    pub instance: String,
    pub limits: VideoLimits,
    /// Its capabilities, as words: `text`, `start_image`, `end_image`, …
    pub capabilities: Vec<String>,
    /// What the other video models can do that this one can't, when the job
    /// leaves the model to Automatic: a clip that needs one of them goes to
    /// another model rather than being refused. Empty otherwise.
    pub others_can: Vec<String>,
    /// An image backend is set up, so stills and portraits can be drawn.
    pub image_backend: bool,
    /// Generated sections open on a keyframe still: the job's sections start
    /// from a still and there is an image backend to draw it. False opens
    /// each from its prompt, and turns re-anchoring off, with no stills to
    /// end on.
    pub keyframes: bool,
    pub music_backend: bool,
    /// Files in the episode folder, relative to it with forward slashes.
    pub files: HashSet<String>,
    /// Whether the instance's clips have sound; `None` until a clip says.
    pub clip_sound: Option<bool>,
    /// The instance speaking sections use, when the job names one.
    pub speaking: Option<SpeakingInstance>,
    /// The project's frame rate, for the note when the speaking instance's
    /// differs.
    pub project_fps: Option<u32>,
}

/// A checked spec (`Validated`).
#[derive(Clone, Debug, PartialEq)]
pub struct Validated {
    /// The spec with the notes' changes made.
    pub spec: SequenceSpec,
    pub errors: Vec<String>,
    pub notes: Vec<String>,
}

/// Said once when Automatic sends some clips to another video model.
pub const OTHER_MODEL: &str = "No one video model can do every clip, so some clips use another.";

/// A short lowercase slug (`SLUG`): `^[a-z0-9][a-z0-9-]{0,39}$`.
fn is_slug(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// A path as the file list has it (`clean`).
fn clean(p: &str) -> String {
    let p = p.replace('\\', "/");
    p.strip_prefix("./").map(str::to_string).unwrap_or(p)
}

fn has(words: &[String], c: &str) -> bool {
    words.iter().any(|w| w == c)
}

/// A section's length in seconds, when the spec says it (`sectionSecs`).
fn section_secs(s: &Section) -> Option<f64> {
    match s {
        Section::Generated(g) => Some(g.seconds),
        Section::Speaking(_) => None,
        Section::Existing(e) => e.out_secs.map(|out| out - e.in_secs.unwrap_or(0.0)),
    }
}

/// `checkSpeaking`.
fn check_speaking(
    s: &SpeakingSection,
    ctx: &ValidateContext,
    errors: &mut Vec<String>,
    notes: &mut Vec<String>,
) {
    let name = format!("Section {}", s.id);
    let sp = ctx.speaking.as_ref();
    if !sp.is_some_and(|sp| has(&sp.capabilities, "audio")) {
        errors.push(format!(
            "{name}: a speaking section needs a speaking video instance (Wan2.2 S2V); choose one as the job's speaking model."
        ));
    }
    match &s.portrait {
        Some(p) if !ctx.files.contains(&clean(p)) => {
            errors.push(format!("{name}: {p} is not in the episode folder."));
        }
        None if !ctx.image_backend => errors.push(format!(
            "{name}: give a portrait of the person, or set up an image backend in Settings → Image generation to draw one."
        )),
        _ => {}
    }
    for l in &s.lines {
        if !is_slug(&l.id) {
            errors.push(format!(
                "{name}: line id {} must be a short lowercase slug.",
                l.id
            ));
        }
    }
    if let (Some(sp), Some(project)) = (sp, ctx.project_fps) {
        if let Some(fixed) = sp.limits.fixed_fps {
            if fixed != 0 && project != 0 && fixed != project {
                notes.push(format!(
                    "{name}: {} makes {fixed} fps; the project is {project} fps.",
                    sp.instance
                ));
            }
        }
    }
}

/// `checkExisting`.
fn check_existing(s: &ExistingSection, ctx: &ValidateContext, errors: &mut Vec<String>) {
    let name = format!("Section {}", s.id);
    if !ctx.files.contains(&clean(&s.path)) {
        errors.push(format!("{name}: {} is not in the episode folder.", s.path));
    }
    let in_secs = s.in_secs.unwrap_or(0.0);
    if in_secs < 0.0 {
        errors.push(format!("{name}: in_secs can't be before 0."));
    }
    if s.out_secs.is_some_and(|out| out <= in_secs) {
        errors.push(format!("{name}: out_secs must come after in_secs."));
    }
}

/// Whether the instance, or on Automatic another model, can do `c`; the
/// first time another model has to, says so once.
fn can(ctx: &ValidateContext, c: &str, notes: &mut Vec<String>) -> bool {
    if has(&ctx.capabilities, c) {
        return true;
    }
    if !has(&ctx.others_can, c) {
        return false;
    }
    if !notes.iter().any(|n| n == OTHER_MODEL) {
        notes.push(OTHER_MODEL.to_string());
    }
    true
}

/// `checkSection`.
fn check_section(
    s: &Section,
    ctx: &ValidateContext,
    errors: &mut Vec<String>,
    notes: &mut Vec<String>,
) {
    let s = match s {
        Section::Existing(e) => return check_existing(e, ctx, errors),
        Section::Speaking(sp) => return check_speaking(sp, ctx, errors, notes),
        Section::Generated(g) => g,
    };
    let name = format!("Section {}", s.id);
    if s.seconds.is_nan() || s.seconds <= 0.0 {
        errors.push(format!("{name}: seconds must be more than 0."));
    }
    if let Some(start) = &s.start_image {
        if !ctx.files.contains(&clean(start)) {
            errors.push(format!("{name}: {start} is not in the episode folder."));
        }
        if !can(ctx, "start_image", notes) {
            errors.push(format!(
                "{name}: {} can't start from a picture; remove start_image.",
                ctx.instance
            ));
        }
        return;
    }
    let keyframe = ctx.keyframes && can(ctx, "start_image", notes);
    // Prompt-only openings the job chose need no note; ones it can't help do.
    let chose_prompt = ctx.image_backend && !ctx.keyframes;
    if !keyframe && !can(ctx, "text", notes) {
        let fix = if chose_prompt {
            "set the job's Sections start from to A still"
        } else {
            "set up an image backend in Settings → Image generation for a keyframe"
        };
        errors.push(format!(
            "{name}: {} needs a picture to start from. Give a start_image, or {fix}.",
            ctx.instance
        ));
    } else if !keyframe && !chose_prompt {
        notes.push(format!(
            "{name} opens from its prompt alone, with no keyframe."
        ));
    }
}

/// `checkJoins`.
fn check_joins(
    spec: &mut SequenceSpec,
    ctx: &ValidateContext,
    errors: &mut Vec<String>,
    notes: &mut Vec<String>,
) {
    let end_image = has(&ctx.capabilities, "end_image");
    let start_image = has(&ctx.capabilities, "start_image");
    for (k, j) in spec.joins.iter_mut().enumerate() {
        let after = spec
            .sections
            .get(k)
            .map_or_else(|| (k + 1).to_string(), |s| s.id().to_string());
        let name = format!("The join after section {after}");
        if j.kind == JoinKind::Transition && !(end_image && start_image) {
            notes.push(format!(
                "{name} is a 1 s crossfade: {} can't make a clip that ends on a picture.",
                ctx.instance
            ));
            *j = Join {
                kind: JoinKind::Crossfade,
                secs: Some(1.0),
                prompt: None,
            };
            continue;
        }
        if j.kind == JoinKind::Crossfade && j.secs.is_some_and(|secs| secs <= 0.0 || secs > 3.0) {
            errors.push(format!(
                "{name}: a crossfade is more than 0 and at most 3 s."
            ));
        }
    }
    // `reanchor_every` is a u32, so the TS check for a negative or
    // fractional one is the parser's here.
    if spec.reanchor_every > 0 && !end_image {
        notes.push(format!(
            "Re-anchoring is off: {} can't end a clip on a picture.",
            ctx.instance
        ));
        spec.reanchor_every = 0;
    } else if spec.reanchor_every > 0 && !ctx.keyframes {
        notes.push(
            "Re-anchoring is off: sections start from their prompts, so there are no stills."
                .to_string(),
        );
        spec.reanchor_every = 0;
    }
}

/// `checkMusic`.
fn check_music(spec: &SequenceSpec, ctx: &ValidateContext, errors: &mut Vec<String>) {
    let ids: HashSet<&str> = spec.sections.iter().map(Section::id).collect();
    let mut beds = HashSet::new();
    for bed in &spec.sound.music {
        let name = format!("Music {}", bed.id);
        if !is_slug(&bed.id) {
            errors.push(format!("{name}: its id must be a short lowercase slug."));
        }
        if !beds.insert(bed.id.as_str()) {
            errors.push(format!("{name}: two beds have this id."));
        }
        for s in bed.sections.iter().filter(|s| !ids.contains(s.as_str())) {
            errors.push(format!("{name}: there is no section {s}."));
        }
        let lufs = bed.lufs.unwrap_or(-30.0);
        if !(-40.0..=-10.0).contains(&lufs) {
            errors.push(format!("{name}: lufs is -40 to -10."));
        }
    }
    if !spec.sound.music.is_empty() && !ctx.music_backend {
        errors.push(
            "The spec asks for music; set up music generation in Settings → Music generation first."
                .to_string(),
        );
    }
}

/// `checkNarration`.
fn check_narration(spec: &SequenceSpec, errors: &mut Vec<String>) {
    for n in &spec.sound.narration {
        let Some(s) = spec.sections.iter().find(|x| x.id() == n.section) else {
            let start: String = n.text.chars().take(30).collect();
            errors.push(format!(
                "Narration \"{start}\": there is no section {}.",
                n.section
            ));
            continue;
        };
        let secs = section_secs(s);
        if n.at_secs < 0.0 || secs.is_some_and(|secs| n.at_secs >= secs) {
            errors.push(format!(
                "Narration in section {}: at_secs must be inside the section.",
                n.section
            ));
        }
    }
}

/// `checkSound`.
fn check_sound(
    spec: &mut SequenceSpec,
    ctx: &ValidateContext,
    errors: &mut Vec<String>,
    notes: &mut Vec<String>,
) {
    check_music(spec, ctx, errors);
    check_narration(spec, errors);
    if spec.sound.clip_sound && ctx.clip_sound == Some(false) {
        notes.push(format!(
            "Clip sound is off: {} makes silent clips.",
            ctx.instance
        ));
        spec.sound.clip_sound = false;
    }
}

/// Check `spec` for this run (`validateSequenceSpec`); the returned spec has
/// the notes' changes made.
pub fn validate_sequence_spec(spec: &SequenceSpec, ctx: &ValidateContext) -> Validated {
    let mut out = spec.clone();
    let mut errors = Vec::new();
    let mut notes = Vec::new();
    let mut seen = HashSet::new();
    for s in &out.sections {
        let id = s.id();
        if !is_slug(id) {
            errors.push(format!(
                "Section {id}: its id must be a short lowercase slug, like \"snow\"."
            ));
        }
        if !seen.insert(id) {
            errors.push(format!("Section {id}: two sections have this id."));
        }
        check_section(s, ctx, &mut errors, &mut notes);
    }
    let mut lines = HashSet::new();
    let mut twice: Vec<&str> = Vec::new();
    for s in &out.sections {
        let Section::Speaking(sp) = s else { continue };
        for l in &sp.lines {
            if !lines.insert(l.id.as_str()) && !twice.contains(&l.id.as_str()) {
                twice.push(&l.id);
            }
        }
    }
    for id in twice {
        errors.push(format!("Line {id}: two lines have this id."));
    }
    check_joins(&mut out, ctx, &mut errors, &mut notes);
    check_sound(&mut out, ctx, &mut errors, &mut notes);
    if let Some(preset) = &out.preset {
        if !preset_ids().any(|p| p == preset) {
            let all: Vec<&str> = preset_ids().collect();
            errors.push(format!("preset must be one of {}.", all.join(", ")));
        }
    }
    Validated {
        spec: out,
        errors,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::super::parse::parse_sequence_spec;
    use super::super::spec::{GeneratedSection, Narration};
    use super::super::test_specs::{fox_spec, ltx, presenter_spec, s2v_10s, LTX_CAPS, S2V_CAPS};
    use super::*;

    fn words(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| s.to_string()).collect()
    }

    fn ctx() -> ValidateContext {
        ValidateContext {
            instance: "ltx".into(),
            limits: ltx(),
            capabilities: words(&LTX_CAPS),
            image_backend: true,
            keyframes: true,
            music_backend: true,
            files: ["raw/phone.mp4", "stills/fox.png"]
                .into_iter()
                .map(String::from)
                .collect(),
            ..Default::default()
        }
    }

    /// No image backend, so no keyframes either.
    fn no_images(c: ValidateContext) -> ValidateContext {
        ValidateContext {
            image_backend: false,
            keyframes: false,
            ..c
        }
    }

    fn none() -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn passes_the_fox_spec_on_ltx_as_it_is() {
        let v = validate_sequence_spec(&fox_spec(), &ctx());
        assert_eq!(v.errors, none());
        assert_eq!(v.notes, none());
        assert_eq!(v.spec, fox_spec());
    }

    #[test]
    fn turns_a_transition_into_a_crossfade_and_reanchoring_off_without_end_image() {
        let c = ValidateContext {
            capabilities: words(&["text", "start_image"]),
            ..ctx()
        };
        let v = validate_sequence_spec(&fox_spec(), &c);
        assert_eq!(v.errors, none());
        assert_eq!(
            v.spec.joins,
            vec![Join {
                kind: JoinKind::Crossfade,
                secs: Some(1.0),
                prompt: None
            }]
        );
        assert_eq!(v.spec.reanchor_every, 0);
        assert_eq!(v.notes.len(), 2);
        assert!(v.notes[0].contains("1 s crossfade"));
        assert!(v.notes[1].contains("Re-anchoring is off"));
    }

    #[test]
    fn names_a_missing_file_in_an_existing_clip_section_or_a_start_image() {
        let mut spec = fox_spec();
        spec.sections = vec![
            Section::Existing(ExistingSection {
                id: "intro".into(),
                path: "raw/gone.mp4".into(),
                ..Default::default()
            }),
            Section::Generated(GeneratedSection {
                id: "snow".into(),
                prompt: "p".into(),
                seconds: 10.0,
                start_image: Some("nope.png".into()),
                ..Default::default()
            }),
        ];
        spec.sound.music[0].sections = vec!["intro".into()];
        let v = validate_sequence_spec(&spec, &ctx());
        assert_eq!(
            v.errors,
            vec![
                "Section intro: raw/gone.mp4 is not in the episode folder.",
                "Section snow: nope.png is not in the episode folder."
            ]
        );
    }

    #[test]
    fn needs_a_picture_to_start_from_on_an_instance_that_takes_no_text_alone() {
        let lightning = no_images(ValidateContext {
            capabilities: words(&["start_image", "end_image"]),
            ..ctx()
        });
        let v = validate_sequence_spec(&fox_spec(), &lightning);
        assert!(v.errors[0].starts_with("Section snow: ltx needs a picture to start from"));
        // Text-to-video is fine where the instance takes it, with a note.
        let ti2v = validate_sequence_spec(&fox_spec(), &no_images(ctx()));
        assert_eq!(ti2v.errors, none());
        assert_eq!(
            ti2v.notes[0],
            "Section snow opens from its prompt alone, with no keyframe."
        );
    }

    #[test]
    fn opens_from_the_prompt_without_a_note_and_reanchors_nothing_when_the_job_chose_it() {
        let c = ValidateContext {
            keyframes: false,
            ..ctx()
        };
        let v = validate_sequence_spec(&fox_spec(), &c);
        assert_eq!(v.errors, none());
        assert_eq!(v.spec.reanchor_every, 0);
        assert_eq!(
            v.notes,
            vec!["Re-anchoring is off: sections start from their prompts, so there are no stills."]
        );
        let lightning = ValidateContext {
            capabilities: words(&["start_image", "end_image"]),
            keyframes: false,
            ..ctx()
        };
        assert!(validate_sequence_spec(&fox_spec(), &lightning).errors[0]
            .contains("Sections start from to A still"));
    }

    #[test]
    fn on_automatic_keeps_a_clip_another_model_can_make_and_says_so_once() {
        let auto = no_images(ValidateContext {
            capabilities: words(&["start_image", "end_image"]),
            others_can: words(&["text"]),
            ..ctx()
        });
        let v = validate_sequence_spec(&fox_spec(), &auto);
        assert_eq!(v.errors, none());
        assert_eq!(v.notes.iter().filter(|n| *n == OTHER_MODEL).count(), 1);
    }

    #[test]
    fn checks_the_sound_against_the_sections_and_the_backends() {
        let mut spec = fox_spec();
        spec.sound.music[0].sections = vec!["snow".into(), "beach".into()];
        spec.sound.narration = vec![Narration {
            section: "forest".into(),
            at_secs: 75.0,
            text: "Summer.".into(),
            voice: None,
        }];
        let c = ValidateContext {
            music_backend: false,
            clip_sound: Some(false),
            ..ctx()
        };
        let v = validate_sequence_spec(&spec, &c);
        assert_eq!(
            v.errors,
            vec![
                "Music piano: there is no section beach.",
                "The spec asks for music; set up music generation in Settings → Music generation first.",
                "Narration in section forest: at_secs must be inside the section."
            ]
        );
        assert!(!v.spec.sound.clip_sound);
        assert!(v
            .notes
            .contains(&"Clip sound is off: ltx makes silent clips.".to_string()));
    }

    #[test]
    fn refuses_ids_that_would_not_make_file_names_and_repeats() {
        let mut spec = fox_spec();
        if let Section::Generated(g) = &mut spec.sections[1] {
            g.id = "Snow Two".into();
        }
        spec.sections.push(Section::Generated(GeneratedSection {
            id: "snow".into(),
            prompt: "p".into(),
            seconds: 5.0,
            ..Default::default()
        }));
        spec.joins.push(Join {
            kind: JoinKind::Cut,
            secs: None,
            prompt: None,
        });
        let v = validate_sequence_spec(&spec, &ctx());
        assert!(v.errors.contains(
            &"Section Snow Two: its id must be a short lowercase slug, like \"snow\".".to_string()
        ));
        assert!(v
            .errors
            .contains(&"Section snow: two sections have this id.".to_string()));
    }

    fn speaking_ctx() -> ValidateContext {
        ValidateContext {
            files: ["people/tim.png"].into_iter().map(String::from).collect(),
            speaking: Some(SpeakingInstance {
                instance: "s2v".into(),
                limits: s2v_10s(),
                capabilities: words(&S2V_CAPS),
            }),
            project_fps: Some(24),
            ..ctx()
        }
    }

    fn host(spec: &mut SequenceSpec) -> &mut SpeakingSection {
        match &mut spec.sections[1] {
            Section::Speaking(s) => s,
            _ => panic!("the presenter spec's second section speaks"),
        }
    }

    #[test]
    fn speaking_sections_pass_with_a_speaking_instance_noting_its_frame_rate() {
        let v = validate_sequence_spec(&presenter_spec(), &speaking_ctx());
        assert_eq!(v.errors, none());
        assert_eq!(
            v.notes,
            vec!["Section host: s2v makes 16 fps; the project is 24 fps."]
        );
    }

    #[test]
    fn speaking_sections_need_a_speaking_instance_and_a_portrait_or_an_image_backend() {
        let c = ValidateContext {
            speaking: None,
            ..speaking_ctx()
        };
        assert!(validate_sequence_spec(&presenter_spec(), &c).errors[0]
            .contains("needs a speaking video instance"));
        let no_draw = validate_sequence_spec(&presenter_spec(), &no_images(speaking_ctx()));
        assert!(no_draw
            .errors
            .join(" ")
            .contains("give a portrait of the person"));
        let mut spec = presenter_spec();
        host(&mut spec).portrait = Some("people/tim.png".into());
        assert_eq!(
            validate_sequence_spec(&spec, &no_images(speaking_ctx())).errors,
            none()
        );
        host(&mut spec).portrait = Some("people/nobody.png".into());
        assert!(validate_sequence_spec(&spec, &speaking_ctx()).errors[0]
            .contains("not in the episode folder"));
    }

    #[test]
    fn speaking_sections_refuse_two_lines_with_one_id() {
        let mut spec = presenter_spec();
        host(&mut spec).lines[2].id = "l1".into();
        assert_eq!(
            validate_sequence_spec(&spec, &speaking_ctx()).errors,
            vec!["Line l1: two lines have this id."]
        );
    }

    #[test]
    fn a_parsed_presenter_spec_validates() {
        let parsed = parse_sequence_spec(&serde_json::to_value(presenter_spec()).unwrap());
        let v = validate_sequence_spec(&parsed.spec.unwrap(), &speaking_ctx());
        assert_eq!(v.errors, none());
    }

    #[test]
    fn an_unknown_preset_names_the_ones_there_are() {
        let mut spec = fox_spec();
        spec.preset = Some("8k".into());
        assert_eq!(
            validate_sequence_spec(&spec, &ctx()).errors,
            vec!["preset must be one of 720p24, 1080p30, 1080p60, 1440p60, 2160p30."]
        );
    }
}
