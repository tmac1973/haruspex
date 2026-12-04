//! The audit's report and stored result, from clusters that carry a verdict.
//!
//! Only a `confirmed` finding reaches "Verified findings". The refuted and
//! uncertain ones are listed apart, so the reader sees what was filtered out
//! and why.
//!
//! The Rust side of `auditReport.ts` and of `auditRunResult` in
//! `notebookCards.ts` (`src/lib/agent/jobs/types/audit/`).

use serde_json::{json, Value};

use super::cluster::{severity_rank, Cluster, Member};

pub const CONFIRMED: &str = "confirmed";
pub const REFUTED: &str = "refuted";
pub const UNCERTAIN: &str = "uncertain";

/// A cluster and what its verification turn said.
#[derive(Clone, Debug, PartialEq)]
pub struct VerifiedCluster {
    pub cluster: Cluster,
    pub verdict: String,
    pub evidence: Option<String>,
    /// Where the verifier found the code; `None` keeps the finding's own place.
    pub location: Option<String>,
}

/// `file:12-40`, `file:12`, or `file` for a file-level finding.
pub fn format_location(c: &Cluster) -> String {
    match (c.line_start, c.line_end) {
        (None, _) => c.file.clone(),
        (Some(start), Some(end)) if end != start => format!("{}:{start}-{end}", c.file),
        (Some(start), _) => format!("{}:{start}", c.file),
    }
}

/// The verifier's location when it gave one that differs, with the finding's
/// own kept beside it.
fn location_markdown(c: &VerifiedCluster) -> String {
    let original = format_location(&c.cluster);
    match c.location.as_deref().map(str::trim) {
        Some(corrected) if !corrected.is_empty() && corrected != original => {
            format!("`{corrected}` _(finding cited `{original}`)_")
        }
        _ => format!("`{original}`"),
    }
}

fn by_severity_then_consensus(a: &VerifiedCluster, b: &VerifiedCluster) -> std::cmp::Ordering {
    let (a, b) = (&a.cluster, &b.cluster);
    severity_rank(&b.severity)
        .cmp(&severity_rank(&a.severity))
        .then_with(|| b.consensus.cmp(&a.consensus))
        .then_with(|| a.file.cmp(&b.file))
        .then_with(|| {
            a.line_start
                .unwrap_or(u64::MAX)
                .cmp(&b.line_start.unwrap_or(u64::MAX))
        })
}

/// The detail shown with a cluster's title: the longest among the members
/// that reported that title. A cluster can join two findings on nearby
/// lines, and the title's own detail is not swapped for the other one's.
/// Members with another title count only when none with this one has a detail.
pub fn best_detail(c: &Cluster) -> Option<String> {
    fn richest<'a>(members: impl Iterator<Item = &'a Member>) -> Option<String> {
        let mut best: Option<&str> = None;
        for m in members {
            let Some(d) = m.finding.detail.as_deref().map(str::trim) else {
                continue;
            };
            if !d.is_empty() && best.is_none_or(|b| d.len() > b.len()) {
                best = Some(d);
            }
        }
        best.map(str::to_string)
    }
    richest(c.members.iter().filter(|m| m.finding.title == c.title))
        .or_else(|| richest(c.members.iter()))
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// The report's markdown.
pub fn build_audit_report(job_name: &str, num_runs: usize, clusters: &[VerifiedCluster]) -> String {
    let mut verified: Vec<&VerifiedCluster> =
        clusters.iter().filter(|c| c.verdict == CONFIRMED).collect();
    let mut filtered: Vec<&VerifiedCluster> =
        clusters.iter().filter(|c| c.verdict != CONFIRMED).collect();
    verified.sort_by(|a, b| by_severity_then_consensus(a, b));
    filtered.sort_by(|a, b| by_severity_then_consensus(a, b));

    let mut lines: Vec<String> = vec![
        format!("# Audit report: {job_name}"),
        String::new(),
        format!(
            "{num_runs} sample run{} · **{} verified** finding{} of {} distinct · {} filtered out",
            plural(num_runs),
            verified.len(),
            plural(verified.len()),
            clusters.len(),
            filtered.len()
        ),
        String::new(),
        "## Verified findings".into(),
        String::new(),
    ];
    if verified.is_empty() {
        lines.push("_No findings survived source verification._".into());
        lines.push(String::new());
    }
    for (i, c) in verified.iter().enumerate() {
        lines.push(format!("### {}. {}", i + 1, c.cluster.title));
        lines.push(String::new());
        let mut meta = vec![
            location_markdown(c),
            format!("severity: {}", c.cluster.severity),
            format!(
                "found by {}/{num_runs} run{}",
                c.cluster.consensus,
                plural(c.cluster.consensus)
            ),
        ];
        if let Some(category) = c.cluster.category.as_deref().filter(|s| !s.is_empty()) {
            meta.push(category.to_string());
        }
        lines.push(meta.join(" · "));
        lines.push(String::new());
        if let Some(detail) = best_detail(&c.cluster) {
            lines.push(detail);
            lines.push(String::new());
        }
        if let Some(evidence) = c.evidence.as_deref().filter(|s| !s.is_empty()) {
            lines.push(format!("> **Verification:** {evidence}"));
            lines.push(String::new());
        }
    }

    if !filtered.is_empty() {
        lines.push("## Filtered out (not verified)".into());
        lines.push(String::new());
        lines.push(
            "_Reported by at least one run but not confirmed against the source. \
             Listed for transparency; not part of the verified set._"
                .into(),
        );
        lines.push(String::new());
        for c in &filtered {
            let why = match c.evidence.as_deref().filter(|s| !s.is_empty()) {
                Some(evidence) => format!(" — {evidence}"),
                None => String::new(),
            };
            lines.push(format!(
                "- `{}` — {} _({})_{why}",
                format_location(&c.cluster),
                c.cluster.title,
                c.verdict
            ));
        }
        lines.push(String::new());
    }

    format!("{}\n", lines.join("\n").trim_end_matches('\n'))
}

