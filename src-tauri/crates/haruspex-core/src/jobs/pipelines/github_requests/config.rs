//! GitHub requests' settings, as the pipeline reads them (`config.ts`).

use serde_json::Value;

pub const DEFAULT_DAILY_LIMIT: i64 = 5;

/// One watched repo and the user's checkout of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoCheckout {
    /// `owner/name`.
    pub repo: String,
    /// A local clone whose `origin` is `repo`.
    pub checkout: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubRequestsConfig {
    pub repos: Vec<RepoCheckout>,
    /// Most requests acted on a day; `None` is no limit.
    pub daily_limit: Option<i64>,
}

/// The config stored on a job; anything missing or malformed takes its default.
pub fn parse_config(type_config: &Value) -> GitHubRequestsConfig {
    let repos = type_config
        .get("repos")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|r| {
                    Some(RepoCheckout {
                        repo: r.get("repo")?.as_str()?.to_string(),
                        checkout: r.get("checkout")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let daily_limit = match type_config.get("dailyLimit") {
        Some(Value::Null) => None,
        Some(v) => match v.as_f64() {
            Some(n) if n > 0.0 => Some(n.floor() as i64),
            _ => Some(DEFAULT_DAILY_LIMIT),
        },
        None => Some(DEFAULT_DAILY_LIMIT),
    };
    GitHubRequestsConfig { repos, daily_limit }
}

impl GitHubRequestsConfig {
    /// The repos with a name, trimmed. Blank rows are the editor's, not the job's.
    pub fn listed(&self) -> Vec<RepoCheckout> {
        self.repos
            .iter()
            .map(|r| RepoCheckout {
                repo: r.repo.trim().to_string(),
                checkout: r.checkout.trim().to_string(),
            })
            .filter(|r| !r.repo.is_empty() || !r.checkout.is_empty())
            .collect()
    }

    /// The checkout for `repo` (case doesn't matter, as on GitHub).
    pub fn checkout_for(&self, repo: &str) -> Option<String> {
        self.listed()
            .into_iter()
            .find(|r| r.repo.eq_ignore_ascii_case(repo))
            .map(|r| r.checkout)
            .filter(|c| !c.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_config_reads_its_repos_and_limit() {
        let c = parse_config(&json!({
            "repos": [{ "repo": " o/r ", "checkout": "/src/r" }, { "repo": "", "checkout": "" }, 3],
            "dailyLimit": 2.7
        }));
        assert_eq!(c.daily_limit, Some(2));
        assert_eq!(c.listed().len(), 1);
        assert_eq!(c.checkout_for("O/R"), Some("/src/r".into()));
        assert_eq!(c.checkout_for("o/x"), None);
        assert_eq!(
            parse_config(&json!({ "dailyLimit": null })).daily_limit,
            None
        );
        assert_eq!(
            parse_config(&json!({ "dailyLimit": -1 })).daily_limit,
            Some(DEFAULT_DAILY_LIMIT)
        );
        assert_eq!(
            parse_config(&Value::Null).daily_limit,
            Some(DEFAULT_DAILY_LIMIT)
        );
    }
}
