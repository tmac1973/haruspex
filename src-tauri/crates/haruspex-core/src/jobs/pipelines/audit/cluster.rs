//! Cluster audit findings across the sample runs.
//!
//! Several runs usually report the same issue, with different wording and
//! line numbers. Findings are grouped so each distinct issue is verified once
//! and the report can say how many runs agreed.
//!
//! Location first: findings only merge within one file, and merge when their
//! line ranges overlap or sit next to each other, or when their titles are
//! alike (for file-level findings, and for runs that got the lines wrong).
//!
//! The Rust side of `src/lib/agent/jobs/types/audit/auditCluster.ts`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

/// Lines between two ranges for them to count as the same place.
const LINE_GAP: u64 = 3;
/// Token Jaccard at which two titles count as the same issue.
const TITLE_SIMILARITY: f64 = 0.5;

/// One finding a sample run submitted.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub file: String,
    /// A line or range, "12" or "12-40"; none for a file-level finding.
    pub lines: Option<String>,
    pub title: String,
    pub detail: Option<String>,
    pub category: Option<String>,
    pub severity: String,
}

impl Finding {
    /// A finding from the model's JSON. One with no file or no title has
    /// nothing to anchor it, and is dropped.
    pub fn from_value(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        Some(Self {
            file: text("file")?,
            title: text("title")?,
            // Models send a bare line as a number often enough.
            lines: match value.get("lines") {
                Some(Value::String(s)) => Some(s.clone()),
                Some(Value::Number(n)) => Some(n.to_string()),
                _ => None,
            },
            detail: text("detail"),
            category: text("category"),
            severity: text("severity").unwrap_or_default(),
        })
    }
}

/// A finding and the sample run it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub finding: Finding,
    pub run: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    pub file: String,
    /// The span over every member; `None` when all of them are file-level.
    pub line_start: Option<u64>,
    pub line_end: Option<u64>,
    /// The strongest member's title.
    pub title: String,
    /// The highest severity among the members.
    pub severity: String,
    /// The most common category among the members.
    pub category: Option<String>,
    /// How many different sample runs found it.
    pub consensus: usize,
    pub members: Vec<Member>,
}

/// A line range, smaller end first.
type Range = (u64, u64);

/// A severity's rank; -1 for one the schema does not name.
pub fn severity_rank(severity: &str) -> i32 {
    match severity {
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        "trivial" => 0,
        _ => -1,
    }
}

/// "12", "12-40", "12–40" or " 12 - 40 " as a range, smaller end first.
pub fn parse_line_range(lines: Option<&str>) -> Option<(u64, u64)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"([0-9]+)\s*(?:-\s*([0-9]+))?").expect("line range"));
    let text = lines?.replace(['–', '—'], "-");
    let m = re.captures(&text)?;
    let start: u64 = m.get(1)?.as_str().parse().ok()?;
    let end: u64 = match m.get(2) {
        Some(e) => e.as_str().parse().ok()?,
        None => start,
    };
    Some(if start <= end {
        (start, end)
    } else {
        (end, start)
    })
}

/// A repo-relative path with one spelling: trimmed, `/` separators, no
/// leading `./` or `/`.
pub fn normalize_file(file: &str) -> String {
    let unified = file.trim().replace('\\', "/");
    let rest = unified.strip_prefix("./").unwrap_or(&unified);
    rest.trim_start_matches('/').to_string()
}

/// A title's lowercase alphanumeric words.
pub fn title_tokens(title: &str) -> BTreeSet<String> {
    title
        .to_lowercase()
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count();
    inter as f64 / (a.len() + b.len() - inter) as f64
}

/// Two ranges overlap, or sit within `gap` lines of each other.
fn ranges_near(a: (u64, u64), b: (u64, u64), gap: u64) -> bool {
    if a.0 <= b.1 && b.0 <= a.1 {
        return true;
    }
    let distance = if a.1 < b.0 { b.0 - a.1 } else { a.0 - b.1 };
    distance <= gap
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    let mut root = x;
    while parent[root] != root {
        root = parent[root];
    }
    while parent[x] != root {
        let next = parent[x];
        parent[x] = root;
        x = next;
    }
    root
}

