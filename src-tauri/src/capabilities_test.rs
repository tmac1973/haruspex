//! The app's ACL as it resolves at run time, from what tauri-build wrote for
//! this build (`gen/schemas/`): which windows may call which app commands.
//!
//! Windows that run agent turns (main, `shell-*`, `code-*`) get every
//! command; secondary windows (`editor-*`, `preview-*`, `print-*`) use
//! explicit per-window allowlists in `acl/{editor,preview,print}-commands.txt`
//! so every new backend command is denied by default there. See `capabilities/`
//! and `build.rs`.
//!
//! The checks follow `RuntimeAuthority::resolve_access`, in particular that a
//! deny applies to every window whichever capability names it.

use std::collections::BTreeMap;

use tauri::utils::acl::capability::Capability;
use tauri::utils::acl::manifest::Manifest;
use tauri::utils::acl::resolved::{Resolved, ResolvedCommand};
use tauri::utils::platform::Target;

fn resolved() -> Resolved {
    let acl: BTreeMap<String, Manifest> =
        serde_json::from_str(include_str!("../gen/schemas/acl-manifests.json")).unwrap();
    let capabilities: BTreeMap<String, Capability> =
        serde_json::from_str(include_str!("../gen/schemas/capabilities.json")).unwrap();
    Resolved::resolve(&acl, capabilities, Target::current()).unwrap()
}

fn reaches(entries: Option<&Vec<ResolvedCommand>>, window: &str) -> bool {
    entries.is_some_and(|all| {
        all.iter()
            .any(|c| c.windows.iter().any(|w| w.matches(window)))
    })
}

/// Whether `window` may call app command `cmd`: not denied anywhere (a deny
/// isn't per window), and granted to `window`.
fn may_call(r: &Resolved, cmd: &str, window: &str) -> bool {
    !r.denied_commands.contains_key(cmd) && reaches(r.allowed_commands.get(cmd), window)
}

/// Every command in `command_groups!`, as build.rs reads it.
fn app_commands() -> Vec<String> {
    crate::command_groups::groups_in_source(include_str!("lib.rs"))
        .into_iter()
        .flat_map(|(_, commands)| commands)
        .collect()
}

const AGENT_WINDOWS: &[&str] = &["main", "shell-3", "code-7"];
const AGENTLESS_WINDOWS: &[&str] = &["editor-2", "print-4", "preview-9"];

#[test]
fn the_app_checks_its_own_commands() {
    assert!(resolved().has_app_acl);
}

#[test]
fn no_app_command_is_denied() {
    // A deny reaches every window, the main one included: keeping a command
    // from some windows means leaving it out of what they are granted.
    let r = resolved();
    for cmd in app_commands() {
        assert!(
            !r.denied_commands.contains_key(&cmd),
            "{cmd} is denied, so no window can call it"
        );
    }
}

#[test]
fn windows_that_run_turns_may_call_every_command() {
    let r = resolved();
    let commands = app_commands();
    assert!(commands.len() > 500, "read {} commands", commands.len());
    for cmd in &commands {
        for window in AGENT_WINDOWS {
            assert!(may_call(&r, cmd, window), "{window} can't call {cmd}");
        }
    }
}

#[test]
fn windows_that_run_no_turn_cannot_reach_secrets_processes_or_mail() {
    let r = resolved();
    for cmd in [
        "secret_get",
        "secret_set",
        "get_llama_api_key",
        "owner_client_pair",
        "peer_op",
        "shell_spawn",
        "run_command_capture",
        "mcp_run_setup_command",
        "mcp_server_logs",
        "mcp_remote_sign_in",
        "mcp_remote_sign_out",
        "mcp_remote_set_own_app",
        "mcp_remote_clear_own_app",
        "email_send",
        "email_test_connection",
        "email_test_smtp",
        "dav_list_events",
        "dav_search_contacts",
        "save_export_file",
    ] {
        for window in AGENTLESS_WINDOWS {
            assert!(!may_call(&r, cmd, window), "{window} can call {cmd}");
        }
    }
}

#[test]
fn windows_that_run_no_turn_keep_only_their_allowlist() {
    let r = resolved();
    // Each secondary window gets only what its own page and bootstrap use.
    for cmd in [
        "webview_store_load",
        "webview_store_seed",
        "webview_store_set",
        "inference_release_window",
    ] {
        for window in AGENTLESS_WINDOWS {
            assert!(may_call(&r, cmd, window), "{window} can't call {cmd}");
        }
    }
    assert!(may_call(&r, "editor_read_file", "editor-2"));
    assert!(may_call(&r, "editor_save_file", "editor-2"));
    assert!(!may_call(&r, "editor_read_file", "preview-9"));
    assert!(!may_call(&r, "editor_read_file", "print-4"));

    assert!(may_call(&r, "open_url", "preview-9"));
    assert!(may_call(&r, "preview_serve", "preview-9"));
    assert!(may_call(&r, "preview_frame", "preview-9"));
    assert!(!may_call(&r, "preview_snapshot", "preview-9"));
    assert!(!may_call(&r, "preview_console", "preview-9"));
    assert!(!may_call(&r, "preview_act", "preview-9"));
    assert!(!may_call(&r, "fs_write_text", "preview-9"));
    assert!(!may_call(&r, "fs_delete", "preview-9"));

    assert!(may_call(&r, "print_document", "print-4"));
    assert!(may_call(&r, "print_run", "print-4"));
    assert!(!may_call(&r, "fs_write_text", "print-4"));
    assert!(!may_call(&r, "open_url", "print-4"));

    // Destructive or unrelated commands stay denied across all secondary windows.
    for cmd in ["fs_delete", "video_render_start", "memory_count"] {
        if !app_commands().iter().any(|c| c == cmd) {
            continue;
        }
        for window in AGENTLESS_WINDOWS {
            assert!(!may_call(&r, cmd, window), "{window} can call {cmd}");
        }
    }
}

#[test]
fn every_secret_command_is_denied_to_windows_that_run_no_turn() {
    // Allowlist-by-default guarantees every secret/control command stays denied.
    let r = resolved();
    let sensitive = [
        "secret_",
        "owner_client",
        "google_sign_",
        "peer_op",
        "remote_start",
    ];
    for cmd in app_commands()
        .iter()
        .filter(|c| sensitive.iter().any(|s| c.starts_with(s)))
    {
        for window in AGENTLESS_WINDOWS {
            assert!(!may_call(&r, cmd, window), "{window} can call {cmd}");
        }
    }
}
