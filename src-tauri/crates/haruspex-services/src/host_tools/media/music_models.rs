//! The music models Settings → Music generation keeps (`musicModels`), and
//! which one makes a song: the one a call names, or else the first, in the
//! user's order, that runs the task and takes the song sent with it. The
//! window's `#lib/music/route.ts` and `#lib/music/entries.ts`.
//!
//! A stored blob from before the list has none; its single-backend fields
//! describe the one model it had (`musicModelsFromFields`), until the window
//! saves the list.

use serde_json::Value;

use super::music::{ready_instance, Server, TOOLCHEST};
use super::music_ace::{ready_tasks, AceServer, ACE_SERVER};
use super::{api_key, setting, trimmed};
use haruspex_core::db::InstanceDb;
use haruspex_core::settings::{get_section_value, SettingsSection};

const SECTION: &str = "Settings → Music generation";

/// What one music model can do, as its entry keeps it (`MusicCaps`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    pub tasks: Vec<String>,
    /// It takes a song sent with a request.
    pub uploads: bool,
}

/// One music model on one server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub backend: String,
    pub url: String,
    pub key_id: String,
    pub model: String,
    pub disabled: bool,
    /// What the window's last probe saw; `None` before one answered.
    pub caps: Option<Caps>,
}

/// What a request asks of a music model (`MusicNeed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Need<'a> {
    pub task: &'a str,
    /// A song goes with it: a source to work on, or a style reference.
    pub uploads: bool,
}

impl Need<'_> {
    /// A new song from a description, with a style reference or not.
    pub fn new_song(uploads: bool) -> Self {
        Need {
            task: "text2music",
            uploads,
        }
    }
}

/// How a sentence says a model can't run a task (`TASK_PHRASE`).
fn task_phrase(task: &str) -> &'static str {
    match task {
        "cover" => "restyle a song",
        "repaint" => "redo or extend a song",
        "lego" => "add an instrument",
        "extract" => "pull out an instrument",
        "complete" => "complete instruments",
        _ => "make a new song",
    }
}

/// What `caps` can't do of `need`, as phrases (`cantDo`).
pub fn cant_do(caps: &Caps, need: Need) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if !caps.tasks.iter().any(|t| t == need.task) {
        missing.push(task_phrase(need.task));
    }
    if need.uploads && !caps.uploads {
        missing.push("take a song to work from");
    }
    missing
}

fn read_caps(v: &Value) -> Option<Caps> {
    let tasks = v
        .get("tasks")?
        .as_array()?
        .iter()
        .filter_map(|t| t.as_str().map(str::to_string))
        .collect();
    Some(Caps {
        tasks,
        uploads: v.get("uploads").and_then(Value::as_bool).unwrap_or(true),
    })
}

