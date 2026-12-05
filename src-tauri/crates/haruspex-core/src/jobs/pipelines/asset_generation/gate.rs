//! The quality gate: nothing is accepted because it came back. Ports
//! `src/lib/agent/jobs/types/asset-generation/gate.ts`, and the judge's turns
//! from `pipeline.ts` (`judgeAsset`, `judgeTransition`, `judgeImage`).
//!
//! This phase exists because of a bug found the hard way elsewhere in this
//! codebase: a stage that trusts its producer reports success for work that
//! never happened. A blank generation is still a PNG, and a hundred of them
//! on disk look exactly like a hundred assets until someone opens one.
//!
//! Two halves. The mechanical checks (`image_ops::checks`, read here through
//! their `CheckReport`) are deterministic, free, and run on every asset. The
//! vision judge is optional, costs a turn, and only runs when the job's model
//! can actually see. It never fails an entry for a capability the user does
//! not have.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

use crate::image_ops::checks::{CheckName, CheckReport};
use crate::image_ops::texture::transition::TransitionView;

use super::deps::{AssetTurns, ForcedTurn, TurnError};
use super::prompts::{judge_prompt, SIDE_HINT, TRANSITION_HINT};
use super::spec::{AssetEntry, AssetSpec, TransitionEntry};
use super::tools::{parse_judgement, submit_asset_judgement_tool, AssetJudgement};

/// How to amend the next attempt for one failure.
///
/// A table rather than a judgement call: the amendment has to be
/// reproducible, and "ask the model what went wrong" is how a retry loop
/// becomes a second source of randomness on top of the one it is trying to
/// correct.
///
/// Direction matters, and getting it wrong is worse than having no
/// amendment. These were once all negatives, which inverted two of them: a
/// fully opaque result was retried with "flat background" in the NEGATIVE
/// prompt, telling the model to avoid the very thing that was missing. Every
/// retry made its own failure more likely, and the first real run of this
/// pipeline lost all four assets to it.
///
/// So each entry says which prompt it belongs in. What we want goes in
/// `positive`; what we want less of goes in `negative`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetryAmendment {
    pub positive: Option<&'static str>,
    pub negative: Option<&'static str>,
}

/// The amendment for one failed check (`RETRY_AMENDMENTS`).
pub fn retry_amendment(check: CheckName) -> RetryAmendment {
    match check {
        // Nothing opaque: the subject is missing, so say what not to produce.
        CheckName::AlphaLow => RetryAmendment {
            positive: None,
            negative: Some("blank, empty, transparent"),
        },
        // Fully opaque: there was no background to remove. Ask for the empty
        // margin directly, and push away from the full-frame composition
        // SD1.5 falls into.
        CheckName::AlphaHigh => RetryAmendment {
            positive: Some(
                "tiny object alone in the centre, wide empty margins, plain unbroken backdrop",
            ),
            negative: Some(
                "full frame, close-up, zoomed in, filling the frame, cropped, scenery, still life",
            ),
        },
        // Flat mush: say what not to produce.
        CheckName::Entropy => RetryAmendment {
            positive: None,
            negative: Some("featureless, flat, low detail, plain, empty"),
        },
        // Off-style: the fix is to say the style again, not to say what to
        // avoid.
        CheckName::PaletteDistance => RetryAmendment {
            positive: Some("limited palette, flat blocks of colour"),
            negative: None,
        },
        // A seam left after tiling is nearly always a border the model drew
        // round the texture that the repaint did not cover. Ming takes no
        // negative prompt, so there the retry's new seed is what fixes it;
        // SD reads this.
        CheckName::Seam => RetryAmendment {
            positive: None,
            negative: Some("border, frame, vignette, darker edges"),
        },
    }
}

/// One failed check in plain words, for the report (`CHECK_LABELS`).
pub fn check_label(check: CheckName) -> &'static str {
    match check {
        CheckName::AlphaLow => "almost nothing opaque — the generation came back blank",
        CheckName::AlphaHigh => "fully opaque — the background was never removed",
        CheckName::Entropy => "too little detail — flat mush",
        CheckName::PaletteDistance => "off-style — too far from its palette",
        CheckName::Seam => "a visible seam when tiled",
    }
}

