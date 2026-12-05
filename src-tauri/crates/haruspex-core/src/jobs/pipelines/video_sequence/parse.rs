//! Reading a sequence spec from JSON (`parse.ts`): strict about shape, so a
//! mistake the model made comes back to it as a problem naming the place,
//! never dropped quietly. Unknown keys are problems too. Missing optional
//! fields get their defaults: `reanchor_every` 6, hard cuts between
//! sections, no music or narration, no clip sound.

use serde_json::{Map, Value};

use super::spec::{
    ExistingSection, Fit, GeneratedSection, Join, JoinKind, MusicBed, Narration, Section,
    SequenceSpec, Sound, SpeakingSection, SpokenLine, WindowJoin, DEFAULT_REANCHOR, SPEC_VERSION,
};

/// A read spec and what is wrong with it (`Parsed`).
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    /// `None` when the JSON can't be read as a spec at all.
    pub spec: Option<SequenceSpec>,
    /// Each mistake, naming where it is ("sections[1].seconds: …").
    pub problems: Vec<String>,
}

type Json = Map<String, Value>;

/// A value that is there: JSON `null` counts as missing.
fn present(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| !v.is_null())
}

fn place(at: &str, k: &str) -> String {
    if at.is_empty() {
        k.to_string()
    } else {
        format!("{at}.{k}")
    }
}

/// A reader for one object (`Fields`): its fields by type, noting what is
/// wrong.
struct Fields<'a> {
    o: &'a Json,
    at: String,
    p: &'a mut Vec<String>,
}

impl<'a> Fields<'a> {
    fn new(o: &'a Json, at: &str, p: &'a mut Vec<String>, allowed: &[&str]) -> Self {
        for k in o.keys() {
            if !allowed.contains(&k.as_str()) {
                p.push(format!("{}: unknown key", place(at, k)));
            }
        }
        Self {
            o,
            at: at.to_string(),
            p,
        }
    }

    fn at(&self, k: &str) -> String {
        place(&self.at, k)
    }

    fn wrong(&mut self, k: &str, what: &str) {
        let at = self.at(k);
        self.p.push(format!("{at}: {what}"));
    }

    fn get(&self, k: &str) -> Option<&'a Value> {
        present(self.o.get(k))
    }

    /// A string that must be there and not blank; empty when it isn't.
    fn req_str(&mut self, k: &str) -> String {
        match self.get(k) {
            None => {
                self.wrong(k, "missing");
                String::new()
            }
            Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
            Some(_) => {
                self.wrong(k, "must be a non-empty string");
                String::new()
            }
        }
    }

    /// A string, trimmed, when there is one; it may be empty.
    fn opt_str(&mut self, k: &str) -> Option<String> {
        match self.get(k)? {
            Value::String(s) => Some(s.trim().to_string()),
            _ => {
                self.wrong(k, "must be a string");
                None
            }
        }
    }

    /// A string that is kept only when it says something.
    fn text(&mut self, k: &str) -> Option<String> {
        self.opt_str(k).filter(|s| !s.is_empty())
    }

    fn req_num(&mut self, k: &str) -> f64 {
        if self.get(k).is_none() {
            self.wrong(k, "missing");
            return 0.0;
        }
        self.opt_num(k).unwrap_or(0.0)
    }

    fn opt_num(&mut self, k: &str) -> Option<f64> {
        match self.get(k)? {
            Value::Number(n) => n.as_f64(),
            _ => {
                self.wrong(k, "must be a number");
                None
            }
        }
    }

    /// A number that must be a whole number from 0, as the Rust spec holds
    /// it; the TS kept any number here.
    fn whole(&mut self, k: &str, what: &str) -> Option<f64> {
        let n = self.opt_num(k)?;
        if n >= 0.0 && n.fract() == 0.0 {
            Some(n)
        } else {
            self.wrong(k, what);
            None
        }
    }

    fn bool(&mut self, k: &str) -> Option<bool> {
        match self.get(k)? {
            Value::Bool(b) => Some(*b),
            _ => {
                self.wrong(k, "must be true or false");
                None
            }
        }
    }

    fn list(&mut self, k: &str) -> Option<&'a Vec<Value>> {
        match self.get(k)? {
            Value::Array(a) => Some(a),
            _ => {
                self.wrong(k, "must be a list");
                None
            }
        }
    }
}

