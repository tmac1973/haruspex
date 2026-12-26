//! GitHub reads and writes for the GitHub requests job, with no model: the
//! catalog's GitHub MCP server, called through the host's MCP bridge, as the
//! window's `github/requests.ts` and `github/mcp.ts` do. Tool names,
//! arguments and reply shapes are github-mcp-server v1.12.0's; the hosted
//! server, a newer one, wraps some replies, and both are read.

use std::sync::Arc;

use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::db::InstanceDb;
use crate::settings::get_section_value;
use crate::settings::SettingsSection;
use crate::tools::mcp::{McpRound, McpToolBridge};

use super::trigger::{is_haruspex_comment, parse_post, post_marker, MARKER};

/// The catalog id of GitHub (sign in), the hosted server.
pub const GITHUB_HOSTED_ENTRY: &str = "github-hosted";
/// The longest comment GitHub takes.
pub const MAX_BODY_CHARS: usize = 65_536;

const ISSUE_PAGE: u64 = 50;
const ISSUE_PAGES: usize = 20;
const COMMENT_PAGE: usize = 100;
const COMMENT_PAGES: usize = 30;

/// The configured GitHub MCP server, from Settings → MCP servers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubServer {
    pub id: String,
    pub enabled: bool,
}

/// The configured GitHub server: the token-based catalog one (`github`) or
/// the hosted sign-in one (`github-hosted`). An enabled one wins; between
/// two enabled, or two disabled, the token one does (`githubServer`).
pub fn github_server(db: &InstanceDb) -> Option<GitHubServer> {
    let section = get_section_value(db, SettingsSection::Integrations)
        .ok()
        .flatten()?;
    github_server_in(section.pointer("/integrations/mcp/servers")?.as_array()?)
}

/// The GitHub server `user_id` may use (`access::servers_json_for`): their
/// own first, since it is their own account, then a shared one.
pub fn github_server_for(
    db: &InstanceDb,
    user_id: Option<&str>,
    user: &crate::db::UserDb,
) -> Option<GitHubServer> {
    use crate::tools::mcp::access;
    let mut servers = access::own_servers_json(db, user);
    if !access::shared_only(db, user_id) {
        servers.clear();
    }
    servers.extend(access::servers_json_for(db, user_id, user));
    github_server_in(&servers)
}

/// [`github_server`], of `servers`.
fn github_server_in(servers: &[Value]) -> Option<GitHubServer> {
    let find = |kind: &str, entry: &str| {
        servers.iter().find_map(|s| {
            let source = s.get("source")?;
            if source.get("kind")?.as_str()? != kind || source.get("entryId")?.as_str()? != entry {
                return None;
            }
            Some(GitHubServer {
                id: s.get("id")?.as_str()?.to_string(),
                enabled: s.get("enabled").and_then(Value::as_bool).unwrap_or(false),
            })
        })
    };
    let token = find("catalog", "github");
    let hosted = find("remote", GITHUB_HOSTED_ENTRY);
    if token.as_ref().is_some_and(|s| s.enabled) {
        return token;
    }
    if hosted.as_ref().is_some_and(|s| s.enabled) {
        return hosted;
    }
    token.or(hosted)
}

/// The GitHub server `scope`'s job may call, or why it can't be called
/// now. On a server with users, someone who isn't an admin may call their
/// own, or one an admin shared ([`github_server_for`]); an unshared one is
/// the admin's GitHub account.
pub fn connect(
    db: &InstanceDb,
    bridge: Option<Arc<dyn McpToolBridge>>,
    scope: &crate::scope::UserScope,
) -> Result<GitHub, &'static str> {
    let Some(server) = github_server_for(db, scope.user_id(), &scope.db) else {
        if github_server(db).is_some() {
            return Err(
                "Add your own GitHub, or ask an admin to share theirs, in Settings → MCP servers.",
            );
        }
        return Err("Add GitHub in Settings → MCP servers.");
    };
    if !server.enabled {
        return Err("Turn on GitHub in Settings → MCP servers.");
    }
    match bridge {
        Some(bridge) if bridge.server_connected(&server.id) => Ok(GitHub {
            bridge,
            server_id: server.id,
        }),
        _ => Err("Start GitHub in Settings → MCP servers."),
    }
}

