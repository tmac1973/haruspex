//! Which model a tool uses, of the ones Settings keeps for a kind that runs
//! only on llama-toolchest: sound effects, 3D models and rigging. Each list
//! holds entries of the same shape (`src/lib/generation/entry.ts`), and a
//! call goes to the one it names, or else the first, in the user's order,
//! whose server answers.

use haruspex_core::db::InstanceDb;
use serde_json::Value;

use super::music::{call_error, CallError, Server};
use super::toolchest_job::{MODELS_ROUTE, TOOLCHEST};
use super::{api_key, saved_entries, setting, trimmed};

/// One kind of model, and the words its messages use.
pub struct Kind {
    /// The setting that lists its models.
    pub setting: &'static str,
    /// Where they are set.
    pub section: &'static str,
    /// What one is called: a "sound" model.
    pub noun: &'static str,
    /// Its `meta.kind` in `/v1/models`.
    pub listed: &'static str,
}

/// One model on one server, as Settings keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub backend: String,
    pub url: String,
    pub key_id: String,
    pub model: String,
    pub disabled: bool,
}

/// The model chosen for a call, its server, and the instance's own entry in
/// `/v1/models`.
#[derive(Clone, Debug)]
pub struct Picked {
    pub entry: Entry,
    pub server: Server,
    pub instance: Value,
}

/// Every model in a saved list, in the user's order, turned off or not.
pub fn read_entries(saved: Option<&Value>) -> Vec<Entry> {
    saved_entries(saved)
        .map(|entry| Entry {
            id: entry.text("id"),
            name: entry.text("name"),
            backend: entry.text("backend"),
            url: entry.text("url"),
            key_id: entry.text("keyId"),
            model: entry.text("model"),
            disabled: entry.disabled(),
        })
        .collect()
}

/// The server an entry is on, with its key.
pub async fn server_of(db: &InstanceDb, entry: &Entry) -> Server {
    Server {
        base_url: entry.url.trim_end_matches('/').to_string(),
        api_key: api_key(db, &entry.key_id).await.unwrap_or_default(),
    }
}

/// One JSON call to `server`.
pub async fn call(
    server: &Server,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, CallError> {
    crate::toolchest::toolchest_json(server.request(method, path, body))
        .await
        .map_err(|e| call_error(e, path))
}

impl Kind {
    /// The models of this kind that are on, in order.
    pub fn entries_on(&self, db: &InstanceDb) -> Vec<Entry> {
        read_entries(setting(db, self.setting).as_ref())
            .into_iter()
            .filter(|e| !e.disabled && e.backend == TOOLCHEST)
            .collect()
    }

    /// The instances of this kind a `/v1/models` answer lists.
    fn instances<'a>(&self, listed: &'a Value) -> Vec<&'a Value> {
        listed
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|m| {
                m.get("owned_by").and_then(Value::as_str) == Some(TOOLCHEST)
                    && m.pointer("/meta/kind").and_then(Value::as_str) == Some(self.listed)
            })
            .collect()
    }

    /// The instance `chosen` names among `listed` (by id or model set), or
    /// the only one when none is chosen; or why there is none to use.
    pub fn choose(&self, listed: &Value, chosen: &str, host: &str) -> Result<Value, String> {
        let Kind { section, noun, .. } = self;
        let all = self.instances(listed);
        let found = if chosen.is_empty() {
            match all.as_slice() {
                [only] => Some(*only),
                [] => return Err(format!("llama-toolchest on {host} has no {noun} models.")),
                _ => {
                    return Err(format!(
                        "No {noun} model is chosen, and {host} has several — {section}."
                    ))
                }
            }
        } else {
            all.iter()
                .find(|m| trimmed(m.get("id")) == chosen)
                .or_else(|| {
                    all.iter()
                        .find(|m| trimmed(m.pointer("/meta/model_set")) == chosen)
                })
                .copied()
        };
        let Some(m) = found else {
            return Err(format!("{chosen} is not on {host} any more — {section}."));
        };
        let state = trimmed(m.pointer("/meta/state"));
        if ["failed", "error", "disabled"].contains(&state) {
            return Err(format!(
                "{} is {state} — check it in llama-toolchest.",
                trimmed(m.get("id"))
            ));
        }
        Ok(m.clone())
    }

    /// Ask `server` for its instance `chosen`, ready to take a job.
    pub async fn ready(&self, server: &Server, chosen: &str) -> Result<Value, String> {
        if server.base_url.is_empty() {
            return Err(format!(
                "No llama-toolchest server is set — {}.",
                self.section
            ));
        }
        let listed = call(server, "GET", MODELS_ROUTE, None)
            .await
            .map_err(CallError::message)?;
        self.choose(&listed, chosen, &server.host())
    }

    /// The model `named` names (by its name in Settings, or its model), or
    /// else the first that answers, in the user's order; or why none can be
    /// used.
    pub async fn pick(&self, db: &InstanceDb, named: Option<&str>) -> Result<Picked, String> {
        let Kind { section, noun, .. } = self;
        let on = self.entries_on(db);
        if on.is_empty() {
            return Err(format!("No {noun} model is set up — {section}."));
        }
        let candidates: Vec<Entry> = match named {
            Some(name) => {
                let lower = name.to_lowercase();
                let found: Vec<Entry> = on
                    .iter()
                    .filter(|e| e.name.to_lowercase() == lower || e.model.to_lowercase() == lower)
                    .cloned()
                    .collect();
                if found.is_empty() {
                    let names: Vec<&str> = on.iter().map(|e| e.name.as_str()).collect();
                    return Err(format!(
                        "There is no {noun} model called {name}. The ones in {section}: {}.",
                        names.join(", ")
                    ));
                }
                found
            }
            None => on,
        };
        let mut why = Vec::new();
        for entry in candidates {
            let server = server_of(db, &entry).await;
            match self.ready(&server, &entry.model).await {
                Ok(instance) => {
                    return Ok(Picked {
                        entry,
                        server,
                        instance,
                    })
                }
                Err(e) => why.push(format!("{}: {e}", entry.name)),
            }
        }
        Err(format!("No {noun} model could be used. {}", why.join(" ")))
    }
}
