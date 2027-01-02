//! Services the desktop app and a server binary share, with no Tauri in
//! them. `haruspex-core` holds the agent, the database and the HTTP API and
//! reaches the operating system through traits; this crate holds what
//! implements them there, with plain constructors, so a process with no
//! window can build the same core the desktop app builds.

pub use haruspex_core::{
    db, file_util, hash_util, model_fit, net_auth, sync_util, text_util, time_util, wsl_path,
};

pub mod ace;
pub mod agent_feedback;
pub mod app_log;
pub mod app_toolchest;
pub mod audio_cache;
pub mod backup;
pub mod blob_cache;
pub mod camera;
pub mod code;
pub mod comfy;
pub mod comfy_models;
pub mod command_run;
pub mod command_sandbox;
pub mod command_scope;
pub mod dav;
pub mod dictation;
pub mod email;
pub mod env_util;
pub mod feedback;
pub mod fs_tools;
pub mod hardware;
pub mod host_tools;
pub mod housekeeping;
pub mod http_util;
pub mod image_cache;
pub mod image_engine;
pub mod image_models;
pub mod inference;
pub mod lemonade;
pub mod links;
pub mod lint;
pub mod loopback;
pub mod mcp;
pub mod media_env;
pub mod media_files;
pub mod memory;
pub mod mime;
pub mod models;
pub mod net_util;
pub mod notebook_files;
pub mod notebook_links;
pub mod oauth_redirect;
pub mod onnx;
pub mod orphans;
pub mod owner;
pub mod pixel_digits;
pub mod pocket_tts;
pub mod preview;
pub mod process_util;
pub mod proxy;
#[cfg(any(windows, test))]
pub mod python_container;
#[cfg(any(test, feature = "test-util"))]
pub mod registry_check;
pub mod rerank;
pub mod runtimes;
pub mod secrets;
pub mod server;
pub mod server_util;
pub mod shell;
pub mod sidecar_process;
pub mod sidecar_util;
pub mod skills;
pub mod speech_server;
pub mod stt;
pub mod tasks;
pub mod toolchest;
pub mod tts;
pub mod video;
pub mod voice;
pub mod voices;
pub mod wav;
pub mod weather;
#[cfg(target_os = "linux")]
pub mod webkit_gpu;
pub mod whisper;

#[cfg(test)]
mod test_util;

#[cfg(test)]
mod version_tests {
    /// The health endpoint and the MCP handshake report this crate's
    /// version as the app's, so release-please bumps all three crates
    /// together (`release-please-config.json`).
    #[test]
    fn this_crate_core_and_the_server_carry_the_app_version() {
        let version_of = |path: &str| {
            let text = std::fs::read_to_string(path).unwrap();
            text.lines()
                .find_map(|l| l.strip_prefix("version = \""))
                .and_then(|v| v.strip_suffix('"'))
                .unwrap()
                .to_string()
        };
        let root = env!("CARGO_MANIFEST_DIR");
        let app = version_of(&format!("{root}/../../Cargo.toml"));
        assert_eq!(env!("CARGO_PKG_VERSION"), app);
        assert_eq!(
            version_of(&format!("{root}/../haruspex-core/Cargo.toml")),
            app
        );
        assert_eq!(
            version_of(&format!("{root}/../haruspex-server/Cargo.toml")),
            app
        );
    }
}