/// An open issue changed since a poll's cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedIssue {
    pub number: i64,
    pub title: String,
    pub updated_at: i64,
    /// Always false: `list_issues` returns issues only. Kept for triage.
    pub is_pull_request: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadComment {
    pub id: i64,
    pub author: String,
    pub body: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub url: String,
    /// One of Haruspex's own comments (it carries a `<!-- haruspex` marker).
    pub is_haruspex: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub number: i64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub labels: Vec<String>,
    pub url: String,
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueThread {
    pub issue: Issue,
    /// Oldest first.
    pub comments: Vec<ThreadComment>,
}

/// A posted comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Posted {
    pub id: i64,
    pub url: String,
}

#[derive(Deserialize, Default)]
struct MinimalUser {
    login: Option<String>,
}

#[derive(Deserialize)]
struct RawComment {
    id: Option<Value>,
    body: Option<String>,
    html_url: Option<String>,
    user: Option<MinimalUser>,
    created_at: Option<String>,
    updated_at: Option<String>,
}

/// ms since the epoch from an RFC 3339 time; 0 when it is missing.
fn ms(time: Option<&str>) -> i64 {
    time.and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.timestamp_millis())
        .unwrap_or(0)
}

fn iso(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn split(repo: &str) -> (&str, &str) {
    repo.split_once('/').unwrap_or((repo, ""))
}

/// A comment's numeric id: `id`, or the `#issuecomment-<id>` in its URL.
fn comment_id(id: Option<&Value>, url: Option<&str>) -> Option<i64> {
    if let Some(n) = id.and_then(Value::as_i64).filter(|n| *n > 0) {
        return Some(n);
    }
    let digits = url?.rsplit_once("#issuecomment-")?.1;
    digits.parse().ok()
}

/// Comments from a `get_comments` reply, oldest first; ones with no id are dropped.
fn comments_from(raw: Vec<RawComment>) -> Vec<ThreadComment> {
    let mut out: Vec<ThreadComment> = raw
        .into_iter()
        .filter_map(|c| {
            let id = comment_id(c.id.as_ref(), c.html_url.as_deref())?;
            let body = c.body.unwrap_or_default();
            let created_at = ms(c.created_at.as_deref());
            let updated = ms(c.updated_at.as_deref());
            Some(ThreadComment {
                id,
                author: c.user.and_then(|u| u.login).unwrap_or_default(),
                is_haruspex: is_haruspex_comment(&body),
                body,
                created_at,
                updated_at: if updated == 0 { created_at } else { updated },
                url: c.html_url.unwrap_or_default(),
            })
        })
        .collect();
    out.sort_by_key(|c| (c.created_at, c.id));
    out
}

/// What every Haruspex comment starts with.
pub fn post_body(body: &str, nonce: &str) -> String {
    format!("{MARKER}\n{}\n**Haruspex**\n\n{body}", post_marker(nonce))
}

/// The GitHub server, ready to call.
pub struct GitHub {
    bridge: Arc<dyn McpToolBridge>,
    server_id: String,
}

impl GitHub {
    /// One tool call, its reply's text. Errs on a tool error or a question.
    async fn call_text(&self, name: &str, args: Value) -> Result<String, String> {
        let round = self
            .bridge
            .call_round(&self.server_id, name, args, None, None, false)
            .await?;
        let McpRound::Complete {
            content, is_error, ..
        } = round
        else {
            return Err("GitHub asked for input; open it from a chat instead.".into());
        };
        let text: String = content
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default();
        if is_error {
            return Err(if text.is_empty() {
                "GitHub returned an error.".into()
            } else {
                text
            });
        }
        Ok(text)
    }

    async fn call(&self, name: &str, args: Value) -> Result<Value, String> {
        let text = self.call_text(name, args).await?;
        serde_json::from_str(&text).map_err(|e| format!("GitHub's {name} reply didn't parse: {e}"))
    }

    /// The GitHub token owner's login.
    pub async fn owner_login(&self) -> Result<String, String> {
        self.call("get_me", json!({}))
            .await?
            .get("login")
            .and_then(Value::as_str)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .ok_or_else(|| "GitHub did not say who the token belongs to.".into())
    }

    /// Whether any open issue in the repo was updated at or after `since`
    /// (ms): one `list_issues` call for one issue, for the poll.
    pub async fn has_changed_issue(&self, repo: &str, since: i64) -> Result<bool, String> {
        let (owner, name) = split(repo);
        let reply = self
            .call(
                "list_issues",
                json!({
                    "owner": owner,
                    "repo": name,
                    "state": "OPEN",
                    "since": iso(since),
                    "orderBy": "UPDATED_AT",
                    "direction": "DESC",
                    "perPage": 1,
                }),
            )
            .await?;
        Ok(reply
            .get("issues")
            .and_then(Value::as_array)
            .and_then(|issues| issues.first())
            .is_some_and(|i| ms(i.get("updated_at").and_then(Value::as_str)) >= since))
    }

    /// The repo's open issues updated at or after `since` (ms), newest first.
    pub async fn changed_issues(
        &self,
        repo: &str,
        since: i64,
    ) -> Result<Vec<ChangedIssue>, String> {
        let (owner, name) = split(repo);
        let mut out = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..ISSUE_PAGES {
            let mut args = json!({
                "owner": owner,
                "repo": name,
                "state": "OPEN",
                "since": iso(since),
                "orderBy": "UPDATED_AT",
                "direction": "DESC",
                "perPage": ISSUE_PAGE,
            });
            if let Some(a) = &after {
                args["after"] = json!(a);
            }
            let reply = self.call("list_issues", args).await?;
            let mut older = false;
            for i in reply
                .get("issues")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let updated_at = ms(i.get("updated_at").and_then(Value::as_str));
                if updated_at < since {
                    older = true;
                    break;
                }
                let Some(number) = i.get("number").and_then(Value::as_i64) else {
                    continue;
                };
                out.push(ChangedIssue {
                    number,
                    title: i
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .into(),
                    updated_at,
                    is_pull_request: false,
                });
            }
            let page = reply.get("pageInfo");
            after = page
                .and_then(|p| p.get("endCursor"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from);
            let more = page
                .and_then(|p| p.get("hasNextPage"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if older || !more || after.is_none() {
                break;
            }
        }
        Ok(out)
    }

    async fn all_comments(&self, repo: &str, number: i64) -> Result<Vec<ThreadComment>, String> {
        let (owner, name) = split(repo);
        let mut raw = Vec::new();
        for page in 1..=COMMENT_PAGES {
            let reply = self
                .call(
                    "issue_read",
                    json!({
                        "method": "get_comments",
                        "owner": owner,
                        "repo": name,
                        "issue_number": number,
                        "page": page,
                        "perPage": COMMENT_PAGE,
                    }),
                )
                .await?;
            // A bare array from v1.12.0, `{ comments, method }` from the hosted server.
            let list = match reply {
                Value::Array(a) => a,
                Value::Object(mut o) => match o.remove("comments") {
                    Some(Value::Array(a)) => a,
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            };
            let n = list.len();
            raw.extend(
                list.into_iter()
                    .filter_map(|c| serde_json::from_value::<RawComment>(c).ok()),
            );
            if n < COMMENT_PAGE {
                break;
            }
        }
        Ok(comments_from(raw))
    }

    /// An issue and every comment on it.
    pub async fn issue_thread(&self, repo: &str, number: i64) -> Result<IssueThread, String> {
        let (owner, name) = split(repo);
        let mut reply = self
            .call(
                "issue_read",
                json!({ "method": "get", "owner": owner, "repo": name, "issue_number": number }),
            )
            .await?;
        // The hosted server wraps it as `{ issue, method }`.
        if reply.get("issue").is_some_and(Value::is_object) {
            reply = reply["issue"].take();
        }
        let text = |k: &str| {
            reply
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let labels = reply
            .get("labels")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(|x| {
                        x.as_str()
                            .or_else(|| x.get("name").and_then(Value::as_str))
                            .map(String::from)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let url = text("html_url");
        let issue = Issue {
            number: reply
                .get("number")
                .and_then(Value::as_i64)
                .unwrap_or(number),
            title: text("title"),
            body: text("body"),
            author: reply
                .pointer("/user/login")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .into(),
            labels,
            url: if url.is_empty() {
                format!("https://github.com/{repo}/issues/{number}")
            } else {
                url
            },
            state: text("state"),
        };
        Ok(IssueThread {
            issue,
            comments: self.all_comments(repo, number).await?,
        })
    }

    /// Post a comment. The caller makes and stores `nonce` first, so a retry
    /// can ask [`Self::find_post`] whether this one landed.
    pub async fn post_comment(
        &self,
        repo: &str,
        number: i64,
        body: &str,
        nonce: &str,
    ) -> Result<Posted, String> {
        let full = post_body(body, nonce);
        let len = full.encode_utf16().count();
        if len > MAX_BODY_CHARS {
            return Err(format!(
                "The comment is {len} characters; GitHub takes {MAX_BODY_CHARS}."
            ));
        }
        let (owner, name) = split(repo);
        let reply = self
            .call(
                "add_issue_comment",
                json!({ "owner": owner, "repo": name, "issue_number": number, "body": full }),
            )
            .await?;
        let id = match reply.get("id") {
            Some(Value::String(s)) => s.parse::<i64>().ok(),
            Some(v) => v.as_i64(),
            None => None,
        }
        .filter(|n| *n > 0);
        let url = reply
            .get("url")
            .and_then(Value::as_str)
            .filter(|u| !u.is_empty());
        if let (Some(id), Some(url)) = (id, url) {
            return Ok(Posted {
                id,
                url: url.into(),
            });
        }
        match self.find_post(repo, number, nonce).await? {
            Some(c) => Ok(Posted {
                id: c.id,
                url: c.url,
            }),
            None => Err("GitHub took the comment but did not say where it is.".into()),
        }
    }

    /// The comment on the issue that carries this post nonce.
    pub async fn find_post(
        &self,
        repo: &str,
        number: i64,
        nonce: &str,
    ) -> Result<Option<ThreadComment>, String> {
        Ok(self
            .all_comments(repo, number)
            .await?
            .into_iter()
            .find(|c| parse_post(&c.body).as_deref() == Some(nonce)))
    }
}

/// A pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRef {
    pub number: i64,
    pub url: String,
}

/// Where a pull request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullState {
    Open,
    Closed,
    Merged,
}

/// A pull request's number from its URL.
fn pull_number_of(url: &str) -> Option<i64> {
    let rest = url.split_once("/pull/")?.1;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = rest[digits.len()..].chars().next();
    if digits.is_empty() || after.is_some_and(|c| !matches!(c, '/' | '?' | '#')) {
        return None;
    }
    digits.parse().ok()
}

impl GitHub {
    /// Open a draft pull request from `head` (a branch in `repo`) into
    /// `base`. When one for that branch is already open, that one.
    pub async fn open_draft_pr(
        &self,
        repo: &str,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<PullRef, String> {
        let (owner, name) = split(repo);
        let reply = self
            .call(
                "create_pull_request",
                json!({
                    "owner": owner,
                    "repo": name,
                    "title": title,
                    "body": body,
                    "head": head,
                    "base": base,
                    "draft": true,
                    "maintainer_can_modify": false,
                }),
            )
            .await;
        let reply = match reply {
            Ok(r) => r,
            Err(e) if e.to_lowercase().contains("already exists") => {
                return self.find_pr_for_branch(repo, head).await?.ok_or(e);
            }
            Err(e) => return Err(e),
        };
        let url = reply.get("url").and_then(Value::as_str).unwrap_or_default();
        match pull_number_of(url) {
            Some(number) => Ok(PullRef {
                number,
                url: url.into(),
            }),
            // A server whose reply is shaped differently still opened it.
            None => self.find_pr_for_branch(repo, head).await?.ok_or_else(|| {
                "GitHub opened the pull request but did not say where it is.".into()
            }),
        }
    }

    /// The open pull request whose head is `branch` in `repo`.
    pub async fn find_pr_for_branch(
        &self,
        repo: &str,
        branch: &str,
    ) -> Result<Option<PullRef>, String> {
        let (owner, name) = split(repo);
        let pulls = self
            .call(
                "list_pull_requests",
                json!({
                    "owner": owner,
                    "repo": name,
                    "head": format!("{owner}:{branch}"),
                    "state": "open",
                    "perPage": 10,
                }),
            )
            .await?;
        Ok(pulls.as_array().and_then(|list| {
            list.iter().find_map(|p| {
                Some(PullRef {
                    number: p.get("number")?.as_i64()?,
                    url: p
                        .get("html_url")?
                        .as_str()
                        .filter(|u| !u.is_empty())?
                        .into(),
                })
            })
        }))
    }

    pub async fn pull_request_state(&self, repo: &str, number: i64) -> Result<PullState, String> {
        let (owner, name) = split(repo);
        let pr = self
            .call(
                "pull_request_read",
                json!({ "method": "get", "owner": owner, "repo": name, "pullNumber": number }),
            )
            .await?;
        Ok(if pr.get("merged").and_then(Value::as_bool) == Some(true) {
            PullState::Merged
        } else if pr.get("state").and_then(Value::as_str) == Some("closed") {
            PullState::Closed
        } else {
            PullState::Open
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_id_comes_from_its_url_when_the_reply_has_none() {
        assert_eq!(comment_id(Some(&json!(5)), None), Some(5));
        assert_eq!(
            comment_id(
                None,
                Some("https://github.com/o/r/issues/1#issuecomment-77")
            ),
            Some(77)
        );
        assert_eq!(comment_id(Some(&json!(0)), Some("x")), None);
    }

    #[test]
    fn comments_are_sorted_and_ours_are_marked() {
        let raw: Vec<RawComment> = serde_json::from_value(json!([
            { "id": 2, "body": "<!-- haruspex -->\nhi", "created_at": "2026-01-02T00:00:00Z", "user": { "login": "tim" } },
            { "id": 1, "body": "first", "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:05Z" },
            { "body": "no id" }
        ]))
        .unwrap();
        let c = comments_from(raw);
        assert_eq!(c.iter().map(|c| c.id).collect::<Vec<_>>(), vec![1, 2]);
        assert!(c[1].is_haruspex && !c[0].is_haruspex);
        assert_eq!(c[0].updated_at - c[0].created_at, 5_000);
        assert_eq!(c[1].updated_at, c[1].created_at);
        assert_eq!(c[1].author, "tim");
    }

    #[test]
    fn times_go_out_as_javascript_writes_them() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(ms(Some("1970-01-01T00:00:01Z")), 1_000);
        assert_eq!(ms(None), 0);
    }

    #[test]
    fn every_post_starts_with_the_markers() {
        let b = post_body("Findings", "n1");
        assert!(
            b.starts_with("<!-- haruspex -->\n<!-- haruspex post:n1 -->\n**Haruspex**\n\nFindings")
        );
    }

    #[test]
    fn a_pull_number_comes_from_its_url() {
        assert_eq!(pull_number_of("https://github.com/o/r/pull/12"), Some(12));
        assert_eq!(
            pull_number_of("https://github.com/o/r/pull/12/files"),
            Some(12)
        );
        assert_eq!(pull_number_of("https://github.com/o/r/pull/12x"), None);
        assert_eq!(pull_number_of("https://github.com/o/r/issues/12"), None);
    }
}
