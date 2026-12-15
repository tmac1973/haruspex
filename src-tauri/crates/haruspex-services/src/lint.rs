//! Python lint with the bundled ruff (`haruspex-ruff`): a file a turn
//! wrote, for the `<diagnostics>` its result carries, and the code core's
//! `run_python` is about to run, refused when ruff finds a bug ([`RuffLinter`],
//! core's `python_lint::PythonLinter`); and a snippet the window's Python
//! sandbox is about to run ([`lint_python_source`]). All are advisory: a missing ruff,
//! a crash or output that isn't its JSON gives no diagnostics, never an
//! error.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
pub use haruspex_core::python_lint::LintDiagnostic;

use crate::fs_tools::{resolve_in_workdir, workdir_path};

/// Syntax errors (E9*) and pyflakes (F*) only, so style noise doesn't drown
/// the signal.
const FILE_LINT_SELECT: &str = "--select=E9,F";

/// Core's Python linter, on the bundled ruff.
pub struct RuffLinter;

#[async_trait]
impl haruspex_core::python_lint::PythonLinter for RuffLinter {
    async fn lint_file(&self, path: &Path) -> Vec<LintDiagnostic> {
        lint_file(path).await
    }

    /// Each `run_python` is a fresh process, so no name is left over from an
    /// earlier run: no builtins to declare.
    async fn lint_source(&self, code: &str) -> Vec<LintDiagnostic> {
        lint_python_source(code, &[]).await
    }
}

/// Run ruff against the file at `path` and return its diagnostics. Empty if
/// ruff is missing, crashes, or prints something that isn't its JSON.
pub async fn lint_file(path: &Path) -> Vec<LintDiagnostic> {
    let path = path.to_string_lossy();
    run_ruff(&[FILE_LINT_SELECT, path.as_ref()])
        .await
        .map(|raw| parse_ruff_diagnostics(&raw))
        .unwrap_or_default()
}

/// [`lint_file`] for `rel_path` inside `workdir`, refused outside it.
pub async fn lint_file_in(workdir: &str, rel_path: &str) -> Result<Vec<LintDiagnostic>, String> {
    let workdir = workdir_path(workdir)?;
    let abs = resolve_in_workdir(&workdir, rel_path)?;
    Ok(lint_file(&abs).await)
}

/// Run `ruff check` with JSON output plus `args`, and return its stdout.
/// `None` when the sidecar is missing or would not run; callers then
/// report no diagnostics, since lint is advisory.
async fn run_ruff(args: &[&str]) -> Option<Vec<u8>> {
    let mut sidecar = match crate::sidecar_process::sidecar_command("haruspex-ruff") {
        Ok(cmd) => cmd,
        Err(e) => {
            log::debug!("ruff sidecar unavailable: {}", e);
            return None;
        }
    };
    sidecar
        .args(["check", "--output-format=json", "--exit-zero", "--isolated"])
        .args(args);
    let output = tokio::process::Command::from(sidecar).output().await;
    match output {
        Ok(out) => Some(out.stdout),
        Err(e) => {
            log::warn!("ruff invocation failed: {}", e);
            None
        }
    }
}

/// Rule selection for the sandbox pre-run lint. Because a hit here *blocks*
/// execution, this is deliberately limited to bugs Python would surface only
/// late (after side effects) or never:
///
/// - F82 undefined names — Python raises NameError only when the line runs,
///   possibly after a fetch/write already happened.
/// - F63 comparison bugs (`is` with a literal, assert on a tuple) — run fine
///   and silently misbehave.
/// - B006 mutable default argument — runs fine, latent bug.
///
/// Syntax errors (E9/F7) are intentionally NOT included: Pyodide's compile step
/// rejects them before execution with a clear traceback and no side effects, so
/// blocking on them only duplicates what Python already reports. Style/format
/// nits (e.g. F541 f-string-without-placeholders) are excluded outright — they
/// reject runnable code and trap small models in a fix-resubmit loop.
const SANDBOX_LINT_SELECT: &str = "F63,F82,B006";

fn temp_python_path() -> PathBuf {
    let suffix = format!(
        "{:x}-{:x}",
        std::process::id(),
        crate::time_util::now_nanos()
    );
    std::env::temp_dir().join(format!("haruspex_ruff_{}.py", suffix))
}