/// Every failed check in plain words, `; ` between them.
pub fn describe_failures(failed: &[CheckName]) -> String {
    failed
        .iter()
        .map(|f| check_label(*f))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Both prompts of a retry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmendedPrompts {
    pub prompt: String,
    pub negative_prompt: String,
}

/// The prompt amendments for one round of failures.
///
/// Returns both halves. `palette_distance` also re-appends the style prompt,
/// because being off-style is the one failure whose fix is to say the style
/// again rather than to say what to avoid.
pub fn amend_for_retry(
    base_prompt: &str,
    base_negative: &str,
    failed: &[CheckName],
    style_prompt: &str,
) -> AmendedPrompts {
    fn join<'a>(parts: impl Iterator<Item = Option<&'a str>>) -> String {
        parts
            .map(|s| s.unwrap_or("").trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
    }

    let mut positives: Vec<Option<&str>> = failed
        .iter()
        .map(|f| retry_amendment(*f).positive)
        .collect();
    if failed.contains(&CheckName::PaletteDistance) {
        positives.push(Some(style_prompt));
    }
    let negatives = failed.iter().map(|f| retry_amendment(*f).negative);

    AmendedPrompts {
        prompt: join(std::iter::once(Some(base_prompt)).chain(positives)),
        negative_prompt: join(std::iter::once(Some(base_negative)).chain(negatives)),
    }
}

/// Which of two reports to keep when an entry never passes.
///
/// Fewest failures wins, ties go to the lower palette distance, and a draw
/// keeps `a`. The point is that the report can say how close the run got:
/// "failed entropy by 0.02" and "came back blank four times" are different
/// problems, and a user who cannot tell them apart cannot fix either.
pub fn better_report<'a>(a: Option<&'a CheckReport>, b: &'a CheckReport) -> &'a CheckReport {
    let Some(a) = a else { return b };
    if b.failed.len() < a.failed.len() {
        return b;
    }
    if b.failed.len() == a.failed.len() && b.stats.palette_distance < a.stats.palette_distance {
        return b;
    }
    a
}

/// Why an attempt was rejected, in one line for the report.
pub fn rejection_reason(report: &CheckReport, judge: Option<&AssetJudgement>) -> String {
    match judge {
        Some(j) if !j.ok => j.reason.clone(),
        _ => describe_failures(&report.failed),
    }
}

/// A new seed for a retry: a non-negative 31-bit integer, as `randomSeed`
/// gives.
///
/// New even for an entry that pinned one. A pinned seed that fails every
/// check would otherwise retry identically until the budget ran out, which
/// is the most expensive way to produce the same bad image four times.
pub fn retry_seed() -> u64 {
    // Each `RandomState` is keyed apart from the last, so the hash of nothing
    // is a fresh number each time. It needs no random source that can fail.
    RandomState::new().build_hasher().finish() & 0x7fff_ffff
}

/// The vision judge for one spec: its shared style and its anchor image.
///
/// Each judging turn sends the anchor and the asset side by side, in one
/// user message before the question, because the question is a comparison.
/// Handed the asset alone, the model has nothing to compare it to and grades
/// craft instead, which is exactly what the prompt forbids.
pub struct VisionJudge<'a> {
    pub turns: &'a dyn AssetTurns,
    pub style_prompt: &'a str,
    /// The style anchor, PNG bytes.
    pub anchor: &'a [u8],
}

