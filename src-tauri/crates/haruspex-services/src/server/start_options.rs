//! What a start of the local model server is asked for, and where that comes
//! from when no page is there to ask.
//!
//! The page starts the server with the user's choices from Settings →
//! Inference (`startServer` in `src/lib/stores/llamaServer.svelte.ts`). A
//! start into the tray has no page, so Rust reads the same choices from the
//! settings in SQLite. Both end in a [`StartRequest`], and a request equal to
//! the one the server is already running under starts nothing: the page that
//! opens later asks for what the tray start already gave it.

use serde_json::Value;

/// The context size a start gets when Settings has never saved one.
/// `DEFAULT_CONTEXT_SIZE` in `src/lib/stores/settings/defaults.ts`.
pub const DEFAULT_CONTEXT_SIZE: u32 = 32768;

/// The user's choices for one start: `start_server`'s arguments after the
/// model, with the defaults the page's settings have filled in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartOptions {
    pub ctx_size: u32,
    /// Settings → Inference → Extra llama-server arguments, split.
    pub extra_args: Vec<String>,
    /// The preference only: the start ANDs it with what the model can do.
    pub mtp: bool,
    /// Keep the vision projector in system RAM.
    pub mmproj_on_cpu: bool,
    /// Let models use system RAM.
    pub ram_offload: bool,
    /// Concurrent streams.
    pub parallel: u32,
    /// `"q4_0"`, `"q8_0"` or `"f16"`.
    pub kv_cache_quant: String,
}

impl Default for StartOptions {
    /// What a new install's settings ask for (`defaults.ts`).
    fn default() -> Self {
        Self {
            ctx_size: DEFAULT_CONTEXT_SIZE,
            extra_args: Vec::new(),
            mtp: true,
            mmproj_on_cpu: false,
            ram_offload: false,
            parallel: 1,
            kv_cache_quant: "q8_0".to_string(),
        }
    }
}

impl StartOptions {
    /// The options the page would pass, read from the Inference settings
    /// section. A setting never saved, or saved as the wrong type, is its
    /// default.
    pub fn from_settings(inference: Option<&Value>) -> Self {
        let defaults = Self::default();
        let get = |key: &str| inference.and_then(|section| section.get(key));
        let flag = |key: &str, default: bool| get(key).and_then(Value::as_bool).unwrap_or(default);
        let number = |key: &str, default: u32| {
            get(key)
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(default)
        };
        Self {
            ctx_size: number("contextSize", defaults.ctx_size),
            extra_args: get("llamaServerExtraArgs")
                .and_then(Value::as_str)
                .map(split_server_args)
                .unwrap_or_default(),
            mtp: flag("mtpEnabled", defaults.mtp),
            mmproj_on_cpu: flag("visionProjectorInSystemRam", defaults.mmproj_on_cpu),
            ram_offload: flag("allowSpillToSystemRam", defaults.ram_offload),
            parallel: number("localParallelSlots", defaults.parallel),
            kv_cache_quant: get("kvCacheQuant")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or(defaults.kv_cache_quant),
        }
    }
}

/// Whether the settings say inference runs on this computer. The page's
/// rule: remote only when the mode is `remote` and a server address is set.
pub fn uses_local_server(inference: Option<&Value>) -> bool {
    let backend = inference.and_then(|section| section.get("inferenceBackend"));
    let text = |key: &str| {
        backend
            .and_then(|b| b.get(key))
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    !(text("mode") == "remote" && !text("remoteBaseUrl").trim().is_empty())
}

/// The model the user last made active, by file name.
pub fn active_model_filename(inference: Option<&Value>) -> Option<&str> {
    inference
        .and_then(|section| section.get("activeLocalModelFilename"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
}

/// Split the "Extra llama-server arguments" setting into argv entries.
///
/// Whitespace separates arguments; single or double quotes group one that
/// contains spaces, and are removed. Backslashes are kept as typed, never
/// treated as escapes: the most likely thing to paste here is an
/// `--override-tensor` regex such as `blk\.(1|2)\.ffn_.*_exps=CPU`, and a
/// shell-style parser would eat its backslashes. An unclosed quote runs to the
/// end of the string. The same rules as `splitServerArgs` in
/// `src/lib/inference/serverArgs.ts`.
pub fn split_server_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_arg = false;
    let mut quote: Option<char> = None;
    for ch in text.chars() {
        match quote {
            Some(open) if ch == open => quote = None,
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                in_arg = true;
            }
            None if ch.is_whitespace() => {
                if in_arg {
                    args.push(std::mem::take(&mut current));
                }
                current.clear();
                in_arg = false;
            }
            None => {
                current.push(ch);
                in_arg = true;
            }
        }
    }
    if in_arg {
        args.push(current);
    }
    args
}

/// One start as asked: the model, the user's choices, and the page origin the
/// server answers. Kept while the server runs, to tell a repeat of the same
/// request from a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartRequest {
    pub model_path: String,
    pub options: StartOptions,
    pub cors_origin: Option<String>,
}

