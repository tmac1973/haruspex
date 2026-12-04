//! The review loop of guided planning: how many times the plan is read, and
//! when it stops. `verifyPlan` in
//! `src/lib/agent/jobs/types/guided-planning/pipeline.ts` is the same loop.

use async_trait::async_trait;

use super::checks::{is_plan_clean, VerifyOutcome, MAX_VERIFY_ROUNDS};

/// What the loop needs done for it.
#[async_trait]
pub trait VerifyIo: Send {
    /// One independent review of the plan; its verdict.
    async fn verify(&mut self) -> Result<String, String>;
    /// One revision for `verdict`; the phase files it wrote.
    async fn revise(&mut self, verdict: &str) -> Result<Vec<String>, String>;
    /// `Err` once the run was cancelled.
    fn check_cancelled(&self) -> Result<(), String>;
}

/// Review the plan, and revise it for what a review finds.
///
/// Lite reads once and revises once; the revision is not read again, so a
/// lite run is never reported clean after a revision. Full reads up to
/// [`MAX_VERIFY_ROUNDS`] times: the last read is not followed by a revision
/// nothing would check, and a revision that writes nothing ends the loop,
/// since the next read would find the same plan.
pub async fn verify_plan(lite: bool, io: &mut impl VerifyIo) -> Result<VerifyOutcome, String> {
    let max_rounds = if lite { 1 } else { MAX_VERIFY_ROUNDS };
    let mut open_problems = String::new();
    for round in 1..=max_rounds {
        io.check_cancelled()?;
        let verdict = io.verify().await?;
        if is_plan_clean(&verdict) {
            return Ok(VerifyOutcome {
                clean: true,
                open_problems: String::new(),
                rounds: round,
            });
        }
        open_problems = verdict;
        if !lite && round == max_rounds {
            break;
        }
        io.check_cancelled()?;
        let revised = io.revise(&open_problems).await?;
        if lite || revised.is_empty() {
            return Ok(VerifyOutcome {
                clean: false,
                open_problems,
                rounds: round,
            });
        }
    }
    Ok(VerifyOutcome {
        clean: false,
        open_problems,
        rounds: max_rounds,
    })
}

#[cfg(test)]
mod tests {
    use super::super::checks::verification_summary;
    use super::*;

    const PROBLEMS: &str = "- (a) phase-02-api.md: depends on phase 03\n\
                            - (c) phase-04-engine.md: the loop is a full implementation";

    /// Answers each review from `verdicts` in turn, then `PLAN OK`.
    struct Scripted {
        verdicts: std::collections::VecDeque<String>,
        wrote: Vec<String>,
        verified: u32,
        revised_for: Vec<String>,
    }

    fn io(verdicts: &[&str], wrote: &[&str]) -> Scripted {
        Scripted {
            verdicts: verdicts.iter().map(|v| v.to_string()).collect(),
            wrote: wrote.iter().map(|w| w.to_string()).collect(),
            verified: 0,
            revised_for: Vec::new(),
        }
    }

    #[async_trait]
    impl VerifyIo for Scripted {
        async fn verify(&mut self) -> Result<String, String> {
            self.verified += 1;
            Ok(self.verdicts.pop_front().unwrap_or("PLAN OK".into()))
        }
        async fn revise(&mut self, verdict: &str) -> Result<Vec<String>, String> {
            self.revised_for.push(verdict.to_string());
            Ok(self.wrote.clone())
        }
        fn check_cancelled(&self) -> Result<(), String> {
            Ok(())
        }
    }

    const WROTE: &[&str] = &["phase-02-api.md"];

    #[tokio::test]
    async fn lite_reads_once_and_stops_when_the_plan_is_clean() {
        let mut deps = io(&["PLAN OK"], WROTE);
        let out = verify_plan(true, &mut deps).await.unwrap();
        assert!(out.clean && out.open_problems.is_empty() && out.rounds == 1);
        assert!(deps.revised_for.is_empty());
    }

    #[tokio::test]
    async fn lite_revises_once_and_never_reads_again() {
        let mut deps = io(&[PROBLEMS, PROBLEMS], WROTE);
        let out = verify_plan(true, &mut deps).await.unwrap();
        assert_eq!(deps.verified, 1);
        assert_eq!(deps.revised_for, [PROBLEMS]);
        assert!(!out.clean);
        assert_eq!(out.open_problems, PROBLEMS);
        assert_eq!(out.rounds, 1);
        // Every finding of that one verdict goes on to the coding run.
        let summary = verification_summary(true, &out);
        assert_eq!(summary.findings.len(), 2);
        assert!(summary.message.contains("1 blocking, 1 advisory"));
    }

    #[tokio::test]
    async fn full_loops_until_a_read_comes_back_clean() {
        let mut deps = io(&[PROBLEMS, PROBLEMS, "PLAN OK"], WROTE);
        let out = verify_plan(false, &mut deps).await.unwrap();
        assert!(out.clean && out.open_problems.is_empty());
        assert_eq!(out.rounds, 3);
        assert_eq!(deps.revised_for.len(), 2);
    }

    #[tokio::test]
    async fn full_stops_at_five_reads_and_does_not_revise_after_the_last() {
        let mut deps = io(&[PROBLEMS; 10], WROTE);
        let out = verify_plan(false, &mut deps).await.unwrap();
        assert_eq!(deps.verified, 5);
        assert_eq!(deps.revised_for.len(), 4);
        assert!(!out.clean);
        assert_eq!(out.rounds, 5);
        let summary = verification_summary(false, &out);
        assert!(summary.message.contains("problems still open"));
    }

    #[tokio::test]
    async fn full_stops_when_a_revision_writes_nothing() {
        let mut deps = io(&[PROBLEMS, PROBLEMS], &[]);
        let out = verify_plan(false, &mut deps).await.unwrap();
        assert_eq!(deps.verified, 1);
        assert!(!out.clean);
    }

    #[tokio::test]
    async fn a_cancelled_run_reviews_nothing() {
        struct Cancelled;
        #[async_trait]
        impl VerifyIo for Cancelled {
            async fn verify(&mut self) -> Result<String, String> {
                panic!("a cancelled run must not review")
            }
            async fn revise(&mut self, _: &str) -> Result<Vec<String>, String> {
                panic!("a cancelled run must not revise")
            }
            fn check_cancelled(&self) -> Result<(), String> {
                Err("Cancelled".into())
            }
        }
        assert_eq!(
            verify_plan(false, &mut Cancelled).await,
            Err("Cancelled".into())
        );
    }
}