/// One of the old fields, as the Media section still holds it (the
/// section map no longer names them).
fn legacy(db: &InstanceDb, key: &str) -> String {
    get_section_value(db, SettingsSection::Media)
        .ok()
        .flatten()
        .and_then(|media| media.get(key).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

/// The one model the old fields describe, or none for None.
fn legacy_entry(db: &InstanceDb) -> Option<Entry> {
    let kind = legacy(db, "musicBackendKind");
    let ace = kind == ACE_SERVER;
    if !ace && kind != TOOLCHEST {
        return None;
    }
    let (url, model) = if ace {
        ("musicAceBaseUrl", "musicAceModel")
    } else {
        ("musicToolchestBaseUrl", "musicToolchestModelId")
    };
    let model = legacy(db, model).trim().to_string();
    Some(Entry {
        id: "legacy".into(),
        // `defaultMusicName`.
        name: match (model.is_empty(), ace) {
            (false, _) => model.clone(),
            (true, true) => ACE_SERVER.to_string(),
            (true, false) => "Music model".to_string(),
        },
        backend: kind,
        url: legacy(db, url).trim().to_string(),
        key_id: if ace {
            String::new()
        } else {
            legacy(db, "musicToolchestApiKeyId")
        },
        model,
        disabled: false,
        caps: None,
    })
}

/// Every music model in Settings, in the user's order, turned off or not.
pub fn read_entries(db: &InstanceDb) -> Vec<Entry> {
    let Some(saved) = setting(db, "musicModels").filter(Value::is_array) else {
        return legacy_entry(db).into_iter().collect();
    };
    let text = |entry: &Value, key: &str| trimmed(entry.get(key)).to_string();
    saved
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| Entry {
            id: text(entry, "id"),
            name: text(entry, "name"),
            backend: text(entry, "backend"),
            url: text(entry, "url"),
            key_id: text(entry, "keyId"),
            model: text(entry, "model"),
            disabled: entry.get("disabled").and_then(Value::as_bool) == Some(true),
            caps: entry.get("caps").and_then(read_caps),
        })
        .collect()
}

/// The music models that are on, in order.
pub fn entries_on(db: &InstanceDb) -> Vec<Entry> {
    read_entries(db)
        .into_iter()
        .filter(|e| !e.disabled)
        .collect()
}

/// Whether a backend kind makes songs here, with no window.
pub fn runs_here(backend: &str) -> bool {
    backend == TOOLCHEST || backend == ACE_SERVER
}

/// The backends of the music models that are on.
pub fn backends_on(db: &InstanceDb) -> Vec<String> {
    entries_on(db).into_iter().map(|e| e.backend).collect()
}

/// Where a chosen model's songs are made.
#[derive(Clone, Debug)]
pub enum Place {
    Toolchest { server: Server, model: String },
    Ace(AceServer),
}

impl Place {
    /// "llama-toolchest at compute2:3000", for the answer.
    pub fn served_by(&self) -> String {
        match self {
            Place::Toolchest { server, .. } => super::music::served_by(server),
            Place::Ace(server) => super::music_ace::served_by(server),
        }
    }
}

/// `entry`'s server, with its key read.
pub async fn place_of(db: &InstanceDb, entry: &Entry) -> Place {
    if entry.backend == ACE_SERVER {
        return Place::Ace(AceServer {
            base_url: entry.url.trim_end_matches('/').to_string(),
            model: entry.model.clone(),
            tools: super::job_media::video_overrides(db),
        });
    }
    Place::Toolchest {
        server: Server {
            base_url: entry.url.clone(),
            api_key: api_key(db, &entry.key_id).await.unwrap_or_default(),
        },
        model: entry.model.clone(),
    }
}

/// Ask `place` what its model can do now, or why it can't be used.
pub async fn caps_of(place: &Place) -> Result<Caps, String> {
    match place {
        Place::Toolchest { server, model } => {
            let ready = ready_instance(server, model).await?;
            Ok(Caps {
                tasks: ready.tasks,
                uploads: ready.takes_songs,
            })
        }
        Place::Ace(server) => Ok(Caps {
            tasks: ready_tasks(server).await?,
            uploads: true,
        }),
    }
}

/// The entry worth asking for `need`, in order: those known to be able,
/// then those no probe has answered for.
fn candidates(on: &[Entry], need: Need) -> Vec<Entry> {
    let able = on
        .iter()
        .filter(|e| e.caps.as_ref().is_some_and(|c| cant_do(c, need).is_empty()));
    let unknown = on.iter().filter(|e| e.caps.is_none());
    able.chain(unknown)
        .filter(|e| runs_here(&e.backend))
        .cloned()
        .collect()
}

fn cant(missing: &[&str]) -> String {
    format!("can't {}", missing.join(" or "))
}

/// The hint for a stem task no model runs: what it takes.
fn stem_hint(need: Need) -> &'static str {
    if ["lego", "extract", "complete"].contains(&need.task) {
        " It needs a base model, such as ACE-Step 1.5 XL base."
    } else {
        ""
    }
}

