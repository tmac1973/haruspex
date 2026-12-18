fn main() {
    google_oauth_client();
    github_oauth_client();
    let commands = app_commands();
    let editor_commands = allowed_commands_from("acl/editor-commands.txt", commands);
    let preview_commands = allowed_commands_from("acl/preview-commands.txt", commands);
    let print_commands = allowed_commands_from("acl/print-commands.txt", commands);
    write_command_set(
        "all-commands",
        "Every app command: for the windows that run agent turns.",
        commands.iter().copied(),
    );
    write_command_set(
        "editor-commands",
        "Explicit allowlist of commands for editor-* windows.",
        editor_commands.iter().map(String::as_str),
    );
    write_command_set(
        "preview-commands",
        "Explicit allowlist of commands for preview-* windows.",
        preview_commands.iter().map(String::as_str),
    );
    write_command_set(
        "print-commands",
        "Explicit allowlist of commands for print-* windows.",
        print_commands.iter().map(String::as_str),
    );
    let manifest = tauri_build::AppManifest::new().commands(commands);
    let mut attributes = tauri_build::Attributes::new().app_manifest(manifest);
    if embed_windows_manifest() {
        attributes = attributes
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest());
    }
    if let Err(e) = tauri_build::try_build(attributes) {
        panic!("tauri build failed: {e:#}");
    }
}

/// On Windows, `windows/app.manifest` (Common Controls v6) in every target
/// the linker makes, the test binaries too. Returns whether it did.
///
/// tauri-build links its own copy of that manifest into the app's binary
/// only. The unit-test binary links the same code, which now imports
/// `TaskDialogIndirect`, a function only Common Controls v6 has; without the
/// manifest Windows loads v5, and the binary dies before its first test
/// (`STATUS_ENTRYPOINT_NOT_FOUND`). So tauri-build is told to leave the
/// manifest out, and the linker embeds it everywhere instead.
fn embed_windows_manifest() -> bool {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || env != "msvc" {
        return false;
    }
    println!("cargo:rerun-if-changed=windows/app.manifest");
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let path = std::path::Path::new(&dir)
        .join("windows")
        .join("app.manifest");
    assert!(path.is_file(), "{} is missing", path.display());
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", path.display());
    true
}

/// Every command `src/lib.rs` registers, by its own name: the paths in each
/// `group [ … ]` of its `command_groups! { … }` block, which gives each group
/// its own `generate_handler!` (see `src/command_groups.rs`).
///
/// Naming them gives each an `allow-*` permission, and from then on a window
/// may call only what its capability grants (see `capabilities/`). Read from
/// the handler list itself, so a new command can't be left out of the sets
/// [`write_command_set`] writes.
fn app_commands() -> &'static [&'static str] {
    println!("cargo:rerun-if-changed=src/lib.rs");
    let src = std::fs::read_to_string("src/lib.rs").expect("read src/lib.rs");
    let start = src
        .find("\ncommand_groups! {")
        .expect("src/lib.rs has no command_groups!");
    let body = &src[start + "\ncommand_groups! {".len()..];
    let mut body = &body[..body.find("\n}").expect("command_groups! is not closed")];
    let mut names: Vec<&'static str> = Vec::new();
    while let Some(open) = body.find('[') {
        let close = body.find(']').expect("a command group is not closed");
        names.extend(
            body[open + 1..close]
                .split(',')
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(|path| {
                    let name = path.rsplit("::").next().unwrap_or(path);
                    assert!(
                        name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                        "command_groups! entry {path:?} is not a plain command path"
                    );
                    &*Box::leak(name.to_string().into_boxed_str())
                }),
        );
        body = &body[close + 1..];
    }
    assert!(!names.is_empty(), "command_groups! lists no commands");
    Box::leak(names.into_boxed_slice())
}

/// The commands an explicit secondary-window allowlist file names, each checked
/// against `commands` so a rename fails at build time rather than silently
/// breaking or mis-scoping a window.
fn allowed_commands_from(path: &str, commands: &[&str]) -> Vec<String> {
    println!("cargo:rerun-if-changed={path}");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let allowed: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect();
    for name in &allowed {
        assert!(
            commands.contains(&name.as_str()),
            "{path} names {name}, which is not in command_groups!"
        );
    }
    allowed
}

/// `permissions/<id>.toml`: a set granting `commands`. Generated beside
/// tauri-build's own `permissions/autogenerated/`, and like it not committed.
fn write_command_set<'a>(id: &str, description: &str, commands: impl Iterator<Item = &'a str>) {
    let allows: Vec<String> = commands
        .map(|c| format!("  \"allow-{}\",", c.replace('_', "-")))
        .collect();
    let toml = format!(
        "# Automatically generated by build.rs - DO NOT EDIT!\n\n\
         [[set]]\n\
         identifier = \"{id}\"\n\
         description = \"{description}\"\n\
         permissions = [\n{}\n]\n",
        allows.join("\n")
    );
    let path = std::path::PathBuf::from(format!("permissions/{id}.toml"));
    std::fs::create_dir_all("permissions").expect("create permissions/");
    // Only when it changed, so cargo doesn't see a new file on every build.
    if std::fs::read_to_string(&path).ok().as_deref() != Some(toml.as_str()) {
        std::fs::write(&path, toml).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    }
}

/// Compile in Haruspex's Google OAuth desktop client, when this checkout has
/// one (`google-oauth.json`, gitignored — see `docs/google-sign-in.md`).
///
/// Without it the build still works; "Sign in with Google" is just not
/// offered. The file is watched only once it exists: a `rerun-if-changed` on a
/// missing path reruns this script on every build, so after adding the file
/// for the first time, touch this one.
fn google_oauth_client() {
    oauth_client(
        "google-oauth.json",
        "HARUSPEX_GOOGLE_CLIENT_ID",
        "HARUSPEX_GOOGLE_CLIENT_SECRET",
    );
}

/// Compile in Haruspex's GitHub OAuth app, for signing in to GitHub's hosted
/// MCP server, which lets no app register itself (`github-oauth.json`,
/// gitignored, same shape as Google's; see `docs/github-sign-in.md`).
/// Without it, GitHub's hosted server asks the user for their own app.
fn github_oauth_client() {
    oauth_client(
        "github-oauth.json",
        "HARUSPEX_GITHUB_CLIENT_ID",
        "HARUSPEX_GITHUB_CLIENT_SECRET",
    );
}

/// Pass `{ "clientId", "clientSecret" }` from `path`, when it exists, to the
/// crate as two compile-time environment variables.
fn oauth_client(path: &str, id_var: &str, secret_var: &str) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    println!("cargo:rerun-if-changed={path}");
    let json: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path} is not valid JSON: {e}"));
    for (field, var) in [("clientId", id_var), ("clientSecret", secret_var)] {
        let value = json
            .get(field)
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| panic!("{path} has no \"{field}\""));
        println!("cargo:rustc-env={var}={value}");
    }
}
