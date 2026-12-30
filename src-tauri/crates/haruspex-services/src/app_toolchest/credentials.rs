//! A project's git access to its App Toolchest app.
//!
//! The token is in a file of its own, one line as `git credential-store`
//! writes it, and never in the repository: its config names the file and the
//! app's address without the token. On the host the file is in Haruspex's
//! data folder, which a model's command may not name unasked
//! (`tools::native::boundary`); a project in a WSL distro keeps it inside the
//! distro, where that git can read it ([`WSL_DIR`], guarded the same way).
//!
//! A server whose certificate is signed by an authority of its own has that
//! one beside the credential, and git is told to trust it for the app.
//!
//! The settings are for the app's own address alone, so the repository's
//! other remotes keep the user's helpers, on the same host too.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use base64::Engine;

use super::types::AppConnection;
use crate::code::git::{self, Place, GIT_TIMEOUT};
pub use crate::command_run::APP_TOOLCHEST_WSL_DIR as WSL_DIR;

/// The remote a project pushes to its app through.
pub const REMOTE: &str = "toolchest";

/// Writes stdin to `~/$1/$2` for the user alone and prints that path.
pub(super) const WSL_SAVE: &str = r#"umask 077
d=$HOME/$1
mkdir -p -- "$d" && cat > "$d/$2.new" && mv -f -- "$d/$2.new" "$d/$2" && printf '%s' "$d/$2""#;

pub(super) const WSL_REMOVE: &str = r#"rm -f -- "$HOME/$1/$2" "$HOME/$1/$2.pem""#;

/// What git needs to reach an app: files, as git in the project's place
/// spells them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    pub credential: String,
    /// The server's own authority, when it has one.
    pub certificate: Option<String>,
}

/// The file of target `id`'s certificate, beside its credential.
fn certificate_of(id: &str) -> String {
    format!("{id}.pem")
}

fn dir_in(data_dir: &Path) -> PathBuf {
    data_dir.join("app-toolchest").join("git")
}

/// Where a WSL project's token is kept as well, so that it can be blanked
/// out of what a command prints without starting the distro to read it.
fn secret_key(id: &str) -> String {
    format!("deploy:{id}")
}

/// `text` with every token seen this session taken out.
pub fn scrub(text: &str) -> String {
    let known = crate::secrets::known_values();
    crate::text_util::redact_secrets(text, &known)
}

/// Keep the token out of logs, errors and command output from now on, also
/// as the header git sends it in.
fn hide(username: &str, token: &str) {
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{token}"));
    crate::secrets::note_values(&[token.to_string(), basic]);
}

/// Take the token of a new connection out of everything said later. Called
/// before anything else is done with it.
pub fn hide_connection(c: &AppConnection) {
    hide(&c.username, &c.token);
}

/// Take the token in an address an older set-up left out of what is said.
pub(super) fn hide_url(url: &str) {
    if let Some((username, token)) = user_and_token(url) {
        hide(&username, &token);
    }
}

/// The credential as `git credential-store` keeps one: the server's address
/// with the user and token in it.
fn line(c: &AppConnection) -> Result<String, String> {
    let bad = |_| "App Toolchest's git address can't be used.".to_string();
    let mut url = url::Url::parse(&c.git_url).map_err(|_| bad(()))?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return Err(bad(()));
    }
    url.set_path("");
    url.set_query(None);
    url.set_fragment(None);
    url.set_username(&c.username).map_err(bad)?;
    url.set_password(Some(&c.token)).map_err(bad)?;
    Ok(format!("{}\n", url.as_str().trim_end_matches('/')))
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    // Made anew, so its mode is the one asked for here.
    let _ = std::fs::remove_file(&new);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&new)?.write_all(text.as_bytes())?;
    std::fs::rename(&new, path)
}

/// Save the credential of target `id`, and the certificate `ca` of a server
/// with an authority of its own.
pub async fn save(
    place: &Place,
    data_dir: &Path,
    id: &str,
    c: &AppConnection,
    ca: Option<&str>,
) -> Result<Access, String> {
    hide_connection(c);
    let line = line(c)?;
    let credential = write(place, data_dir, id, line).await?;
    if matches!(place, Place::Wsl(_)) {
        if let Err(e) = crate::secrets::set(&secret_key(id), &c.token).await {
            log::warn!("[app-toolchest] a WSL project's token isn't kept for hiding: {e}");
        }
    }
    let certificate = match ca {
        Some(pem) => Some(write(place, data_dir, &certificate_of(id), pem.to_string()).await?),
        None => {
            // An earlier one isn't left to be trusted.
            remove_files(place, data_dir, &certificate_of(id)).await?;
            None
        }
    };
    Ok(Access {
        credential,
        certificate,
    })
}