/// What the run stores as its result: each cluster without its members.
/// Save to notebook reads it (`notebookCards.ts`).
pub fn audit_run_result(clusters: &[VerifiedCluster], num_runs: usize) -> Value {
    let findings: Vec<Value> = clusters
        .iter()
        .map(|c| {
            let location = c
                .location
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format_location(&c.cluster));
            json!({
                "title": c.cluster.title,
                "location": location,
                "severity": c.cluster.severity,
                "category": c.cluster.category,
                "consensus": c.cluster.consensus,
                "verdict": c.verdict,
                "evidence": c.evidence,
                "detail": best_detail(&c.cluster),
            })
        })
        .collect();
    json!({ "numRuns": num_runs, "findings": findings })
}

#[cfg(test)]
mod tests {
    use super::super::cluster::Finding;
    use super::*;

    fn member(title: &str, detail: Option<&str>, run: usize) -> Member {
        Member {
            finding: Finding {
                file: "a.rs".into(),
                lines: None,
                title: title.into(),
                detail: detail.map(String::from),
                category: None,
                severity: "high".into(),
            },
            run,
        }
    }

    fn cluster(file: &str, start: Option<u64>, end: Option<u64>, title: &str) -> VerifiedCluster {
        VerifiedCluster {
            cluster: Cluster {
                file: file.into(),
                line_start: start,
                line_end: end,
                title: title.into(),
                severity: "medium".into(),
                category: None,
                consensus: 1,
                members: Vec::new(),
            },
            verdict: CONFIRMED.into(),
            evidence: None,
            location: None,
        }
    }

    fn with_verdict(mut c: VerifiedCluster, verdict: &str) -> VerifiedCluster {
        c.verdict = verdict.into();
        c
    }

    #[test]
    fn only_confirmed_findings_are_in_the_verified_section() {
        let md = build_audit_report(
            "Dup audit",
            5,
            &[
                cluster("a.rs", Some(10), Some(20), "real dup"),
                with_verdict(cluster("b.rs", Some(5), None, "hallucinated"), REFUTED),
                with_verdict(cluster("c.rs", None, None, "maybe"), UNCERTAIN),
            ],
        );
        assert!(md.starts_with("# Audit report: Dup audit\n\n5 sample runs · "));
        assert!(md.contains("## Verified findings"));
        assert!(md.contains("### 1. real dup"));
        assert!(md.contains("`a.rs:10-20`"));
        assert!(md.contains("## Filtered out (not verified)"));
        assert!(md.contains("- `b.rs:5` — hallucinated _(refuted)_"));
        assert!(md.contains("- `c.rs` — maybe _(uncertain)_"));
        assert!(!md.contains("### 2."));
        assert!(md.ends_with('\n') && !md.ends_with("\n\n"));
    }