/// `fitOf`.
fn fit_of(v: Option<&Value>, at: &str, problems: &mut Vec<String>) -> Option<Fit> {
    match present(v)? {
        Value::String(s) if s == "letterbox" => Some(Fit::Letterbox),
        Value::String(s) if s == "fill" => Some(Fit::Fill),
        Value::Object(o) => {
            let mut f = Fields::new(o, at, problems, &["x", "y", "w", "h"]);
            let x = f.req_num("x");
            let y = f.req_num("y");
            let w = f.req_num("w");
            let h = f.req_num("h");
            Some(Fit::Crop { x, y, w, h })
        }
        _ => {
            problems.push(format!(
                "{at}: must be \"letterbox\", \"fill\" or a crop region {{x, y, w, h}}"
            ));
            None
        }
    }
}

/// `sectionOf`.
fn section_of(v: &Value, at: &str, problems: &mut Vec<String>) -> Option<Section> {
    let Value::Object(o) = v else {
        problems.push(format!("{at}: must be an object"));
        return None;
    };
    match o.get("kind").and_then(Value::as_str) {
        Some("existing") => {
            let allowed = ["kind", "id", "path", "in_secs", "out_secs", "fit"];
            let mut f = Fields::new(o, at, problems, &allowed);
            let id = f.req_str("id");
            let path = f.req_str("path");
            let in_secs = f.opt_num("in_secs");
            let out_secs = f.opt_num("out_secs");
            let fit_at = f.at("fit");
            let fit = fit_of(o.get("fit"), &fit_at, f.p);
            Some(Section::Existing(ExistingSection {
                id,
                path,
                in_secs,
                out_secs,
                fit,
            }))
        }
        Some("speaking") => Some(Section::Speaking(speaking_of(o, at, problems))),
        Some("generated") => {
            let allowed = [
                "kind",
                "id",
                "prompt",
                "seconds",
                "start_image",
                "keyframe_prompt",
                "negative_prompt",
                "seed",
            ];
            let mut f = Fields::new(o, at, problems, &allowed);
            let id = f.req_str("id");
            let prompt = f.req_str("prompt");
            let seconds = f.req_num("seconds");
            let start_image = f.text("start_image");
            let keyframe_prompt = f.text("keyframe_prompt");
            let negative_prompt = f.text("negative_prompt");
            let seed = f
                .whole("seed", "must be a whole number from 0")
                .map(|n| n as u64);
            Some(Section::Generated(GeneratedSection {
                id,
                prompt,
                seconds,
                start_image,
                keyframe_prompt,
                negative_prompt,
                seed,
            }))
        }
        _ => {
            problems.push(format!(
                "{at}.kind: must be \"generated\", \"existing\" or \"speaking\""
            ));
            None
        }
    }
}

/// `lineOf`.
fn line_of(v: &Value, at: &str, problems: &mut Vec<String>) -> Option<SpokenLine> {
    let Value::Object(o) = v else {
        problems.push(format!("{at}: must be an object"));
        return None;
    };
    let mut f = Fields::new(o, at, problems, &["id", "text", "voice"]);
    let id = f.req_str("id");
    let text = f.req_str("text");
    let voice = f.text("voice");
    Some(SpokenLine { id, text, voice })
}

