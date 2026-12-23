//! Auto-fix's rules (#1391): which events a PR row holds for its session,
//! when a held event no longer matters, and when Auto-fix gives up.
//!
//! All of it is plain functions over the row's `pending` and `tries`, so
//! the watcher and `code_pr_take_pending` can run them inside one short
//! database write.

use super::watch::PrEvent;
use super::{CheckState, Mergeable, PrCheck, PrSnapshot};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The try-count key for a failing check.
pub fn check_key(name: &str) -> String {
    format!("check:{name}")
}

pub const CONFLICT_KEY: &str = "conflict";

/// Hold `event` in `pending`, merged with what is there: one entry per
/// kind. Returns false for kinds Auto-fix doesn't act on.
pub fn hold(pending: &mut Vec<PrEvent>, event: &PrEvent) -> bool {
    match event {
        PrEvent::ChecksFailed { head_sha, checks } => {
            let held = pending.iter_mut().find_map(|e| match e {
                PrEvent::ChecksFailed {
                    head_sha: sha,
                    checks: held,
                } => Some((sha, held)),
                _ => None,
            });
            match held {
                Some((sha, held)) if sha == head_sha => {
                    for c in checks {
                        held.retain(|h| h.name != c.name);
                        held.push(c.clone());
                    }
                }
                // A newer push supersedes what was held.
                Some((sha, held)) => {
                    *sha = head_sha.clone();
                    *held = checks.clone();
                }
                None => pending.push(event.clone()),
            }
            true
        }
        PrEvent::Conflict { head_sha } => {
            let held = pending.iter_mut().find_map(|e| match e {
                PrEvent::Conflict { head_sha: sha } => Some(sha),
                _ => None,
            });
            match held {
                Some(sha) => *sha = head_sha.clone(),
                None => pending.push(event.clone()),
            }
            true
        }
        PrEvent::Comments { comments } => {
            let held = pending.iter_mut().find_map(|e| match e {
                PrEvent::Comments { comments } => Some(comments),
                _ => None,
            });
            match held {
                Some(held) => {
                    for c in comments {
                        if !held.iter().any(|h| h.id == c.id) {
                            held.push(c.clone());
                        }
                    }
                }
                None => pending.push(event.clone()),
            }
            true
        }
        PrEvent::ChecksPassed { .. } | PrEvent::Merged | PrEvent::Closed => false,
    }
}

/// The problems the PR has now, as events: what turning Auto-fix on hands
/// the session first. Old comments aren't included; they were already there.
pub fn current_problems(snap: &PrSnapshot) -> Vec<PrEvent> {
    let mut events = Vec::new();
    let failing: Vec<PrCheck> = snap
        .checks
        .iter()
        .filter(|c| c.state == CheckState::Failure)
        .cloned()
        .collect();
    if !failing.is_empty() {
        events.push(PrEvent::ChecksFailed {
            head_sha: snap.head_sha.clone(),
            checks: failing,
        });
    }
    if snap.mergeable == Mergeable::Conflicting {
        events.push(PrEvent::Conflict {
            head_sha: snap.head_sha.clone(),
        });
    }
    events
}

/// Drop what `snap` shows is no longer a problem, and the try counts of
/// problems that went away.
///
/// A failure held for an older head is dropped: the watcher reports the new
/// head's own failures. A check is kept only while it still fails. A
/// conflict is dropped once GitHub says the PR merges cleanly. While GitHub
/// is still working that out, one held for this head is kept, and one for an
/// older head dropped: the watcher holds it again if it is still there.
/// Comments stay.
pub fn settle(pending: &mut Vec<PrEvent>, tries: &mut BTreeMap<String, u32>, snap: &PrSnapshot) {
    let failing = |name: &str| {
        snap.checks
            .iter()
            .any(|c| c.name == name && c.state == CheckState::Failure)
    };
    pending.retain_mut(|e| match e {
        PrEvent::ChecksFailed { head_sha, checks } => {
            checks.retain(|c| failing(&c.name));
            *head_sha == snap.head_sha && !checks.is_empty()
        }
        PrEvent::Conflict { head_sha } => match snap.mergeable {
            Mergeable::Clean => false,
            Mergeable::Conflicting => {
                *head_sha = snap.head_sha.clone();
                true
            }
            Mergeable::Unknown => *head_sha == snap.head_sha,
        },
        _ => true,
    });
    for c in &snap.checks {
        if c.state == CheckState::Success {
            tries.remove(&check_key(&c.name));
        }
    }
    if snap.mergeable == Mergeable::Clean {
        tries.remove(CONFLICT_KEY);
    }
}

/// What `code_pr_take_pending` hands the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TakeResult {
    /// Nothing held, or nothing still a problem.
    Nothing,
    /// Start an Auto-fix turn for these.
    Run {
        events: Vec<PrEvent>,
        snapshot: Box<PrSnapshot>,
    },
    /// `key` has had `tries` turns already: Auto-fix is now off, and
    /// `events` stay held for the badge's menu.
    GaveUp {
        key: String,
        #[ts(type = "number")]
        tries: u32,
        events: Vec<PrEvent>,
    },
}