/// Why every model in `known` can't do `need` (`noneCanSay`).
fn none_can_say(need: Need, known: &[(Entry, Caps)]) -> String {
    let each: Vec<Vec<&str>> = known.iter().map(|(_, c)| cant_do(c, need)).collect();
    let nobody = each
        .first()
        .into_iter()
        .flatten()
        .find(|m| each.iter().all(|list| list.contains(m)));
    if let Some(m) = nobody {
        return format!(
            "None of the music models in {SECTION} can {m}.{}",
            stem_hint(need)
        );
    }
    let says: Vec<String> = known
        .iter()
        .zip(&each)
        .map(|((e, _), missing)| format!("{} {}", e.name, cant(missing)))
        .collect();
    format!(
        "None of the music models in {SECTION} can do all of that: {}.",
        says.join("; ")
    )
}

/// The model `name` names, ready and able, or why not.
async fn pick_named(
    db: &InstanceDb,
    on: &[Entry],
    name: &str,
    need: Need<'_>,
) -> Result<(Entry, Place), String> {
    let Some(entry) = on.iter().find(|e| e.name == name) else {
        let names: Vec<&str> = on.iter().map(|e| e.name.as_str()).collect();
        return Err(format!(
            "There is no music model called {name}. The models are: {}.",
            names.join(", ")
        ));
    };
    if !runs_here(&entry.backend) {
        return Err(format!("{} runs only in the Haruspex window.", entry.name));
    }
    let place = place_of(db, entry).await;
    let caps = caps_of(&place).await?;
    let missing = cant_do(&caps, need);
    if !missing.is_empty() {
        return Err(format!("{} {}.", entry.name, cant(&missing)));
    }
    Ok((entry.clone(), place))
}