/// `speakingOf`.
fn speaking_of(o: &Json, at: &str, problems: &mut Vec<String>) -> SpeakingSection {
    let allowed = [
        "kind",
        "id",
        "portrait",
        "portrait_prompt",
        "prompt",
        "lines",
        "window_join",
    ];
    let mut f = Fields::new(o, at, problems, &allowed);
    let id = f.req_str("id");
    let prompt = f.req_str("prompt");
    let mut lines = Vec::new();
    for (i, l) in f.list("lines").into_iter().flatten().enumerate() {
        let line_at = f.at(&format!("lines[{i}]"));
        lines.extend(line_of(l, &line_at, f.p));
    }
    if lines.is_empty() {
        f.wrong("lines", "needs at least one line");
    }
    let portrait = f.text("portrait");
    let portrait_prompt = f.text("portrait_prompt");
    let window_join = match f.get("window_join") {
        None => None,
        Some(Value::String(s)) if s == "cut" => Some(WindowJoin::Cut),
        Some(Value::String(s)) if s == "crossfade" => Some(WindowJoin::Crossfade),
        Some(_) => {
            f.wrong("window_join", "must be \"cut\" or \"crossfade\"");
            None
        }
    };
    SpeakingSection {
        id,
        portrait,
        portrait_prompt,
        prompt,
        lines,
        window_join,
    }
}

fn cut() -> Join {
    Join {
        kind: JoinKind::Cut,
        secs: None,
        prompt: None,
    }
}

/// `joinOf`.
fn join_of(v: &Value, at: &str, problems: &mut Vec<String>) -> Join {
    let Value::Object(o) = v else {
        problems.push(format!("{at}: must be an object"));
        return cut();
    };
    let mut f = Fields::new(o, at, problems, &["kind", "secs", "prompt"]);
    let kind = match o.get("kind").and_then(Value::as_str) {
        Some("cut") => JoinKind::Cut,
        Some("crossfade") => JoinKind::Crossfade,
        Some("transition") => JoinKind::Transition,
        _ => {
            f.p.push(format!(
                "{at}.kind: must be \"cut\", \"crossfade\" or \"transition\""
            ));
            return cut();
        }
    };
    let secs = f.opt_num("secs");
    let prompt = f.text("prompt");
    Join { kind, secs, prompt }
}

/// `musicOf`.
fn music_of(v: &Value, at: &str, problems: &mut Vec<String>) -> Option<MusicBed> {
    let Value::Object(o) = v else {
        problems.push(format!("{at}: must be an object"));
        return None;
    };
    let mut f = Fields::new(o, at, problems, &["id", "sections", "caption", "lufs"]);
    let mut sections = Vec::new();
    for (i, s) in f.list("sections").into_iter().flatten().enumerate() {
        match s {
            Value::String(s) => sections.push(s.clone()),
            _ => {
                f.p.push(format!("{at}.sections[{i}]: must be a section id"))
            }
        }
    }
    if sections.is_empty() {
        f.wrong("sections", "names no section");
    }
    let id = f.req_str("id");
    let caption = f.req_str("caption");
    let lufs = f.opt_num("lufs");
    Some(MusicBed {
        id,
        sections,
        caption,
        lufs,
    })
}

/// `narrationOf`.
fn narration_of(v: &Value, at: &str, problems: &mut Vec<String>) -> Option<Narration> {
    let Value::Object(o) = v else {
        problems.push(format!("{at}: must be an object"));
        return None;
    };
    let mut f = Fields::new(o, at, problems, &["section", "at_secs", "text", "voice"]);
    let section = f.req_str("section");
    let at_secs = f.req_num("at_secs");
    let text = f.req_str("text");
    let voice = f.text("voice");
    Some(Narration {
        section,
        at_secs,
        text,
        voice,
    })
}

/// `listOf`: each item read by `one`, the ones that can't be left out.
fn list_of<T>(
    raw: Option<&Vec<Value>>,
    at: &str,
    problems: &mut Vec<String>,
    one: fn(&Value, &str, &mut Vec<String>) -> Option<T>,
) -> Vec<T> {
    raw.into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, v)| one(v, &format!("{at}[{i}]"), problems))
        .collect()
}

