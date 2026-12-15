//! Lint for the Python files a turn writes.
//!
//! Core has no linter of its own: the host runs the bundled ruff
//! (`haruspex_services::lint::RuffLinter`) and hands it to core at start-up
//! (`HaruspexCore::set_python_linter`). After `fs_write_text` or
//! `fs_edit_text` writes a `.py` file, the tool's result gets a
//! `<diagnostics>` block with what ruff found, so the model can fix it in its
//! next step. With no linter set, or nothing found, the result is unchanged.
//!
//! `run_python` asks the same linter about its code before it runs
//! ([`pre_run_failure`]) and refuses code with a bug Python would raise only
//! late, after side effects, or never (an undefined name, say). Nothing runs
//! then, and the model gets the findings to fix.

use std::path::Path;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;

/// One finding: a flattened view of the fields ruff's
/// `--output-format=json` gives. Coordinates are 1-based, as ruff's are.
#[derive(serde::Serialize, Clone, Debug, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct LintDiagnostic {
    pub code: String,
    pub message: String,
    pub line: u32,
    pub column: u32,
    #[serde(rename = "endLine")]
    pub end_line: u32,
    #[serde(rename = "endColumn")]
    pub end_column: u32,
    pub url: Option<String>,
}

/// Lints one Python file on disk.
#[async_trait]
pub trait PythonLinter: Send + Sync {
    /// What's wrong with the file at `path`. Empty when the linter is
    /// missing or fails: lint is advisory and never fails a write.
    async fn lint_file(&self, path: &Path) -> Vec<LintDiagnostic>;

    /// What would stop `code` from running: only bugs that a run would
    /// show late or not at all. Empty when the linter is missing or fails,
    /// so a broken linter never blocks a run.
    async fn lint_source(&self, _code: &str) -> Vec<LintDiagnostic> {
        Vec::new()
    }
}

/// Where a core keeps its linter. Shared with the file-writing tools, which
/// have no other way to reach core.
pub type PythonLinterSlot = Arc<RwLock<Option<Arc<dyn PythonLinter>>>>;

/// The linter in `slot`, if one was set.
pub fn linter_in(slot: &PythonLinterSlot) -> Option<Arc<dyn PythonLinter>> {
    match slot.read() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

/// Findings shown at most; the rest are counted.
const MAX_DIAGS: usize = 20;

/// The `<diagnostics>` block to add to a write's result for `path` (shown to
/// the model as `shown`), or an empty string for a file that isn't Python,
/// no linter, or no findings.
pub async fn diagnostics_for(slot: &PythonLinterSlot, path: &Path, shown: &str) -> String {
    let is_python = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("py"));
    if !is_python {
        return String::new();
    }
    let Some(linter) = linter_in(slot) else {
        return String::new();
    };
    format_diagnostics(shown, &linter.lint_file(path).await)
}

/// The block for `diags` in file `shown`, as the window's
/// `lintPythonIfApplicable` writes it.
pub fn format_diagnostics(shown: &str, diags: &[LintDiagnostic]) -> String {
    if diags.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = diags
        .iter()
        .take(MAX_DIAGS)
        .map(|d| format!("{} [{}:{}] {}", d.code, d.line, d.column, d.message))
        .collect();
    let more = if diags.len() > MAX_DIAGS {
        format!("\n... {} more", diags.len() - MAX_DIAGS)
    } else {
        String::new()
    };
    format!(
        "\n\n<diagnostics file=\"{shown}\">\nLint errors detected — please fix:\n{}{more}\n</diagnostics>",
        lines.join("\n")
    )
}

/// The refusal `run_python` returns for `code`, or `None` when it may run:
/// no linter, or nothing found.
pub async fn pre_run_failure(slot: &PythonLinterSlot, code: &str) -> Option<String> {
    let linter = linter_in(slot)?;
    let diags = linter.lint_source(code).await;
    (!diags.is_empty()).then(|| format_pre_run_failure(&diags))
}

