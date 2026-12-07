//! MCP servers as tool families, for `load_tools`.
//!
//! A turn that defers its tools (Settings → General → Load tools when needed)
//! holds every MCP server back as a family of its own, named after the
//! server's label: `mcp-notion`, `mcp-github`. The prompt lists the families
//! the turn may load; `load_tools` returns their schemas, and from then on the
//! turn is sent them directly. Two servers with one label get `-2`, `-3`, in
//! the order of their ids, so a name never changes while both are connected.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::{McpToolBridge, MCP_TOOL_PREFIX};

/// The prefix of every MCP family's name.
pub const MCP_FAMILY_PREFIX: &str = "mcp-";

/// `label` as a family name: `mcp-` and its letters and digits, lowercased,
/// with a hyphen for each run of anything else. `server_id` stands in for a
/// label with none.
fn family_name(label: &str, server_id: &str) -> String {
    let mut slug = String::new();
    for c in label.chars() {
        if c.is_alphanumeric() {
            slug.extend(c.to_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        let short: String = server_id.chars().take(8).collect();
        format!("{MCP_FAMILY_PREFIX}{short}")
    } else {
        format!("{MCP_FAMILY_PREFIX}{slug}")
    }
}

/// Each server's family, by server id, from `(server id, label)` pairs.
pub fn families_by_server(servers: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut taken: HashSet<String> = HashSet::new();
    let mut out = BTreeMap::new();
    for (id, label) in servers {
        let base = family_name(label, id);
        let mut name = base.clone();
        let mut n = 2;
        while !taken.insert(name.clone()) {
            name = format!("{base}-{n}");
            n += 1;
        }
        out.insert(id.clone(), name);
    }
    out
}

/// The connected servers' families, by server id.
pub fn connected_families(bridge: &dyn McpToolBridge) -> BTreeMap<String, String> {
    let mut servers = BTreeMap::new();
    for def in bridge.list_tools_sync() {
        if let Some(info) = bridge.tool_info(&def.function.name) {
            servers.entry(info.server_id).or_insert(info.server_label);
        }
    }
    families_by_server(&servers)
}

/// The server id in an `mcp__<server>__<tool>` name.
pub fn server_of(name: &str) -> Option<&str> {
    let rest = name.strip_prefix(MCP_TOOL_PREFIX)?;
    let (server, tool) = rest.split_once("__")?;
    (!server.is_empty() && !tool.is_empty()).then_some(server)
}

/// The family of MCP tool `name`, while its server is connected.
pub fn family_of(families: &BTreeMap<String, String>, name: &str) -> Option<String> {
    families.get(server_of(name)?).cloned()
}

/// The families of the MCP tools in `names`, sorted: what a turn that may
/// use those tools lists for `load_tools`.
pub fn families_of<'a>(
    families: &BTreeMap<String, String>,
    names: impl IntoIterator<Item = &'a String>,
) -> Vec<String> {
    names
        .into_iter()
        .filter_map(|n| family_of(families, n))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn servers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(id, label)| (id.to_string(), label.to_string()))
            .collect()
    }

    #[test]
    fn a_family_is_named_after_its_servers_label() {
        assert_eq!(family_name("Notion", "x"), "mcp-notion");
        assert_eq!(
            family_name("Browser (Playwright)", "x"),
            "mcp-browser-playwright"
        );
        assert_eq!(
            family_name("  GitHub — sign in ", "x"),
            "mcp-github-sign-in"
        );
        assert_eq!(family_name("—", "045aadb1-8a89"), "mcp-045aadb1");
    }

    #[test]
    fn two_servers_with_one_label_get_numbered_in_id_order() {
        let fams = families_by_server(&servers(&[
            ("b", "GitHub"),
            ("a", "GitHub"),
            ("c", "Notion"),
        ]));
        assert_eq!(fams["a"], "mcp-github");
        assert_eq!(fams["b"], "mcp-github-2");
        assert_eq!(fams["c"], "mcp-notion");
    }

    #[test]
    fn a_tools_family_comes_from_its_server_id() {
        let fams = families_by_server(&servers(&[("srv1", "Notion"), ("srv2", "Linear")]));
        assert_eq!(
            family_of(&fams, "mcp__srv1__search").as_deref(),
            Some("mcp-notion")
        );
        assert_eq!(
            family_of(&fams, "mcp__srv1__read__file").as_deref(),
            Some("mcp-notion")
        );
        assert_eq!(family_of(&fams, "mcp__gone__x"), None);
        assert_eq!(family_of(&fams, "web_search"), None);
        let names = [
            "mcp__srv2__a",
            "mcp__srv1__b",
            "mcp__srv2__c",
            "fs_read_text",
        ]
        .map(String::from);
        assert_eq!(families_of(&fams, &names), ["mcp-linear", "mcp-notion"]);
    }
}