/// The files saved for target `id` of a project on this computer.
pub(super) fn saved(data_dir: &Path, id: &str) -> Result<Access, String> {
    let file = |name: String| {
        let path = dir_in(data_dir).join(name);
        path.is_file().then(|| path.to_string_lossy().into_owned())
    };
    Ok(Access {
        credential: file(id.to_string())
            .ok_or("This project's git access is gone. Reconnect it first.")?,
        certificate: file(certificate_of(id)),
    })
}

/// Write `text` to the file `name` where `place` keeps these; its path as
/// git there spells it.
async fn write(place: &Place, data_dir: &Path, name: &str, text: String) -> Result<String, String> {
    match place {
        Place::Host | Place::Held(_) => {
            let dir = dir_in(data_dir);
            let path = dir.join(name);
            std::fs::create_dir_all(&dir)
                .and_then(|()| write_private(&path, &text))
                .map_err(|e| format!("Couldn't save the project's git access: {e}"))?;
            let path = path
                .to_str()
                .ok_or("Haruspex's data folder is not valid UTF-8.")?;
            // Git for Windows runs its helpers in a POSIX shell.
            Ok(if cfg!(windows) {
                path.replace('\\', "/")
            } else {
                path.to_string()
            })
        }
        Place::Wsl(distro) => {
            let cmd = crate::command_run::wsl::wsl_exec(
                distro,
                &["sh", "-c", WSL_SAVE, "sh", WSL_DIR, name],
            );
            feed(cmd, text).await
        }
    }
}

/// Run `cmd` with `text` on its stdin; what it printed.
async fn feed(mut cmd: tokio::process::Command, text: String) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let fail = |why: String| format!("Couldn't save the project's git access: {}", scrub(&why));
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| fail(e.to_string()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .await
            .map_err(|e| fail(e.to_string()))?;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| fail(e.to_string()))?;
    let path = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() || !path.starts_with('/') {
        return Err(fail(String::from_utf8_lossy(&out.stderr).trim().into()));
    }
    Ok(path)
}

/// Delete the credential of target `id`, and its certificate. One that is
/// gone is no error.
pub async fn remove(place: &Place, data_dir: &Path, id: &str) -> Result<(), String> {
    let done = remove_files(place, data_dir, id).await;
    if matches!(place, Place::Wsl(_)) {
        let _ = crate::secrets::delete(&secret_key(id)).await;
    }
    done
}

/// Delete the file `id` and the certificate beside it, where there are any.
async fn remove_files(place: &Place, data_dir: &Path, id: &str) -> Result<(), String> {
    match place {
        Place::Host | Place::Held(_) => {
            for name in [id.to_string(), certificate_of(id)] {
                match std::fs::remove_file(dir_in(data_dir).join(name)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(format!("Couldn't delete the project's git access: {e}"));
                    }
                    _ => {}
                }
            }
            Ok(())
        }
        Place::Wsl(distro) => {
            let args = ["sh", "-c", WSL_REMOVE, "sh", WSL_DIR, id];
            let done = crate::command_run::wsl::wsl_exec(distro, &args)
                .status()
                .await
                .is_ok_and(|s| s.success());
            done.then_some(())
                .ok_or_else(|| "Couldn't delete the project's git access in WSL.".to_string())
        }
    }
}

/// The user and token in a line of a credential file. Git writes the line
/// again each time the credential works, with the port as `%3a7790`, which
/// is no URL to a parser.
fn user_and_token(line: &str) -> Option<(String, String)> {
    let (_, rest) = line.split_once("://")?;
    let (user, token) = rest.split_once('@')?.0.split_once(':')?;
    let plain = |s: &str| Some(urlencoding::decode(s).ok()?.into_owned());
    Some((plain(user)?, plain(token)?))
}

/// At launch: keep the saved tokens out of what is said from now on. `wsl`
/// names the targets whose files are inside a distro.
pub async fn hide_saved(data_dir: &Path, wsl: &[String]) {
    for entry in std::fs::read_dir(dir_in(data_dir))
        .into_iter()
        .flatten()
        .flatten()
    {
        let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
        for (username, token) in text.lines().filter_map(user_and_token) {
            hide(&username, &token);
        }
    }
    for id in wsl {
        // Reading one registers it.
        let _ = crate::secrets::get(&secret_key(id)).await;
    }
}

/// The git setting that says where the credential for `git_url` is.
fn helper_key(git_url: &str) -> String {
    format!("credential.{git_url}.helper")
}

