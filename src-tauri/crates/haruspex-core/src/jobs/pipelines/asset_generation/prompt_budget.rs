//! Keeping a style inside the text encoder's window. Ports
//! `src/lib/agent/jobs/types/asset-generation/promptBudget.ts`.
//!
//! SD1.5 and SDXL read text with CLIP, whose window is 77 tokens. A longer
//! prompt is not refused, but the part past the window carries little weight.
//! The spec's style is added to every prompt, so a long style pushes the
//! subject itself out. Measured on SD1.5: a 637-character style drew no
//! subject at all; 239 and 107 characters drew clean sheets.

/// How much of a prompt the style may take, in characters. 240 is the
/// largest size that made a usable anchor.
pub const STYLE_BUDGET_CHARS: usize = 240;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FittedStyle {
    pub text: String,
    /// Something was dropped, so the report can say so.
    pub truncated: bool,
}

/// A string's length as JavaScript counts it (UTF-16 code units), so the
/// budget cuts where the window's does.
pub(crate) fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// The leading clauses of a style that fit the budget.
///
/// Cut at clause boundaries, never inside a clause: a half clause reads as an
/// instruction. The opening clauses are kept because they decide the medium.
pub fn fit_style(style: &str, budget: usize) -> FittedStyle {
    let trimmed = style.trim();
    if js_len(trimmed) <= budget {
        return FittedStyle {
            text: trimmed.to_string(),
            truncated: false,
        };
    }

    // A semicolon is a clause break too.
    let replaced = trimmed.replace(';', ",");
    let clauses: Vec<&str> = replaced
        .split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .collect();

    let mut kept: Vec<&str> = Vec::new();
    let mut used = 0;
    for clause in &clauses {
        let cost = js_len(clause) + if kept.is_empty() { 0 } else { 2 };
        if used + cost > budget {
            break;
        }
        kept.push(clause);
        used += cost;
    }

    // One clause longer than the whole budget: keep it, since a style of
    // nothing loses the medium.
    if kept.is_empty() && !clauses.is_empty() {
        return FittedStyle {
            text: clauses[0].to_string(),
            truncated: true,
        };
    }
    FittedStyle {
        text: kept.join(", "),
        truncated: kept.len() < clauses.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The style from the run that showed the problem: 637 characters.
    const LONG: &str = concat!(
        "16-bit era top-down pixel art for a roguelike, 32x32 pixel scale, crisp chunky pixels ",
        "with hard pixel edges, strictly no anti-aliasing and no blurring; near-orthogonal ",
        "top-down view with a slight 3/4 tilt so object tops and bases both read; desaturated ",
        "post-apocalyptic palette of ash grey, rust orange-brown, faded olive drab, dusty beige ",
        "and oxidised teal, with rare sickly toxic-green and warning-red accents; bold near-black ",
        "1px outline on every silhouette; flat limited shading of two or three tones per surface ",
        "plus a single dithered shadow puddle underneath; overhead daylight from the upper left ",
        "with short dark occlusion shadows"
    );

    fn fit(s: &str) -> FittedStyle {
        fit_style(s, STYLE_BUDGET_CHARS)
    }

    #[test]
    fn leaves_a_style_that_already_fits_alone() {
        let short = "16-bit pixel art, flat shading, bold dark outline";
        assert_eq!(
            fit(short),
            FittedStyle {
                text: short.into(),
                truncated: false
            }
        );
    }

    #[test]
    fn trims_a_style_that_would_push_the_subject_out() {
        let fitted = fit(LONG);
        assert!(fitted.truncated);
        assert!(js_len(&fitted.text) <= STYLE_BUDGET_CHARS);
    }

    #[test]
    fn keeps_the_opening_clauses() {
        assert!(fit(LONG).text.starts_with("16-bit era top-down pixel art"));
    }

    #[test]
    fn never_cuts_mid_clause() {
        let text = fit(LONG).text;
        let replaced = LONG.replace(';', ",");
        let clauses: Vec<&str> = replaced.split(',').map(str::trim).collect();
        for kept in text.split(", ") {
            assert!(clauses.contains(&kept), "{kept}");
        }
    }

    #[test]
    fn treats_a_semicolon_as_a_clause_break() {
        let with_semis = format!("{}; {}", "a".repeat(200), "b".repeat(200));
        let fitted = fit(&with_semis);
        assert!(fitted.truncated);
        assert_eq!(fitted.text, "a".repeat(200));
    }

    #[test]
    fn keeps_one_over_long_clause_rather_than_nothing() {
        let single = "x".repeat(STYLE_BUDGET_CHARS * 2);
        let fitted = fit(&single);
        assert_eq!(fitted.text, single);
        assert!(fitted.truncated);
    }

    #[test]
    fn handles_an_empty_style_without_inventing_one() {
        let empty = FittedStyle {
            text: String::new(),
            truncated: false,
        };
        assert_eq!(fit(""), empty);
        assert_eq!(fit("   "), empty);
    }

    #[test]
    fn honours_a_caller_supplied_budget() {
        assert!(js_len(&fit_style(LONG, 60).text) <= 60);
    }

    #[test]
    fn the_derivation_prompt_says_the_window_it_has_to_fit() {
        let p = super::super::prompts::spec_derivation_prompt("a roguelike", "assets/spec.json");
        assert!(p.contains("77 tokens"));
        assert!(p.contains("SHORT"));
    }
}
