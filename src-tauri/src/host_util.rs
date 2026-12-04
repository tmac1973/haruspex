//! [`host_name`] (core's), for the webview.

pub use haruspex_core::host_util::host_name;

/// [`host_name`], for the webview.
#[tauri::command]
pub fn system_host_name() -> String {
    host_name()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_webview_gets_the_same_name() {
        assert_eq!(system_host_name(), host_name());
    }
}
