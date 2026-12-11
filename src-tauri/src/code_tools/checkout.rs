pub use haruspex_services::code::checkout::*;

#[tauri::command]
pub fn code_checkout_find(repo: String, roots: Vec<String>) -> Option<String> {
    find(&repo, &roots)
}