/// The origin a packaged app's page has: `tauri://localhost` on Linux and
/// macOS; on Windows `http://tauri.localhost`, or `https` when the window is
/// set to use it.
pub fn packaged_origin(windows: bool, https_scheme: bool) -> &'static str {
    match (windows, https_scheme) {
        (false, _) => "tauri://localhost",
        (true, false) => "http://tauri.localhost",
        (true, true) => "https://tauri.localhost",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nothing_saved_is_what_a_new_install_asks_for() {
        assert_eq!(StartOptions::from_settings(None), StartOptions::default());
        assert_eq!(
            StartOptions::from_settings(Some(&json!({}))),
            StartOptions {
                ctx_size: 32768,
                extra_args: vec![],
                mtp: true,
                mmproj_on_cpu: false,
                ram_offload: false,
                parallel: 1,
                kv_cache_quant: "q8_0".into(),
            }
        );
    }

    #[test]
    fn each_setting_reaches_its_option() {
        let inference = json!({
            "contextSize": 65536,
            "llamaServerExtraArgs": "--threads 8 -ot \"blk\\.1=CPU\"",
            "mtpEnabled": false,
            "visionProjectorInSystemRam": true,
            "allowSpillToSystemRam": true,
            "localParallelSlots": 3,
            "kvCacheQuant": "q4_0"
        });
        assert_eq!(
            StartOptions::from_settings(Some(&inference)),
            StartOptions {
                ctx_size: 65536,
                extra_args: vec![
                    "--threads".into(),
                    "8".into(),
                    "-ot".into(),
                    "blk\\.1=CPU".into()
                ],
                mtp: false,
                mmproj_on_cpu: true,
                ram_offload: true,
                parallel: 3,
                kv_cache_quant: "q4_0".into(),
            }
        );
    }

    #[test]
    fn a_setting_of_the_wrong_type_is_its_default() {
        let inference = json!({
            "contextSize": "big",
            "mtpEnabled": "yes",
            "localParallelSlots": -2,
            "kvCacheQuant": 8,
            "llamaServerExtraArgs": ["--threads"]
        });
        assert_eq!(
            StartOptions::from_settings(Some(&inference)),
            StartOptions::default()
        );
    }

    #[test]
    fn inference_is_local_unless_a_remote_server_is_set() {
        assert!(uses_local_server(None));
        assert!(uses_local_server(Some(
            &json!({ "inferenceBackend": { "mode": "local" } })
        )));
        // Remote mode with no address is what the page treats as local too.
        assert!(uses_local_server(Some(
            &json!({ "inferenceBackend": { "mode": "remote", "remoteBaseUrl": " " } })
        )));
        assert!(!uses_local_server(Some(&json!({
            "inferenceBackend": { "mode": "remote", "remoteBaseUrl": "http://compute:3000/v1" }
        }))));
    }

    #[test]
    fn the_active_model_is_named_only_when_one_is_saved() {
        assert_eq!(active_model_filename(None), None);
        assert_eq!(
            active_model_filename(Some(&json!({ "activeLocalModelFilename": "" }))),
            None
        );
        assert_eq!(
            active_model_filename(Some(&json!({ "activeLocalModelFilename": "qwen.gguf" }))),
            Some("qwen.gguf")
        );
    }

    // The cases of `src/lib/inference/serverArgs.test.ts`.
    #[test]
    fn extra_arguments_split_as_the_page_splits_them() {
        assert_eq!(
            split_server_args("  --n-cpu-moe 10\t--threads  8\n"),
            ["--n-cpu-moe", "10", "--threads", "8"]
        );
        assert!(split_server_args("").is_empty());
        assert!(split_server_args("   ").is_empty());
        assert_eq!(
            split_server_args("--alias \"my model\" --x 'a b'"),
            ["--alias", "my model", "--x", "a b"]
        );
        assert_eq!(
            split_server_args("-ot \"blk\\.(1|2)\\.ffn_.*_exps=CPU\""),
            ["-ot", "blk\\.(1|2)\\.ffn_.*_exps=CPU"]
        );
        assert_eq!(
            split_server_args("--chat-template-kwargs ''"),
            ["--chat-template-kwargs", ""]
        );
    }

    #[test]
    fn a_packaged_page_has_its_platforms_origin() {
        assert_eq!(packaged_origin(false, false), "tauri://localhost");
        assert_eq!(packaged_origin(true, false), "http://tauri.localhost");
        assert_eq!(packaged_origin(true, true), "https://tauri.localhost");
    }
}
