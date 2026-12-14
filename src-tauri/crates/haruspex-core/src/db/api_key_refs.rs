//! Which jobs and Code sessions name a remote server or an API key, for
//! Settings → API keys' "Used by" line. Only ids and URLs: a key's value
//! never leaves the secret store.

use super::UserDb;
use serde::Serialize;

/// A job or Code session that runs on a remote server, with the key it names.
/// No key id means it uses the saved server's key.
#[derive(Clone, Debug, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyReference {
    /// `"job"` (chain stages are jobs too) or `"code_session"`.
    pub kind: String,
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub api_key_id: Option<String>,
}

/// A session's `backend` JSON (`BackendOverride`): its server and key id.
fn backend_refs(backend: &str) -> Option<(String, Option<String>)> {
    let v: serde_json::Value = serde_json::from_str(backend).ok()?;
    let url = v.get("baseUrl")?.as_str()?.trim();
    if url.is_empty() {
        return None;
    }
    let key = v
        .get("apiKeyId")
        .and_then(|k| k.as_str())
        .filter(|k| !k.is_empty())
        .map(str::to_string);
    Some((url.to_string(), key))
}

impl UserDb {
    /// Every job and Code session with its own remote server.
    pub fn api_key_references(&self) -> Result<Vec<ApiKeyReference>, String> {
        let conn = self.conn();
        let fail = |e: rusqlite::Error| format!("API key references failed: {e}");
        let mut out = Vec::new();

        let mut jobs = conn
            .prepare(
                "SELECT id, name, model_remote_base_url, model_remote_api_key_id FROM jobs
                 WHERE model_remote_base_url IS NOT NULL AND model_remote_base_url != ''
                 ORDER BY id",
            )
            .map_err(fail)?;
        let rows = jobs
            .query_map([], |row| {
                Ok(ApiKeyReference {
                    kind: "job".into(),
                    id: row.get::<_, i64>(0)?.to_string(),
                    name: row.get(1)?,
                    base_url: row.get(2)?,
                    api_key_id: row.get::<_, Option<String>>(3)?.filter(|k| !k.is_empty()),
                })
            })
            .map_err(fail)?;
        for row in rows {
            out.push(row.map_err(fail)?);
        }

        let mut sessions = conn
            .prepare(
                "SELECT id, title, backend FROM code_sessions
                 WHERE backend IS NOT NULL ORDER BY id",
            )
            .map_err(fail)?;
        let rows = sessions
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(fail)?;
        for row in rows {
            let (id, name, backend) = row.map_err(fail)?;
            if let Some((base_url, api_key_id)) = backend_refs(&backend) {
                out.push(ApiKeyReference {
                    kind: "code_session".into(),
                    id,
                    name,
                    base_url,
                    api_key_id,
                });
            }
        }
        Ok(out)
    }
}

/// What every one of `users` names: a key is the instance's, so its "Used
/// by" spans them.
pub fn api_key_references_of(users: &[UserDb]) -> Result<Vec<ApiKeyReference>, String> {
    let mut out = Vec::new();
    for user in users {
        out.extend(user.api_key_references()?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::backend_refs;

    #[test]
    fn reads_a_sessions_server_and_key() {
        assert_eq!(
            backend_refs(r#"{"baseUrl":"http://box:3000","apiKeyId":"k1","apiKey":"sk"}"#),
            Some(("http://box:3000".into(), Some("k1".into())))
        );
        assert_eq!(
            backend_refs(r#"{"baseUrl":"http://box:3000"}"#),
            Some(("http://box:3000".into(), None))
        );
        assert_eq!(backend_refs(r#"{"baseUrl":"  "}"#), None);
        assert_eq!(backend_refs("not json"), None);
    }
}