/// The outcome of a take: what to hand over, and the row's new state.
pub struct Taken {
    pub result: TakeResult,
    pub pending: Vec<PrEvent>,
    pub tries: BTreeMap<String, u32>,
    /// Auto-fix gave up and turns itself off.
    pub turn_off: bool,
}

/// Take the held events, re-checked against `snap`, read just before.
/// Each problem gets `max_tries` turns; the next time it is still there,
/// Auto-fix gives up. Comments are new problems each time, so they never
/// count.
pub fn take(
    pending: &[PrEvent],
    tries: &BTreeMap<String, u32>,
    snap: &PrSnapshot,
    max_tries: u32,
) -> Taken {
    let mut pending = pending.to_vec();
    let mut tries = tries.clone();
    settle(&mut pending, &mut tries, snap);
    if pending.is_empty() {
        return Taken {
            result: TakeResult::Nothing,
            pending,
            tries,
            turn_off: false,
        };
    }
    let keys: Vec<String> = pending
        .iter()
        .flat_map(|e| match e {
            PrEvent::ChecksFailed { checks, .. } => {
                checks.iter().map(|c| check_key(&c.name)).collect()
            }
            PrEvent::Conflict { .. } => vec![CONFLICT_KEY.to_string()],
            _ => vec![],
        })
        .collect();
    if let Some(key) = keys
        .iter()
        .find(|k| tries.get(*k).copied().unwrap_or(0) >= max_tries)
    {
        return Taken {
            result: TakeResult::GaveUp {
                key: key.clone(),
                tries: tries[key],
                events: pending.clone(),
            },
            pending,
            tries,
            turn_off: true,
        };
    }
    for key in keys {
        *tries.entry(key).or_insert(0) += 1;
    }
    Taken {
        result: TakeResult::Run {
            events: pending,
            snapshot: Box::new(snap.clone()),
        },
        pending: Vec::new(),
        tries,
        turn_off: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::github_pr::{CommentKind, PrComment, PrRef, PrState};

    fn check(name: &str, state: CheckState) -> PrCheck {
        PrCheck {
            name: name.into(),
            state,
            required: false,
            run_id: Some(1),
            job_id: Some(2),
            url: None,
        }
    }

    fn comment(id: &str) -> PrComment {
        PrComment {
            id: id.into(),
            author: "reviewer".into(),
            is_bot: false,
            body: "Please fix".into(),
            url: id.into(),
            created_at: "2026-11-28T00:00:00Z".into(),
            kind: CommentKind::Conversation,
        }
    }

    fn snap(sha: &str, checks: Vec<PrCheck>) -> PrSnapshot {
        PrSnapshot {
            pr: PrRef {
                repo: "o/n".into(),
                number: 7,
            },
            node_id: "PR_x".into(),
            url: "https://github.com/o/n/pull/7".into(),
            title: "A change".into(),
            state: PrState::Open,
            head_branch: "feature".into(),
            head_sha: sha.into(),
            base_branch: "main".into(),
            mergeable: Mergeable::Clean,
            checks,
            comments: vec![],
            auto_merge_enabled: false,
            is_merge_queue: false,
            merge_queue_base: false,
            author: "me".into(),
            fetched_at: "2026-11-28T00:00:00Z".into(),
        }
    }

    fn failed(sha: &str, names: &[&str]) -> PrEvent {
        PrEvent::ChecksFailed {
            head_sha: sha.into(),
            checks: names
                .iter()
                .map(|n| check(n, CheckState::Failure))
                .collect(),
        }
    }

    fn names(e: &PrEvent) -> Vec<&str> {
        match e {
            PrEvent::ChecksFailed { checks, .. } => {
                checks.iter().map(|c| c.name.as_str()).collect()
            }
            PrEvent::Comments { comments } => comments.iter().map(|c| c.id.as_str()).collect(),
            _ => vec![],
        }
    }

    #[test]
    fn failures_on_one_head_merge_and_a_new_head_replaces_them() {
        let mut pending = Vec::new();
        assert!(hold(&mut pending, &failed("a", &["ci"])));
        assert!(hold(&mut pending, &failed("a", &["e2e", "ci"])));
        assert_eq!(pending.len(), 1);
        assert_eq!(names(&pending[0]), ["e2e", "ci"]);
        hold(&mut pending, &failed("b", &["lint"]));
        assert_eq!(pending, [failed("b", &["lint"])]);
    }

    #[test]
    fn comments_merge_by_id_and_other_kinds_are_not_held() {
        let mut pending = Vec::new();
        let c = |ids: &[&str]| PrEvent::Comments {
            comments: ids.iter().map(|i| comment(i)).collect(),
        };
        hold(&mut pending, &c(&["c1"]));
        hold(&mut pending, &c(&["c1", "c2"]));
        hold(
            &mut pending,
            &PrEvent::Conflict {
                head_sha: "a".into(),
            },
        );
        hold(
            &mut pending,
            &PrEvent::Conflict {
                head_sha: "b".into(),
            },
        );
        assert!(!hold(&mut pending, &PrEvent::Merged));
        assert!(!hold(
            &mut pending,
            &PrEvent::ChecksPassed {
                head_sha: "a".into()
            }
        ));
        assert_eq!(pending.len(), 2);
        assert_eq!(names(&pending[0]), ["c1", "c2"]);
        assert_eq!(
            pending[1],
            PrEvent::Conflict {
                head_sha: "b".into()
            }
        );
    }

    #[test]
    fn a_take_drops_what_now_passes_and_keeps_what_still_fails() {
        let s = snap(
            "a",
            vec![
                check("ci", CheckState::Success),
                check("e2e", CheckState::Failure),
            ],
        );
        let t = take(&[failed("a", &["ci", "e2e"])], &BTreeMap::new(), &s, 3);
        let TakeResult::Run { events, .. } = &t.result else {
            panic!("{:?}", t.result)
        };
        assert_eq!(names(&events[0]), ["e2e"]);
        assert!(t.pending.is_empty(), "a run empties pending");
        assert_eq!(t.tries, BTreeMap::from([("check:e2e".into(), 1)]));
        assert!(!t.turn_off);
    }

    #[test]
    fn a_take_of_an_older_head_or_a_fixed_conflict_is_nothing() {
        let s = snap("b", vec![check("ci", CheckState::Failure)]);
        let held = [
            failed("a", &["ci"]),
            PrEvent::Conflict {
                head_sha: "a".into(),
            },
        ];
        let t = take(&held, &BTreeMap::new(), &s, 3);
        assert_eq!(t.result, TakeResult::Nothing);
        assert!(t.pending.is_empty());

        // While GitHub works out mergeability, the conflict stays.
        let mut s = snap("a", vec![]);
        s.mergeable = Mergeable::Unknown;
        let t = take(&held[1..], &BTreeMap::new(), &s, 3);
        assert!(matches!(t.result, TakeResult::Run { .. }));
        assert_eq!(t.tries, BTreeMap::from([("conflict".into(), 1)]));

        // One held for the head before a push waits for GitHub's answer.
        s.head_sha = "b".into();
        let t = take(&held[1..], &BTreeMap::new(), &s, 3);
        assert_eq!(t.result, TakeResult::Nothing);
        s.mergeable = Mergeable::Conflicting;
        let t = take(&held[1..], &BTreeMap::new(), &s, 3);
        assert!(matches!(t.result, TakeResult::Run { .. }));
    }

    #[test]
    fn three_tries_then_it_gives_up_and_keeps_the_events() {
        let s = snap("a", vec![check("ci", CheckState::Failure)]);
        let mut tries = BTreeMap::new();
        for n in 1..=3 {
            let t = take(&[failed("a", &["ci"])], &tries, &s, 3);
            assert!(matches!(t.result, TakeResult::Run { .. }), "try {n}");
            tries = t.tries;
        }
        let t = take(&[failed("a", &["ci"])], &tries, &s, 3);
        assert_eq!(
            t.result,
            TakeResult::GaveUp {
                key: "check:ci".into(),
                tries: 3,
                events: vec![failed("a", &["ci"])],
            }
        );
        assert!(t.turn_off);
        assert_eq!(t.pending, [failed("a", &["ci"])], "kept for the menu");
    }

    #[test]
    fn comments_never_count_towards_giving_up() {
        let s = snap("a", vec![]);
        let held = [PrEvent::Comments {
            comments: vec![comment("c1")],
        }];
        let t = take(&held, &BTreeMap::new(), &s, 1);
        assert!(matches!(t.result, TakeResult::Run { .. }));
        assert!(t.tries.is_empty());
    }

    #[test]
    fn a_passing_check_or_a_clean_merge_clears_its_count() {
        let mut tries = BTreeMap::from([
            ("check:ci".to_string(), 2),
            ("check:e2e".to_string(), 1),
            ("conflict".to_string(), 1),
        ]);
        let s = snap(
            "a",
            vec![
                check("ci", CheckState::Success),
                check("e2e", CheckState::Pending),
            ],
        );
        settle(&mut Vec::new(), &mut tries, &s);
        assert_eq!(tries, BTreeMap::from([("check:e2e".into(), 1)]));
    }

    #[test]
    fn current_problems_are_the_failing_checks_and_a_conflict() {
        let mut s = snap(
            "a",
            vec![
                check("ci", CheckState::Failure),
                check("lint", CheckState::Success),
            ],
        );
        s.mergeable = Mergeable::Conflicting;
        s.comments = vec![comment("old")];
        assert_eq!(
            current_problems(&s),
            [
                failed("a", &["ci"]),
                PrEvent::Conflict {
                    head_sha: "a".into()
                }
            ]
        );
    }
}
