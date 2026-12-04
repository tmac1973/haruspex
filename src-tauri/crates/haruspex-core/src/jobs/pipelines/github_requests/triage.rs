//! Whether to act on one trigger comment. Pure: the pipeline gathers the
//! facts and acts on the decision. The checks run in a fixed order, so a
//! comment that fails several reports the first: a stranger's comment over
//! the daily limit is `not_owner`, not `daily_limit`. The window's `triage.ts`.

/// A comment edited more than this long after it was made is not acted on.
pub const EDIT_GRACE_MS: i64 = 60 * 1000;

/// The verbs this build acts on.
pub const SUPPORTED_VERBS: &[&str] = &["investigate", "fix"];

/// The facts about one trigger.
pub struct TriageInput<'a> {
    pub author: &'a str,
    /// Times in ms since the epoch.
    pub created_at: i64,
    pub updated_at: i64,
    /// The job already has a row for this comment.
    pub in_store: bool,
    /// The GitHub token's owner.
    pub owner_login: &'a str,
    pub job_created_at: i64,
    /// `owner/name`.
    pub repo: &'a str,
    pub listed_repos: &'a [String],
    pub is_pull_request: bool,
    pub verb: &'a str,
    /// This machine has a working network sandbox.
    pub fix_available: bool,
    /// The job is still working on another request for this issue.
    pub issue_busy: bool,
    /// Triggers acted on since local midnight, this poll's earlier ones included.
    pub claimed_today: i64,
    /// `None` is no limit.
    pub daily_limit: Option<i64>,
}

/// `Ok` to act; `Err(reason)` to record the trigger as ignored.
pub fn decide(input: &TriageInput) -> Result<(), &'static str> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    if !same(input.author, input.owner_login) {
        return Err("not_owner");
    }
    if input.created_at < input.job_created_at {
        return Err("before_job");
    }
    if input.updated_at - input.created_at > EDIT_GRACE_MS && !input.in_store {
        return Err("edited");
    }
    if !input.listed_repos.iter().any(|r| same(r, input.repo)) {
        return Err("repo_not_listed");
    }
    if input.is_pull_request {
        return Err("is_pull_request");
    }
    if !SUPPORTED_VERBS.contains(&input.verb) {
        return Err("unknown_verb");
    }
    if input.verb == "fix" && !input.fix_available {
        return Err("fix_unsupported");
    }
    if input.issue_busy {
        return Err("issue_busy");
    }
    if input
        .daily_limit
        .is_some_and(|limit| input.claimed_today >= limit)
    {
        return Err("daily_limit");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(listed: &[String]) -> TriageInput<'_> {
        TriageInput {
            author: "Tim",
            created_at: 1_000,
            updated_at: 1_000,
            in_store: false,
            owner_login: "tim",
            job_created_at: 500,
            repo: "o/r",
            listed_repos: listed,
            is_pull_request: false,
            verb: "investigate",
            fix_available: true,
            issue_busy: false,
            claimed_today: 0,
            daily_limit: Some(5),
        }
    }

    #[test]
    fn the_owners_fresh_trigger_is_acted_on() {
        let listed = vec!["O/R".to_string()];
        assert_eq!(decide(&base(&listed)), Ok(()));
    }

    #[test]
    fn each_rule_has_its_reason_in_order() {
        let listed = vec!["o/r".to_string()];
        type Change = Box<dyn Fn(&mut TriageInput)>;
        let cases: Vec<(&str, Change)> = vec![
            ("not_owner", Box::new(|i| i.author = "someone")),
            ("before_job", Box::new(|i| i.created_at = 100)),
            (
                "edited",
                Box::new(|i| i.updated_at = 1_000 + EDIT_GRACE_MS + 1),
            ),
            ("repo_not_listed", Box::new(|i| i.repo = "o/other")),
            ("is_pull_request", Box::new(|i| i.is_pull_request = true)),
            ("unknown_verb", Box::new(|i| i.verb = "deploy")),
            (
                "fix_unsupported",
                Box::new(|i| {
                    i.verb = "fix";
                    i.fix_available = false;
                }),
            ),
            ("issue_busy", Box::new(|i| i.issue_busy = true)),
            ("daily_limit", Box::new(|i| i.claimed_today = 5)),
        ];
        for (reason, change) in cases {
            let mut input = base(&listed);
            change(&mut input);
            assert_eq!(decide(&input), Err(reason));
        }
        // A stranger over the limit is a stranger first.
        let mut input = base(&listed);
        input.author = "x";
        input.claimed_today = 9;
        assert_eq!(decide(&input), Err("not_owner"));
        // No limit.
        let mut input = base(&listed);
        input.daily_limit = None;
        input.claimed_today = 999;
        assert_eq!(decide(&input), Ok(()));
    }
}