/// Parse a `[{...}, ...]` ruff JSON payload into our flattened diagnostic
/// shape. Split out from `lint_python_source` so we can unit-test the
/// null-code → E999 mapping without spawning the sidecar.
fn parse_ruff_diagnostics(raw: &[u8]) -> Vec<LintDiagnostic> {
    let json: serde_json::Value = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let arr = match json.as_array() {
        Some(a) => a,
        None => return Vec::new(),
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let raw_code = item.get("code").and_then(|v| v.as_str()).unwrap_or("");
        let code = if raw_code.is_empty() {
            "E999".to_string()
        } else {
            raw_code.to_string()
        };
        let message = item
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let location_row = item
            .get("location")
            .and_then(|v| v.get("row"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let location_col = item
            .get("location")
            .and_then(|v| v.get("column"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let end_row = item
            .get("end_location")
            .and_then(|v| v.get("row"))
            .and_then(|v| v.as_u64())
            .unwrap_or(location_row as u64) as u32;
        let end_col = item
            .get("end_location")
            .and_then(|v| v.get("column"))
            .and_then(|v| v.as_u64())
            .unwrap_or(location_col as u64) as u32;
        let url = item
            .get("url")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        out.push(LintDiagnostic {
            code,
            message,
            line: location_row,
            column: location_col,
            end_line: end_row,
            end_column: end_col,
            url,
        });
    }
    out
}

/// Lint a snippet of Python source about to be executed in the sandbox.
/// `builtins` is the list of names already defined in the chat's persistent
/// Pyodide namespace — passed through to ruff as `--config builtins=[...]`
/// so F821 (undefined-name) doesn't false-positive on a `df.head()` follow-up
/// to a prior `df = pd.read_csv(...)`.
///
/// Returns the parsed diagnostics. On any failure (sidecar missing, ruff
/// crashed, JSON parse failed, tempfile write failed) returns an empty list —
/// lint is advisory and must never block a run.
pub async fn lint_python_source(code: &str, builtins: &[String]) -> Vec<LintDiagnostic> {
    let tmp = temp_python_path();
    if let Err(e) = tokio::fs::write(&tmp, code.as_bytes()).await {
        log::warn!("lint_python_source: tempfile write failed: {}", e);
        return Vec::new();
    }

    let builtins_json = serde_json::to_string(builtins).unwrap_or_else(|_| "[]".to_string());
    let config_arg = format!("builtins={}", builtins_json);
    let select = format!("--select={}", SANDBOX_LINT_SELECT);
    let path = tmp.to_string_lossy();

    let output = run_ruff(&[&select, "--config", &config_arg, path.as_ref()]).await;

    let _ = tokio::fs::remove_file(&tmp).await;

    output
        .map(|raw| parse_ruff_diagnostics(&raw))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_null_code_syntax_error_to_e999() {
        // Real ruff output for `def hello\n    print("Hello World")` — the
        // failure mode in the field log: ruff emits parser-level diagnostics
        // with `code: null` and the earlier filter was dropping them, so the
        // run went all the way to Pyodide before failing.
        let raw = br#"[
            {
                "cell": null,
                "code": null,
                "end_location": {"column": 1, "row": 2},
                "filename": "/tmp/x.py",
                "fix": null,
                "location": {"column": 10, "row": 1},
                "message": "SyntaxError: Expected '(', found newline",
                "noqa_row": null,
                "url": null
            }
        ]"#;
        let diags = parse_ruff_diagnostics(raw);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "E999");
        assert_eq!(diags[0].line, 1);
        assert_eq!(diags[0].column, 10);
        assert!(diags[0].message.starts_with("SyntaxError"));
        assert!(diags[0].url.is_none());
    }

    #[test]
    fn preserves_rule_codes_for_normal_diagnostics() {
        let raw = br#"[
            {
                "code": "F821",
                "message": "Undefined name `df_cleand`",
                "location": {"row": 4, "column": 7},
                "end_location": {"row": 4, "column": 16},
                "url": "https://docs.astral.sh/ruff/rules/undefined-name"
            }
        ]"#;
        let diags = parse_ruff_diagnostics(raw);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, "F821");
        assert_eq!(
            diags[0].url.as_deref(),
            Some("https://docs.astral.sh/ruff/rules/undefined-name")
        );
    }

    #[test]
    fn empty_array_returns_empty() {
        let diags = parse_ruff_diagnostics(b"[]");
        assert!(diags.is_empty());
    }

    /// With a real ruff beside the test binary (a dev checkout), a file and a
    /// snippet with an undefined name each get F821; with CI's placeholder,
    /// nothing, never an error.
    #[tokio::test]
    async fn ruff_finds_an_undefined_name_when_it_is_there() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.py"), "print(undefined_name)\n").unwrap();
        let wd = dir.path().to_string_lossy().into_owned();
        let file = lint_file_in(&wd, "a.py").await.unwrap();
        let snippet = lint_python_source("print(undefined_name)\n", &[]).await;
        let known = lint_python_source("print(df)\n", &["df".to_string()]).await;
        if file.is_empty() {
            assert!(snippet.is_empty(), "placeholder ruff gave {snippet:?}");
            return;
        }
        assert_eq!(file[0].code, "F821", "{file:?}");
        assert_eq!(snippet[0].code, "F821", "{snippet:?}");
        assert!(known.is_empty(), "{known:?}");
        use haruspex_core::python_lint::PythonLinter;
        let run = RuffLinter.lint_source("print(undefined_name)\n").await;
        assert_eq!(run[0].code, "F821", "{run:?}");
        assert!(RuffLinter.lint_source("x = 1\nprint(x)\n").await.is_empty());
    }

    #[tokio::test]
    async fn a_file_outside_the_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let wd = dir.path().to_string_lossy().into_owned();
        assert!(lint_file_in(&wd, "../../etc/passwd").await.is_err());
    }

    #[test]
    fn malformed_json_returns_empty() {
        let diags = parse_ruff_diagnostics(b"not json");
        assert!(diags.is_empty());
    }
}