/// The window sandbox's `formatLintFailure`, word for word, so a model sees
/// one message wherever its Python runs.
pub fn format_pre_run_failure(diags: &[LintDiagnostic]) -> String {
    let head = if diags.len() == 1 {
        "Lint failed before running (ruff caught 1 issue). No code was executed:".to_string()
    } else {
        format!(
            "Lint failed before running (ruff caught {} issues). No code was executed:",
            diags.len()
        )
    };
    let body: Vec<String> = diags
        .iter()
        .map(|d| format!("  line {} [{}]: {}", d.line, d.code, d.message))
        .collect();
    format!(
        "{head}\n{}\n\nFix the issues above and re-call run_python. \
         If a diagnostic is a false positive, suppress it with `# noqa: <CODE>` at end of line.",
        body.join("\n")
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) struct Fixed(pub Vec<LintDiagnostic>);

    #[async_trait]
    impl PythonLinter for Fixed {
        async fn lint_file(&self, _path: &Path) -> Vec<LintDiagnostic> {
            self.0.clone()
        }

        async fn lint_source(&self, _code: &str) -> Vec<LintDiagnostic> {
            self.0.clone()
        }
    }

    pub(crate) fn diag(code: &str, line: u32) -> LintDiagnostic {
        LintDiagnostic {
            code: code.into(),
            message: "Undefined name `x`".into(),
            line,
            column: 5,
            end_line: line,
            end_column: 6,
            url: None,
        }
    }

    pub(crate) fn slot_with(diags: Vec<LintDiagnostic>) -> PythonLinterSlot {
        Arc::new(RwLock::new(Some(
            Arc::new(Fixed(diags)) as Arc<dyn PythonLinter>
        )))
    }

    #[tokio::test]
    async fn only_a_python_file_with_findings_gets_a_block() {
        let slot = slot_with(vec![diag("F821", 3)]);
        let block = diagnostics_for(&slot, Path::new("/w/a.py"), "a.py").await;
        assert_eq!(
            block,
            "\n\n<diagnostics file=\"a.py\">\nLint errors detected — please fix:\n\
             F821 [3:5] Undefined name `x`\n</diagnostics>"
        );
        assert!(!diagnostics_for(&slot, Path::new("/w/A.PY"), "A.PY")
            .await
            .is_empty());
        assert!(diagnostics_for(&slot, Path::new("/w/a.md"), "a.md")
            .await
            .is_empty());
        let clean = slot_with(Vec::new());
        assert!(diagnostics_for(&clean, Path::new("/w/a.py"), "a.py")
            .await
            .is_empty());
        let none: PythonLinterSlot = Arc::default();
        assert!(diagnostics_for(&none, Path::new("/w/a.py"), "a.py")
            .await
            .is_empty());
    }

    #[test]
    fn past_twenty_findings_the_rest_are_counted() {
        let diags: Vec<_> = (1..=23).map(|n| diag("F821", n)).collect();
        let block = format_diagnostics("a.py", &diags);
        assert!(block.contains("F821 [20:5]"));
        assert!(!block.contains("F821 [21:5]"));
        assert!(block.contains("\n... 3 more\n</diagnostics>"));
    }

    #[tokio::test]
    async fn code_with_findings_is_refused_before_it_runs() {
        let one = pre_run_failure(&slot_with(vec![diag("F821", 3)]), "print(x)")
            .await
            .unwrap();
        assert_eq!(
            one,
            "Lint failed before running (ruff caught 1 issue). No code was executed:\n  \
             line 3 [F821]: Undefined name `x`\n\nFix the issues above and re-call \
             run_python. If a diagnostic is a false positive, suppress it with \
             `# noqa: <CODE>` at end of line."
        );
        let two = pre_run_failure(&slot_with(vec![diag("F821", 1), diag("B006", 2)]), "")
            .await
            .unwrap();
        assert!(two.starts_with("Lint failed before running (ruff caught 2 issues)."));
        assert!(pre_run_failure(&slot_with(Vec::new()), "print(1)")
            .await
            .is_none());
        assert!(pre_run_failure(&Arc::default(), "print(x)").await.is_none());
    }
}