impl VisionJudge<'_> {
    /// Judge one generated asset. `hint` is one more sentence for the judge,
    /// about what to look for. `None` when the turn gave no judgement, which
    /// the gate treats as no opinion rather than as approval.
    pub async fn judge_entry(
        &self,
        entry: &AssetEntry,
        image: &[u8],
        hint: Option<&str>,
    ) -> Result<Option<AssetJudgement>, TurnError> {
        let prompt = judge_prompt(&entry.prompt, self.style_prompt, Some(entry.kind), hint);
        self.judge_image(prompt, image).await
    }

    /// Judge a transition set, shown laid out as a small map.
    pub async fn judge_transition(
        &self,
        spec: &AssetSpec,
        t: &TransitionEntry,
        image: &[u8],
    ) -> Result<Option<AssetJudgement>, TurnError> {
        let name = |id: Option<&str>| -> String {
            let e = id.and_then(|id| spec.entries.iter().find(|x| x.id == id));
            e.and_then(|e| e.drawn.as_deref().filter(|d| !d.is_empty()))
                .or_else(|| e.map(|e| e.prompt.as_str()).filter(|p| !p.is_empty()))
                .or(id)
                .unwrap_or("")
                .to_string()
        };
        let subject = match t.view {
            TransitionView::Top => format!(
                "{} meeting {}, as edge tiles",
                name(Some(&t.a)),
                name(t.b.as_deref())
            ),
            TransitionView::Side => format!(
                "platform ground of {}{}",
                name(Some(&t.a)),
                match t.cap.as_deref().filter(|c| !c.is_empty()) {
                    Some(cap) => format!(" with {} on top", name(Some(cap))),
                    None => String::new(),
                }
            ),
        };
        let hint = match t.view {
            TransitionView::Side => format!("{TRANSITION_HINT}{SIDE_HINT}"),
            TransitionView::Top => TRANSITION_HINT.to_string(),
        };
        let prompt = judge_prompt(&subject, self.style_prompt, None, Some(&hint));
        self.judge_image(prompt, image).await
    }

    /// One judging turn: the anchor, then `image`, then `prompt`. The verdict
    /// is the turn's last call.
    async fn judge_image(
        &self,
        prompt: String,
        image: &[u8],
    ) -> Result<Option<AssetJudgement>, TurnError> {
        let calls = self
            .turns
            .forced_turn(ForcedTurn {
                kind: "asset.judge",
                prompt,
                images: vec![self.anchor, image],
                tool: submit_asset_judgement_tool(),
            })
            .await?;
        Ok(calls.last().and_then(|args| parse_judgement(Some(args))))
    }
}

/// What the generation loop needs to ask the judge.
pub struct JudgeDeps<'a> {
    /// The job's choice (`vision_judge`). A forced ask runs the judge anyway.
    pub enabled: bool,
    pub judge: VisionJudge<'a>,
}

/// What came of asking the judge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JudgeOutcome {
    /// `None` when the judge did not run or could not: "no opinion", never
    /// approval.
    pub verdict: Option<AssetJudgement>,
    /// Why it could not, when it was asked and failed.
    pub unavailable: Option<String>,
}

/// Run the judge if it is wanted, or `force`d, and possible.
///
/// A judge that fails is no opinion, not a failed asset. The judge is the
/// job's chat model, and that model being down (still loading, or pushed out
/// of memory by the image backend) once cost a run two good sprites that had
/// already passed every mechanical check. The caller records `unavailable`
/// so the report can say which assets nobody looked at. A cancelled run is
/// still an error.
pub async fn maybe_judge(
    entry: &AssetEntry,
    image: &[u8],
    deps: &JudgeDeps<'_>,
    force: bool,
    hint: Option<&str>,
) -> Result<JudgeOutcome, TurnError> {
    let none = JudgeOutcome {
        verdict: None,
        unavailable: None,
    };
    if !deps.judge.turns.vision_supported() || (!deps.enabled && !force) {
        return Ok(none);
    }
    match deps.judge.judge_entry(entry, image, hint).await {
        Ok(verdict) => Ok(JudgeOutcome {
            verdict,
            unavailable: None,
        }),
        Err(TurnError::Cancelled) => Err(TurnError::Cancelled),
        Err(TurnError::Failed(why)) => Ok(JudgeOutcome {
            verdict: None,
            unavailable: Some(why),
        }),
    }
}