fn text_len(text: Option<&str>) -> usize {
    text.map_or(0, |t| t.encode_utf16().count())
}

/// The member that speaks for a cluster: the most severe, then the one with
/// the longest detail, then the longest title. The earlier one wins a tie.
fn strongest(members: &[Member]) -> &Member {
    let mut best = &members[0];
    for m in &members[1..] {
        let (bs, ms) = (
            severity_rank(&best.finding.severity),
            severity_rank(&m.finding.severity),
        );
        if ms != bs {
            if ms > bs {
                best = m;
            }
            continue;
        }
        let (bd, md) = (
            text_len(best.finding.detail.as_deref()),
            text_len(m.finding.detail.as_deref()),
        );
        if md != bd {
            if md > bd {
                best = m;
            }
            continue;
        }
        if text_len(Some(&m.finding.title)) > text_len(Some(&best.finding.title)) {
            best = m;
        }
    }
    best
}

/// The most common category among the members; the first seen wins a tie.
fn dominant_category(members: &[Member]) -> Option<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for m in members {
        let Some(c) = m.finding.category.as_deref().map(str::trim) else {
            continue;
        };
        if c.is_empty() {
            continue;
        }
        match counts.iter_mut().find(|(name, _)| name == c) {
            Some((_, n)) => *n += 1,
            None => counts.push((c.to_string(), 1)),
        }
    }
    let mut best: Option<(String, usize)> = None;
    for (c, n) in counts {
        if best.as_ref().is_none_or(|(_, best_n)| n > *best_n) {
            best = Some((c, n));
        }
    }
    best.map(|(c, _)| c)
}

struct Indexed {
    member: Member,
    range: Option<(u64, u64)>,
    tokens: BTreeSet<String>,
}