/// `soundOf`.
fn sound_of(v: Option<&Value>, problems: &mut Vec<String>) -> Sound {
    let Some(v) = present(v) else {
        return Sound::default();
    };
    let Value::Object(o) = v else {
        problems.push("sound: must be an object".to_string());
        return Sound::default();
    };
    let mut f = Fields::new(o, "sound", problems, &["clip_sound", "music", "narration"]);
    let clip_sound = f.bool("clip_sound").unwrap_or(false);
    let music = f.list("music");
    let music = list_of(music, "sound.music", f.p, music_of);
    let narration = f.list("narration");
    let narration = list_of(narration, "sound.narration", f.p, narration_of);
    Sound {
        clip_sound,
        music,
        narration,
    }
}

/// A spec from its JSON text or an already-parsed value
/// (`parseSequenceSpec`). A JSON string is read as the spec's text.
pub fn parse_sequence_spec(json: &Value) -> Parsed {
    let read;
    let v = match json {
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(v) => {
                read = v;
                &read
            }
            Err(e) => {
                return Parsed {
                    spec: None,
                    problems: vec![format!("not JSON: {e}")],
                }
            }
        },
        v => v,
    };
    let Value::Object(o) = v else {
        return Parsed {
            spec: None,
            problems: vec!["the spec must be a JSON object".to_string()],
        };
    };
    let mut problems = Vec::new();
    let allowed = [
        "version",
        "title",
        "style",
        "preset",
        "sections",
        "joins",
        "sound",
        "reanchor_every",
    ];
    let mut f = Fields::new(o, "", &mut problems, &allowed);
    let version = f.opt_num("version").unwrap_or(f64::from(SPEC_VERSION));
    if version != f64::from(SPEC_VERSION) {
        f.wrong("version", &format!("must be {SPEC_VERSION}"));
    }
    let raw_sections = f.list("sections");
    let sections = list_of(raw_sections, "sections", f.p, section_of);
    if sections.is_empty() {
        f.p.push("sections: the spec needs at least one section".to_string());
    }
    let raw_joins = f.list("joins");
    let joins: Vec<Join> = match raw_joins {
        Some(raw) => raw
            .iter()
            .enumerate()
            .map(|(i, j)| join_of(j, &format!("joins[{i}]"), f.p))
            .collect(),
        None => sections.iter().skip(1).map(|_| cut()).collect(),
    };
    if raw_joins.is_some() && !sections.is_empty() && joins.len() != sections.len() - 1 {
        f.p.push(format!(
            "joins: {} sections need {} joins, one between each two; there are {}",
            sections.len(),
            sections.len() - 1,
            joins.len()
        ));
    }
    let title = f.req_str("title");
    let style = f.opt_str("style").unwrap_or_default();
    let sound = sound_of(o.get("sound"), f.p);
    let reanchor_every = f
        .whole("reanchor_every", "must be a whole number from 0 (off)")
        .and_then(|n| u32::try_from(n as u64).ok())
        .unwrap_or(DEFAULT_REANCHOR);
    let preset = f.text("preset");
    let spec = SequenceSpec {
        version: SPEC_VERSION,
        title,
        style,
        preset,
        sections,
        joins,
        sound,
        reanchor_every,
    };
    Parsed {
        spec: Some(spec),
        problems,
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_specs::{fox_spec, presenter_spec};
    use super::*;
    use serde_json::json;

    fn parse(v: Value) -> Parsed {
        parse_sequence_spec(&v)
    }

    #[test]
    fn reads_a_whole_spec_back_as_it_was() {
        let text = serde_json::to_string(&fox_spec()).unwrap();
        let Parsed { spec, problems } = parse(Value::String(text));
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(spec, Some(fox_spec()));
    }

    #[test]
    fn fills_the_defaults_cuts_between_sections_reanchor_every_6_no_sound() {
        let Parsed { spec, problems } = parse(json!({
            "title": "Two",
            "sections": [
                { "kind": "generated", "id": "a", "prompt": "x", "seconds": 5 },
                { "kind": "existing", "id": "b", "path": "raw/b.mp4", "fit": "fill" }
            ]
        }));
        assert_eq!(problems, Vec::<String>::new());
        let spec = spec.unwrap();
        assert_eq!(spec.version, 1);
        assert_eq!(spec.style, "");
        assert_eq!(spec.joins, vec![cut()]);
        assert_eq!(spec.reanchor_every, 6);
        assert_eq!(spec.sound, Sound::default());
        assert_eq!(
            spec.sections[1],
            Section::Existing(ExistingSection {
                id: "b".into(),
                path: "raw/b.mp4".into(),
                fit: Some(Fit::Fill),
                ..Default::default()
            })
        );
    }

    #[test]
    fn names_each_mistake_and_every_unknown_key_instead_of_dropping_it() {
        let Parsed { spec, problems } = parse(json!({
            "title": "Bad",
            "colour": "red",
            "sections": [
                { "kind": "generated", "id": "a", "prompt": "x", "seconds": "five" },
                { "kind": "animated", "id": "b" }
            ],
            "joins": [],
            "sound": { "music": [{ "id": "m", "sections": [], "caption": "c", "tempo": 90 }] }
        }));
        assert!(spec.is_some());
        for want in [
            "colour: unknown key",
            "sections[0].seconds: must be a number",
            "sections[1].kind: must be \"generated\", \"existing\" or \"speaking\"",
            "sound.music[0].tempo: unknown key",
            "sound.music[0].sections: names no section",
        ] {
            assert!(problems.iter().any(|p| p == want), "{want} in {problems:?}");
        }
    }

    #[test]
    fn counts_the_joins_against_the_sections() {
        let mut v = serde_json::to_value(fox_spec()).unwrap();
        v["joins"] = json!([]);
        let Parsed { problems, .. } = parse(v);
        assert!(problems.contains(
            &"joins: 2 sections need 1 joins, one between each two; there are 0".to_string()
        ));
    }

    #[test]
    fn refuses_what_is_not_a_spec_at_all() {
        assert_eq!(parse(Value::String("{oops".into())).spec, None);
        assert_eq!(
            parse(json!([])).problems,
            vec!["the spec must be a JSON object"]
        );
        assert!(parse(json!({ "title": "x", "sections": [] }))
            .problems
            .contains(&"sections: the spec needs at least one section".to_string()));
    }

    #[test]
    fn reads_speaking_sections_from_json_with_what_is_wrong_named() {
        let ok = parse(serde_json::to_value(presenter_spec()).unwrap());
        assert_eq!(ok.problems, Vec::<String>::new());
        assert_eq!(ok.spec.unwrap().sections[1], presenter_spec().sections[1]);
        let mut bad = serde_json::to_value(presenter_spec()).unwrap();
        bad["sections"][1]["lines"] = json!([]);
        bad["sections"][1]["window_join"] = json!("wipe");
        assert_eq!(
            parse(bad).problems,
            vec![
                "sections[1].lines: needs at least one line",
                "sections[1].window_join: must be \"cut\" or \"crossfade\""
            ]
        );
    }

    #[test]
    fn a_seed_or_reanchor_every_the_spec_cannot_hold_is_named() {
        let Parsed { spec, problems } = parse(json!({
            "title": "t",
            "sections": [{ "kind": "generated", "id": "a", "prompt": "x", "seconds": 5, "seed": -1 }],
            "reanchor_every": 2.5
        }));
        assert_eq!(
            problems,
            vec![
                "sections[0].seed: must be a whole number from 0",
                "reanchor_every: must be a whole number from 0 (off)"
            ]
        );
        assert_eq!(spec.unwrap().reanchor_every, DEFAULT_REANCHOR);
    }
}