/// The degradation line for an asset the judge was meant to see and could
/// not.
pub fn judge_unavailable(reason: &str) -> String {
    let reason = reason.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    format!("not checked by the judge — {reason}")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::deps::fake::FakeTurns;
    use super::super::spec::fixtures;
    use super::*;
    use crate::image_ops::stats::ImageStats;

    const ALL: [CheckName; 5] = [
        CheckName::AlphaLow,
        CheckName::AlphaHigh,
        CheckName::Entropy,
        CheckName::PaletteDistance,
        CheckName::Seam,
    ];

    fn report(failed: &[CheckName], palette_distance: f32) -> CheckReport {
        CheckReport {
            passed: failed.is_empty(),
            stats: ImageStats {
                alpha: 0.5,
                entropy: 3.0,
                palette_distance,
                keyed: None,
                seam: None,
            },
            failed: failed.to_vec(),
        }
    }

    fn entry() -> AssetEntry {
        let mut e = fixtures::entry("e");
        e.prompt = "a sword".into();
        e
    }

    #[test]
    fn every_check_has_an_amendment_and_a_label() {
        // A check with no amendment retries with the identical prompt, which
        // is the most expensive way to produce the same bad image three times.
        for name in ALL {
            let a = retry_amendment(name);
            assert!(a.positive.is_some() || a.negative.is_some(), "{name:?}");
            assert!(!check_label(name).is_empty());
        }
    }

    #[test]
    fn alpha_high_asks_for_an_empty_margin_rather_than_forbidding_one() {
        // The bug that lost all four assets of the first real run.
        let a = retry_amendment(CheckName::AlphaHigh);
        let pos = a.positive.unwrap_or("");
        assert!(["empty", "margin", "alone"].iter().any(|w| pos.contains(w)));
        assert!(!a.negative.unwrap_or("").contains("flat background"));
    }

    #[test]
    fn off_style_asks_for_a_limited_palette_rather_than_forbidding_one() {
        let a = retry_amendment(CheckName::PaletteDistance);
        assert!(a.positive.unwrap_or("").contains("limited palette"));
        assert!(!a.negative.unwrap_or("").contains("limited palette"));
    }

    #[test]
    fn the_two_alpha_failures_push_in_opposite_directions() {
        assert!(retry_amendment(CheckName::AlphaLow)
            .negative
            .unwrap()
            .contains("blank"));
        assert!(retry_amendment(CheckName::AlphaHigh)
            .positive
            .unwrap()
            .contains("empty"));
    }

    #[test]
    fn a_retry_puts_what_we_want_in_the_prompt_and_what_we_do_not_in_the_negative() {
        let r = amend_for_retry(
            "a sword",
            "no rust",
            &[CheckName::AlphaHigh],
            "flat pixel art",
        );
        assert!(r.prompt.contains("a sword"));
        assert!(r
            .prompt
            .contains(retry_amendment(CheckName::AlphaHigh).positive.unwrap()));
        assert!(r.negative_prompt.contains("no rust"));
        assert!(r.negative_prompt.contains("full frame"));
        assert!(!r.negative_prompt.contains("wide empty margins"));
    }

    #[test]
    fn a_retry_appends_one_amendment_per_failure() {
        let r = amend_for_retry(
            "a sword",
            "",
            &[CheckName::AlphaLow, CheckName::Entropy],
            "x",
        );
        assert!(r.negative_prompt.contains("blank"));
        assert!(r.negative_prompt.contains("featureless"));
    }

    #[test]
    fn an_off_style_retry_says_the_style_again_in_the_prompt() {
        let r = amend_for_retry(
            "a sword",
            "",
            &[CheckName::PaletteDistance],
            "flat pixel art",
        );
        assert!(r.prompt.contains("flat pixel art"));
        assert!(r.prompt.contains("limited palette"));
        assert!(!r.negative_prompt.contains("flat pixel art"));
    }

    #[test]
    fn a_failure_with_no_positive_amendment_leaves_the_prompt_alone() {
        let r = amend_for_retry("a sword", "", &[CheckName::Entropy], "flat pixel art");
        assert_eq!(r.prompt, "a sword");
    }

    #[test]
    fn a_retry_with_no_base_negative_has_no_stray_commas() {
        let n = amend_for_retry("a sword", "", &[CheckName::Entropy], "x").negative_prompt;
        assert!(!n.starts_with(','));
        assert!(!n.trim_end().ends_with(','));
        assert!(!n.contains(", ,") && !n.contains(",,"));
        assert_eq!(n, "featureless, flat, low detail, plain, empty");
    }

    #[test]
    fn better_report_takes_the_first_when_there_is_nothing_to_compare() {
        let r = report(&[CheckName::Entropy], 0.0);
        assert!(std::ptr::eq(better_report(None, &r), &r));
    }

    #[test]
    fn better_report_prefers_fewer_failures() {
        let one = report(&[CheckName::Entropy], 0.0);
        let three = report(
            &[
                CheckName::AlphaLow,
                CheckName::Entropy,
                CheckName::PaletteDistance,
            ],
            0.0,
        );
        assert!(std::ptr::eq(better_report(Some(&three), &one), &one));
        assert!(std::ptr::eq(better_report(Some(&one), &three), &one));
    }

    #[test]
    fn better_report_breaks_a_tie_on_palette_distance() {
        let near = report(&[CheckName::Entropy], 0.02);
        let far = report(&[CheckName::Entropy], 0.9);
        assert!(std::ptr::eq(better_report(Some(&far), &near), &near));
        assert!(std::ptr::eq(better_report(Some(&near), &far), &near));
    }

    #[test]
    fn better_report_keeps_the_incumbent_when_neither_is_better() {
        let a = report(&[CheckName::Entropy], 0.1);
        let b = report(&[CheckName::Entropy], 0.1);
        assert!(std::ptr::eq(better_report(Some(&a), &b), &a));
    }

    #[test]
    fn a_rejecting_judge_gives_the_reason() {
        let j = AssetJudgement {
            ok: false,
            reason: "that is a hammer".into(),
        };
        assert_eq!(
            rejection_reason(&report(&[], 0.0), Some(&j)),
            "that is a hammer"
        );
    }

    #[test]
    fn failed_checks_are_described_in_words_a_user_can_act_on() {
        let r = rejection_reason(&report(&[CheckName::AlphaHigh], 0.0), None);
        assert!(r.contains("background was never removed"));
    }

    #[test]
    fn an_approving_judge_is_ignored() {
        let j = AssetJudgement {
            ok: true,
            reason: "fine".into(),
        };
        assert_eq!(
            rejection_reason(&report(&[CheckName::Entropy], 0.0), Some(&j)),
            describe_failures(&[CheckName::Entropy])
        );
    }

    #[test]
    fn a_retry_seed_is_fresh_and_31_bit_each_time() {
        let seeds: std::collections::HashSet<u64> = (0..20).map(|_| retry_seed()).collect();
        assert!(seeds.len() > 15);
        assert!(seeds.iter().all(|s| *s < (1 << 31)));
    }

    fn deps<'a>(turns: &'a FakeTurns, enabled: bool) -> JudgeDeps<'a> {
        JudgeDeps {
            enabled,
            judge: VisionJudge {
                turns,
                style_prompt: "flat pixel art",
                anchor: &[9],
            },
        }
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn the_judge_runs_when_wanted_and_possible_with_the_anchor_first() {
        let turns = FakeTurns::new(true).call(json!({ "ok": true, "reason": "looks right" }));
        let v = block_on(maybe_judge(
            &entry(),
            &[1],
            &deps(&turns, true),
            false,
            None,
        ))
        .unwrap();
        assert_eq!(v.verdict.map(|j| j.ok), Some(true));
        let seen = turns.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].kind, "asset.judge");
        assert_eq!(seen[0].tool, "submit_asset_judgement");
        assert_eq!(seen[0].images, vec![vec![9], vec![1]]);
        assert!(seen[0]
            .prompt
            .contains("The asset is supposed to be: a sword"));
        assert!(seen[0]
            .prompt
            .contains("The shared style is: flat pixel art"));
    }

    #[test]
    fn the_judge_is_skipped_when_the_model_cannot_see() {
        // Never fail an entry for a capability the user does not have.
        let turns = FakeTurns::new(false).call(json!({ "ok": false, "reason": "no" }));
        let v = block_on(maybe_judge(
            &entry(),
            &[1],
            &deps(&turns, true),
            false,
            None,
        ))
        .unwrap();
        assert_eq!(
            v,
            JudgeOutcome {
                verdict: None,
                unavailable: None
            }
        );
        assert!(turns.seen().is_empty());
    }

    #[test]
    fn the_judge_is_skipped_when_turned_off() {
        let turns = FakeTurns::new(true).call(json!({ "ok": false, "reason": "no" }));
        let v = block_on(maybe_judge(
            &entry(),
            &[1],
            &deps(&turns, false),
            false,
            None,
        ))
        .unwrap();
        assert_eq!(v.verdict, None);
        assert!(turns.seen().is_empty());
    }

    #[test]
    fn the_judge_runs_when_forced_even_when_turned_off() {
        let turns = FakeTurns::new(true).call(json!({ "ok": false, "reason": "wrong subject" }));
        let v = block_on(maybe_judge(
            &entry(),
            &[1],
            &deps(&turns, false),
            true,
            None,
        ))
        .unwrap();
        assert_eq!(v.verdict.map(|j| j.ok), Some(false));
    }

    #[test]
    fn a_judge_that_cannot_run_is_no_opinion_not_a_failure() {
        let why = "Failed to connect to the AI model. Is it still loading?";
        let turns = FakeTurns::new(true).reply(Err(TurnError::Failed(why.into())));
        let v = block_on(maybe_judge(
            &entry(),
            &[1],
            &deps(&turns, true),
            false,
            None,
        ))
        .unwrap();
        assert_eq!(
            v,
            JudgeOutcome {
                verdict: None,
                unavailable: Some(why.into())
            }
        );
    }

    #[test]
    fn the_judge_still_stops_on_cancellation() {
        let turns = FakeTurns::new(true).reply(Err(TurnError::Cancelled));
        let got = block_on(maybe_judge(
            &entry(),
            &[1],
            &deps(&turns, true),
            false,
            None,
        ));
        assert_eq!(got, Err(TurnError::Cancelled));
    }

    #[test]
    fn a_turn_that_called_nothing_is_no_opinion() {
        let turns = FakeTurns::new(true);
        let v = block_on(maybe_judge(
            &entry(),
            &[1],
            &deps(&turns, true),
            false,
            None,
        ))
        .unwrap();
        assert_eq!(v.verdict, None);
        assert_eq!(v.unavailable, None);
    }

    #[test]
    fn a_hint_reaches_the_judge() {
        let turns = FakeTurns::new(true).call(json!({ "ok": true }));
        block_on(maybe_judge(
            &entry(),
            &[1],
            &deps(&turns, true),
            false,
            Some("Look at the edges."),
        ))
        .unwrap();
        assert!(turns.seen()[0].prompt.contains("\n\nLook at the edges.\n"));
    }

    #[test]
    fn a_transition_is_judged_by_its_materials_drawn_lines() {
        let mut spec = fixtures::spec();
        let mut grass = fixtures::entry("grass");
        grass.drawn = Some("green turf".into());
        let mut dirt = fixtures::entry("dirt");
        dirt.prompt = "brown soil".into();
        spec.entries = vec![grass, dirt];
        let top = TransitionEntry {
            id: "gd".into(),
            view: TransitionView::Top,
            a: "grass".into(),
            b: Some("dirt".into()),
            cap: None,
            out: "t/gd.png".into(),
            edge: None,
            rejected: None,
            notes: None,
        };
        let side = TransitionEntry {
            view: TransitionView::Side,
            a: "dirt".into(),
            b: None,
            cap: Some("gone".into()),
            ..top.clone()
        };
        let turns = FakeTurns::new(true);
        let judge = VisionJudge {
            turns: &turns,
            style_prompt: "flat pixel art",
            anchor: &[9],
        };
        block_on(judge.judge_transition(&spec, &top, &[1])).unwrap();
        block_on(judge.judge_transition(&spec, &side, &[1])).unwrap();
        let seen = turns.seen();
        assert!(seen[0]
            .prompt
            .contains("The asset is supposed to be: green turf meeting brown soil, as edge tiles"));
        assert!(seen[0].prompt.contains(TRANSITION_HINT));
        assert!(!seen[0].prompt.contains(SIDE_HINT));
        assert!(seen[1].prompt.contains(
            "The asset is supposed to be: platform ground of brown soil with gone on top"
        ));
        assert!(seen[1]
            .prompt
            .contains(&format!("{TRANSITION_HINT}{SIDE_HINT}")));
        assert!(seen[1].prompt.contains("Answer two questions"));
    }

    #[test]
    fn an_unavailable_judge_reads_as_a_degradation() {
        assert_eq!(
            judge_unavailable("Model is still loading. \n"),
            "not checked by the judge — Model is still loading"
        );
    }
}