/// The model that makes a song needing `need`: `named`, or the first that
/// can (`routeMusic`). The not-set-up sentence for an empty list, what is
/// missing when every model answered and none can, or each model's reason.
pub async fn pick(
    db: &InstanceDb,
    need: Need<'_>,
    named: Option<&str>,
) -> Result<(Entry, Place), String> {
    let on = entries_on(db);
    if on.is_empty() {
        return Err(format!(
            "Music generation is not set up. The user can add a music model in {SECTION}."
        ));
    }
    if let Some(name) = named.map(str::trim).filter(|n| !n.is_empty()) {
        return pick_named(db, &on, name, need).await;
    }
    let mut unable: Vec<(Entry, Caps)> = Vec::new();
    let mut reasons: Vec<String> = Vec::new();
    for entry in candidates(&on, need) {
        let place = place_of(db, &entry).await;
        match caps_of(&place).await {
            Ok(caps) if cant_do(&caps, need).is_empty() => return Ok((entry, place)),
            Ok(caps) => {
                reasons.push(format!("{}: {}", entry.name, cant(&cant_do(&caps, need))));
                unable.push((entry, caps));
            }
            Err(e) => reasons.push(format!("{}: {}", entry.name, e.trim_end_matches('.'))),
        }
    }
    // Known unable ones were never asked; they still say why.
    for entry in &on {
        if let Some(caps) = &entry.caps {
            let missing = cant_do(caps, need);
            if !missing.is_empty() && !unable.iter().any(|(e, _)| e.id == entry.id) {
                reasons.push(format!("{}: {}", entry.name, cant(&missing)));
                unable.push((entry.clone(), caps.clone()));
            }
        }
    }
    if unable.len() == on.len() {
        return Err(none_can_say(need, &unable));
    }
    Err(format!(
        "No music model could make it: {}.",
        reasons.join("; ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::settings::{put_section_value, SettingsSection};
    use serde_json::json;

    fn db_with(media: Value) -> ((), InstanceDb) {
        let db = InstanceDb::open_in_memory();
        put_section_value(&db, SettingsSection::Media, &media).unwrap();
        ((), db)
    }

    fn caps(tasks: &[&str], uploads: bool) -> Value {
        json!({ "tasks": tasks, "uploads": uploads })
    }

    #[test]
    fn the_list_is_read_in_order_with_what_each_can_do() {
        let (_dir, db) = db_with(json!({ "musicModels": [
            { "id": "a", "name": "acemusic", "backend": "llama-toolchest", "url": "http://box:3000",
              "keyId": "k1", "model": "acemusic", "caps": caps(&["text2music", "cover"], false) },
            { "id": "b", "name": "xl", "backend": "ace-server", "url": "http://box:8083",
              "keyId": null, "model": "", "disabled": true, "caps": null }
        ]}));
        let all = read_entries(&db);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].key_id, "k1");
        assert_eq!(
            all[0].caps,
            Some(Caps {
                tasks: vec!["text2music".into(), "cover".into()],
                uploads: false
            })
        );
        assert!(all[1].disabled && all[1].caps.is_none());
        assert_eq!(backends_on(&db), vec!["llama-toolchest".to_string()]);
    }

    #[test]
    fn a_blob_from_before_the_list_is_its_one_model() {
        let (_dir, db) = db_with(json!({
            "musicBackendKind": "ace-server",
            "musicAceBaseUrl": "http://box:8083/",
            "musicAceModel": "",
            "musicToolchestApiKeyId": "k1"
        }));
        let all = read_entries(&db);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].backend, "ace-server");
        assert_eq!(all[0].name, "ace-server");
        assert_eq!(all[0].key_id, "");
        let (_dir, db) = db_with(json!({ "musicBackendKind": "none" }));
        assert!(read_entries(&db).is_empty());
        // Once the list is saved, the old fields are not read.
        let (_dir, db) = db_with(json!({ "musicBackendKind": "ace-server", "musicModels": [] }));
        assert!(read_entries(&db).is_empty());
    }

    #[test]
    fn what_a_model_cant_do_is_said_in_the_tools_words() {
        let ace_music = Caps {
            tasks: vec!["text2music".into(), "cover".into()],
            uploads: false,
        };
        assert!(cant_do(&ace_music, Need::new_song(false)).is_empty());
        assert_eq!(
            cant_do(&ace_music, Need::new_song(true)),
            vec!["take a song to work from"]
        );
        assert_eq!(
            cant_do(
                &ace_music,
                Need {
                    task: "repaint",
                    uploads: true
                }
            ),
            vec!["redo or extend a song", "take a song to work from"]
        );
    }

    #[tokio::test]
    async fn every_model_known_to_be_unable_is_refused_without_asking_a_server() {
        let (_dir, db) = db_with(json!({ "musicModels": [
            { "id": "a", "name": "acemusic", "backend": "llama-toolchest", "url": "http://127.0.0.1:9",
              "model": "acemusic", "caps": caps(&["text2music", "cover"], false) },
            { "id": "b", "name": "turbo", "backend": "ace-server", "url": "http://127.0.0.1:9",
              "model": "", "caps": caps(&["text2music", "cover", "repaint"], true) }
        ]}));
        let err = pick(
            &db,
            Need {
                task: "lego",
                uploads: true,
            },
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(
            err,
            "None of the music models in Settings → Music generation can add an instrument. \
             It needs a base model, such as ACE-Step 1.5 XL base."
        );
        let err = pick(&db, Need::new_song(false), Some("nope"))
            .await
            .unwrap_err();
        assert_eq!(
            err,
            "There is no music model called nope. The models are: acemusic, turbo."
        );
    }

    #[tokio::test]
    async fn no_models_is_the_not_set_up_sentence() {
        let (_dir, db) = db_with(json!({ "musicModels": [] }));
        let err = pick(&db, Need::new_song(false), None).await.unwrap_err();
        assert!(err.starts_with("Music generation is not set up."));
    }
}
