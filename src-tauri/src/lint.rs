//! Python lint lives in `haruspex-services` (see its `lint` module). This
//! module re-exports it and adds the window's commands.

pub use haruspex_services::lint::*;

/// Run ruff against a single file inside `workdir` and return its
/// diagnostics. Limited to syntax errors (E9*) and pyflakes (F*).
#[tauri::command]
pub async fn fs_lint_python(
    workdir: String,
    rel_path: String,
) -> Result<Vec<LintDiagnostic>, String> {
    lint_file_in(&workdir, &rel_path).await
}

/// Lint a snippet of Python source about to be executed in the sandbox,
/// with `builtins` the names its namespace already defines.
#[tauri::command]
pub async fn lint_python_source(
    code: String,
    builtins: Vec<String>,
) -> Result<Vec<LintDiagnostic>, String> {
    Ok(haruspex_services::lint::lint_python_source(&code, &builtins).await)
}