    #[test]
    fn the_header_counts_the_findings() {
        let md = build_audit_report(
            "X",
            3,
            &[
                cluster("a", None, None, "t1"),
                cluster("b", None, None, "t2"),
                with_verdict(cluster("c", None, None, "t3"), REFUTED),
            ],
        );
        assert!(md.contains("3 sample runs"));
        assert!(md.contains("**2 verified** findings of 3 distinct · 1 filtered out"));
    }

    #[test]
    fn nothing_verified_says_so() {
        let md = build_audit_report(
            "X",
            1,
            &[with_verdict(cluster("a", None, None, "nope"), REFUTED)],
        );
        assert!(md.contains("1 sample run · **0 verified** findings of 1 distinct"));
        assert!(md.contains("_No findings survived source verification._"));
    }

    #[test]
    fn verified_findings_are_ordered_by_severity_then_agreement() {
        let mut low = cluster("low.rs", None, None, "low sev");
        low.cluster.severity = "low".into();
        low.cluster.consensus = 5;
        let mut high = cluster("high.rs", None, None, "high sev");
        high.cluster.severity = "high".into();
        let md = build_audit_report("X", 5, &[low, high]);
        assert!(md.find("### 1. high sev").unwrap() < md.find("### 2. low sev").unwrap());
    }

    #[test]
    fn a_finding_shows_its_agreement_category_detail_and_evidence() {
        let mut c = cluster("a.rs", Some(7), None, "dup");
        c.cluster.severity = "high".into();
        c.cluster.category = Some("duplication".into());
        c.cluster.consensus = 3;
        c.evidence = Some("confirmed both call sites exist".into());
        c.cluster.members = vec![
            member("dup", Some("short"), 0),
            member("dup", Some("a much longer detail"), 1),
        ];
        let md = build_audit_report("X", 5, &[c]);
        assert!(md.contains("`a.rs:7` · severity: high · found by 3/5 runs · duplication"));
        assert!(md.contains("\n\na much longer detail\n\n"));
        assert!(md.contains("> **Verification:** confirmed both call sites exist"));
    }

    #[test]
    fn the_titles_own_detail_wins_over_a_joined_findings() {
        let mut c = cluster("a.js", Some(3), None, "Loop skips the first element");
        c.cluster.members = vec![
            member("Loop skips the first element", Some("starts at i = 1"), 0),
            member(
                "No check that the input is an array",
                Some("average() with no argument throws a TypeError"),
                1,
            ),
        ];
        assert_eq!(best_detail(&c.cluster).as_deref(), Some("starts at i = 1"));
        c.cluster.members[0].finding.detail = None;
        assert_eq!(
            best_detail(&c.cluster).as_deref(),
            Some("average() with no argument throws a TypeError")
        );
    }

    #[test]
    fn the_verifiers_location_replaces_a_wrong_one() {
        let mut c = cluster("builder.go", Some(1470), Some(1483), "json persistence dup");
        c.location = Some("builder.go:746-754".into());
        let md = build_audit_report("X", 2, std::slice::from_ref(&c));
        assert!(md.contains("`builder.go:746-754` _(finding cited `builder.go:1470-1483`)_"));
        assert_eq!(
            audit_run_result(&[c], 2)["findings"][0]["location"],
            "builder.go:746-754"
        );
    }

    #[test]
    fn the_findings_own_location_stays_when_the_verifier_agrees_or_is_silent() {
        let mut c = cluster("a.rs", Some(10), Some(20), "no correction");
        let md = build_audit_report("X", 1, std::slice::from_ref(&c));
        assert!(md.contains("`a.rs:10-20`"));
        assert!(!md.contains("finding cited"));
        c.location = Some("a.rs:10-20".into());
        assert!(!build_audit_report("X", 1, &[c]).contains("finding cited"));
    }

    #[test]
    fn no_filtered_section_when_everything_was_verified() {
        let md = build_audit_report("X", 2, &[cluster("a", None, None, "t")]);
        assert!(!md.contains("Filtered out"));
    }

    #[test]
    fn the_stored_result_is_each_cluster_without_its_members() {
        let mut c = with_verdict(cluster("a.rs", Some(3), None, "dup"), REFUTED);
        c.evidence = Some("not there".into());
        c.cluster.members = vec![member("dup", Some("why"), 0)];
        assert_eq!(
            audit_run_result(&[c], 2),
            json!({
                "numRuns": 2,
                "findings": [{
                    "title": "dup",
                    "location": "a.rs:3",
                    "severity": "medium",
                    "category": null,
                    "consensus": 1,
                    "verdict": "refuted",
                    "evidence": "not there",
                    "detail": "why"
                }]
            })
        );
    }
}