/// The helper that reads the credential at `path`. Git hands it to a shell.
fn helper(path: &str) -> String {
    format!("store --file='{}'", path.replace('\'', r"'\''"))
}

/// The settings a repository needs for `git_url`, in order: the first clears
/// the helpers the user has for every address.
pub fn settings(git_url: &str, access: &Access) -> Vec<(String, String)> {
    let key = helper_key(git_url);
    let mut all = vec![
        (key.clone(), String::new()),
        (key, helper(&access.credential)),
    ];
    if let Some(path) = &access.certificate {
        let mut set = |name: &str, value: &str| {
            all.push((format!("http.{git_url}.{name}"), value.to_string()));
        };
        set("sslCAInfo", path);
        if cfg!(windows) {
            // Windows' own TLS reads that file only when told to, and wants a
            // revocation list, which such an authority has none of.
            set("schannelUseSSLCAInfo", "true");
            set("schannelCheckRevoke", "false");
        }
    }
    all
}

/// Put [`settings`] in the repository at `dir`, replacing what an earlier
/// one left. A repository whose git runs in the sandbox gets none: the
/// credential is out of its sight, and Haruspex reaches the app for it.
pub async fn configure(
    place: &Place,
    dir: &str,
    git_url: &str,
    access: &Access,
) -> Result<(), String> {
    unconfigure(place, dir, git_url).await?;
    if matches!(place, Place::Held(_)) {
        return Ok(());
    }
    for (key, value) in settings(git_url, access) {
        let args = ["config", "--local", "--add", &key, &value];
        git::run_ok(place, dir, &args, GIT_TIMEOUT, true).await?;
    }
    Ok(())
}

/// Take the settings for `git_url` out of the repository at `dir`.
pub async fn unconfigure(place: &Place, dir: &str, git_url: &str) -> Result<(), String> {
    for section in ["credential", "http"] {
        let section = format!("{section}.{git_url}");
        let args = ["config", "--local", "--remove-section", &section];
        let out = git::run(place, dir, &args, GIT_TIMEOUT, true).await?;
        if !out.ok && !out.stderr.contains("no such section") {
            return Err(out.stderr);
        }
    }
    Ok(())
}

/// `url` without a user or token in it.
pub(super) fn without_user(url: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(url) else {
        return url.to_string();
    };
    if parsed.username().is_empty() && parsed.password().is_none() {
        return url.to_string();
    }
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.to_string()
}

pub(super) async fn remote_url(place: &Place, dir: &str) -> Result<Option<String>, String> {
    let key = format!("remote.{REMOTE}.url");
    let args = ["config", "--local", "--get", &key];
    let out = git::run(place, dir, &args, GIT_TIMEOUT, false).await?;
    Ok(out.ok.then(|| out.stdout.trim().to_string()))
}

/// Said when the name is taken: a remote is never replaced silently.
pub(super) const REMOTE_TAKEN: &str = "This project already has a remote called 'toolchest' that goes somewhere else. Rename or remove it first.";

/// Whether the repository at `dir` can have the remote for `git_url`: it has
/// none of that name, or one that already goes there (or to `before`, where
/// the app was).
pub async fn check_remote(
    place: &Place,
    dir: &str,
    git_url: &str,
    before: Option<&str>,
) -> Result<Option<String>, String> {
    let now = remote_url(place, dir).await?;
    let ours = |url: &String| {
        let bare = without_user(url);
        bare == git_url || Some(bare.as_str()) == before
    };
    match now {
        Some(url) if !ours(&url) => Err(REMOTE_TAKEN.into()),
        now => Ok(now),
    }
}

/// Give the repository at `dir` the remote for `git_url`, with no token in
/// its address: one an older set-up left there is taken out.
pub async fn set_remote(
    place: &Place,
    dir: &str,
    git_url: &str,
    before: Option<&str>,
) -> Result<(), String> {
    let verb = match check_remote(place, dir, git_url, before).await? {
        Some(url) if url == git_url => return Ok(()),
        Some(_) => "set-url",
        None => "add",
    };
    let args = ["remote", verb, REMOTE, git_url];
    git::run_ok(place, dir, &args, GIT_TIMEOUT, true)
        .await
        .map(|_| ())
        .map_err(|e| scrub(&e))
}

/// Take the remote for `git_url` away; one that goes elsewhere stays.
pub async fn remove_remote(place: &Place, dir: &str, git_url: &str) -> Result<(), String> {
    match remote_url(place, dir).await? {
        Some(url) if without_user(&url) == git_url => {
            let args = ["remote", "remove", REMOTE];
            git::run_ok(place, dir, &args, GIT_TIMEOUT, true)
                .await
                .map(|_| ())
        }
        _ => Ok(()),
    }
}