/// The sample runs' findings as distinct issues: `runs[i]` is run i's list.
/// Most agreed first, then most severe, then by place.
pub fn cluster_findings(runs: &[Vec<Finding>]) -> Vec<Cluster> {
    // By file, in the order the files were first named.
    let mut by_file: Vec<Vec<Indexed>> = Vec::new();
    let mut file_index: HashMap<String, usize> = HashMap::new();
    for (run, findings) in runs.iter().enumerate() {
        for f in findings {
            let file = normalize_file(&f.file);
            let entry = Indexed {
                range: parse_line_range(f.lines.as_deref()),
                tokens: title_tokens(&f.title),
                member: Member {
                    finding: Finding {
                        file: file.clone(),
                        ..f.clone()
                    },
                    run,
                },
            };
            let at = *file_index.entry(file).or_insert_with(|| {
                by_file.push(Vec::new());
                by_file.len() - 1
            });
            by_file[at].push(entry);
        }
    }

    let mut clusters = Vec::new();
    for entries in by_file {
        // Connected components: an edge for the same place or a like title.
        let mut parent: Vec<usize> = (0..entries.len()).collect();
        for i in 0..entries.len() {
            for j in (i + 1)..entries.len() {
                let (a, b) = (&entries[i], &entries[j]);
                let near_by_line = match (a.range, b.range) {
                    (Some(ra), Some(rb)) => ranges_near(ra, rb, LINE_GAP),
                    _ => false,
                };
                if near_by_line || jaccard(&a.tokens, &b.tokens) >= TITLE_SIMILARITY {
                    let (ra, rb) = (find(&mut parent, i), find(&mut parent, j));
                    if ra != rb {
                        parent[ra.max(rb)] = ra.min(rb);
                    }
                }
            }
        }

        // A component's root is its first entry, so this keeps first-seen order.
        let mut groups: BTreeMap<usize, (Vec<Member>, Vec<Range>)> = BTreeMap::new();
        for (i, entry) in entries.into_iter().enumerate() {
            let group = groups.entry(find(&mut parent, i)).or_default();
            group.0.push(entry.member);
            group.1.extend(entry.range);
        }

        for (members, ranges) in groups.into_values() {
            let rep = strongest(&members);
            let severity = members
                .iter()
                .map(|m| m.finding.severity.as_str())
                .fold("trivial", |s, m| {
                    if severity_rank(m) > severity_rank(s) {
                        m
                    } else {
                        s
                    }
                })
                .to_string();
            clusters.push(Cluster {
                file: rep.finding.file.clone(),
                line_start: ranges.iter().map(|r| r.0).min(),
                line_end: ranges.iter().map(|r| r.1).max(),
                title: rep.finding.title.clone(),
                severity,
                category: dominant_category(&members),
                consensus: members.iter().map(|m| m.run).collect::<BTreeSet<_>>().len(),
                members,
            });
        }
    }

    clusters.sort_by(|a, b| {
        b.consensus
            .cmp(&a.consensus)
            .then_with(|| severity_rank(&b.severity).cmp(&severity_rank(&a.severity)))
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| {
                a.line_start
                    .unwrap_or(u64::MAX)
                    .cmp(&b.line_start.unwrap_or(u64::MAX))
            })
    });
    clusters
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(file: &str, lines: Option<&str>, title: &str) -> Finding {
        Finding {
            file: file.into(),
            lines: lines.map(String::from),
            title: title.into(),
            detail: None,
            category: None,
            severity: "medium".into(),
        }
    }

    #[test]
    fn line_ranges_parse_single_lines_ranges_and_dashes() {
        assert_eq!(parse_line_range(Some("12")), Some((12, 12)));
        assert_eq!(parse_line_range(Some("12-40")), Some((12, 40)));
        assert_eq!(parse_line_range(Some(" 12 - 40 ")), Some((12, 40)));
        assert_eq!(parse_line_range(Some("12–40")), Some((12, 40)));
    }

    #[test]
    fn a_reversed_range_is_swapped_and_junk_is_no_range() {
        assert_eq!(parse_line_range(Some("40-12")), Some((12, 40)));
        assert_eq!(parse_line_range(None), None);
        assert_eq!(parse_line_range(Some("")), None);
        assert_eq!(parse_line_range(Some("whole file")), None);
    }

    #[test]
    fn no_findings_make_no_clusters() {
        assert!(cluster_findings(&[]).is_empty());
        assert!(cluster_findings(&[vec![], vec![]]).is_empty());
    }

    #[test]
    fn overlapping_ranges_in_one_file_merge_and_count_their_runs() {
        let clusters = cluster_findings(&[
            vec![f("a.rs", Some("10-20"), "dup A")],
            vec![f("a.rs", Some("15-25"), "duplicated logic")],
            vec![f("a.rs", Some("100"), "unrelated")],
        ]);
        assert_eq!(clusters.len(), 2);
        let merged = clusters.iter().find(|c| c.line_start == Some(10)).unwrap();
        assert_eq!(merged.consensus, 2);
        assert_eq!(merged.members.len(), 2);
        assert_eq!(merged.line_end, Some(25));
    }

    #[test]
    fn ranges_within_the_gap_merge_and_ranges_beyond_it_do_not() {
        let near = cluster_findings(&[
            vec![f("x.go", Some("10-12"), "a")],
            vec![f("x.go", Some("15-18"), "b")],
        ]);
        assert_eq!(near.len(), 1);
        let far = cluster_findings(&[
            vec![f("x.go", Some("10-12"), "a")],
            vec![f("x.go", Some("40-42"), "b")],
        ]);
        assert_eq!(far.len(), 2);
    }

    #[test]
    fn the_same_place_merges_whatever_the_titles_say() {
        let clusters = cluster_findings(&[
            vec![f("a.rs", Some("10"), "copy-paste block")],
            vec![f("a.rs", Some("10"), "totally different words here")],
        ]);
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].consensus, 2);
    }

    #[test]
    fn findings_in_different_files_never_merge() {
        let clusters = cluster_findings(&[
            vec![f("a.rs", Some("10"), "identical title")],
            vec![f("b.rs", Some("10"), "identical title")],
        ]);
        assert_eq!(clusters.len(), 2);
        assert!(clusters.iter().all(|c| c.consensus == 1));
    }

    #[test]
    fn file_level_findings_merge_by_title_and_unlike_ones_stay_apart() {
        let clusters = cluster_findings(&[
            vec![f("m.go", None, "itoa and ftoa are underused wrappers")],
            vec![f("m.go", None, "itoa ftoa underused wrappers")],
            vec![f("m.go", None, "spec decoding flag emission duplicated")],
        ]);
        assert_eq!(clusters.len(), 2);
        let wrappers = clusters
            .iter()
            .find(|c| c.title.contains("underused"))
            .unwrap();
        assert_eq!(wrappers.consensus, 2);
        assert_eq!(wrappers.line_start, None);
    }

    #[test]
    fn like_titles_merge_even_with_lines_far_apart() {
        let clusters = cluster_findings(&[
            vec![f("r.go", Some("10"), "router load unload duplicated")],
            vec![f("r.go", Some("900"), "router load unload duplicated")],
        ]);
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].line_start, Some(10));
        assert_eq!(clusters[0].line_end, Some(900));
    }

    #[test]
    fn a_cluster_takes_the_top_severity_the_common_category_and_the_strongest_title() {
        let mut low = f("a.rs", Some("10"), "minor note");
        low.severity = "low".into();
        low.category = Some("style".into());
        let mut high = f("a.rs", Some("11"), "serious duplication of the parser");
        high.severity = "high".into();
        high.category = Some("duplication".into());
        high.detail = Some("long detailed explanation".into());
        let mut medium = f("a.rs", Some("12"), "dup");
        medium.category = Some("duplication".into());
        let clusters = cluster_findings(&[vec![low], vec![high], vec![medium]]);
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].severity, "high");
        assert_eq!(clusters[0].category.as_deref(), Some("duplication"));
        assert_eq!(clusters[0].title, "serious duplication of the parser");
    }

    #[test]
    fn one_run_reporting_a_place_twice_counts_once() {
        let clusters = cluster_findings(&[vec![
            f("a.rs", Some("10-12"), "dup here"),
            f("a.rs", Some("11-13"), "dup again"),
        ]]);
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].members.len(), 2);
        assert_eq!(clusters[0].consensus, 1);
    }

    #[test]
    fn paths_are_normalised_before_they_are_compared() {
        let clusters = cluster_findings(&[
            vec![f("./a.rs", Some("10"), "x")],
            vec![f("a.rs", Some("10"), "y")],
        ]);
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].file, "a.rs");
    }

    #[test]
    fn clusters_sort_by_agreement_then_severity() {
        let mut high = f("a.rs", Some("10"), "low agreement high sev");
        high.severity = "high".into();
        let mut low = f("b.rs", Some("10"), "high agreement");
        low.severity = "low".into();
        let clusters = cluster_findings(&[vec![high], vec![low.clone()], vec![low]]);
        assert_eq!(clusters[0].file, "b.rs");
        assert_eq!(clusters[0].consensus, 2);
        assert_eq!(clusters[1].file, "a.rs");
    }

    #[test]
    fn a_finding_with_no_file_or_title_is_dropped() {
        use serde_json::json;
        assert!(Finding::from_value(&json!({ "title": "x", "severity": "low" })).is_none());
        assert!(Finding::from_value(&json!({ "file": "a.rs" })).is_none());
        let kept = Finding::from_value(&json!({ "file": "a.rs", "title": "x", "lines": 12 }));
        assert_eq!(kept.unwrap().lines.as_deref(), Some("12"));
    }
}
