//! WSL2 share paths: parsing `\\wsl.localhost\<distro>\…`, and resolving a
//! file tool's path inside a WSL Code session's folder through that share,
//! checked as a Linux path.
//!
//! A leaf: core's file tools and the app's (`fs_tools`, `code_tools::wsl`)
//! all use it.

/// A distro name safe to pass to `wsl.exe -d` and to put in a share path.
/// WSL itself allows letters, digits, `.`, `-` and `_`.
pub fn valid_distro(d: &str) -> bool {
    !d.is_empty()
        && !d.starts_with(['.', '-'])
        && d.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Split a path on a distro's share — `\\wsl.localhost\Ubuntu\home\tim`,
/// `\\wsl$\Ubuntu\…` or the verbatim `\\?\UNC\wsl.localhost\…`, with either
/// slash — into the distro and the Linux path. `None` for anything else.
/// The Linux path is not canonical; `..` is left for `realpath`.
pub fn parse_wsl_unc(path: &str) -> Option<(String, String)> {
    let s = path.replace('/', "\\");
    let rest = s
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| s.strip_prefix(r"\\"))?;
    let (host, rest) = rest.split_once('\\')?;
    if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
        return None;
    }
    let (distro, tail) = rest.split_once('\\').unwrap_or((rest, ""));
    if !valid_distro(distro) {
        return None;
    }
    let tail: Vec<&str> = tail.split('\\').filter(|c| !c.is_empty()).collect();
    Some((distro.to_string(), format!("/{}", tail.join("/"))))
}

/// The share path of `linux` in `distro`: `\\wsl.localhost\Ubuntu\home\tim`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn share_path(distro: &str, linux: &str) -> std::path::PathBuf {
    let tail = linux.trim_start_matches('/').replace('/', "\\");
    std::path::PathBuf::from(format!(r"\\wsl.localhost\{distro}\{tail}"))
}

/// A WSL folder's key, as leases, notices and repo trust compare folders:
/// `wsl:<distro>:<linux path>`, without a trailing `/`.
pub fn wsl_key(distro: &str, linux: &str) -> String {
    let linux = linux.trim_end_matches('/');
    format!(
        "wsl:{distro}:{}",
        if linux.is_empty() { "/" } else { linux }
    )
}

/// [`wsl_key`] of a share path; None for anything else.
pub fn share_key(path: &std::path::Path) -> Option<String> {
    let (distro, linux) = parse_wsl_unc(&path.to_string_lossy())?;
    Some(wsl_key(&distro, &linux))
}

/// The folder a Code session works in, as this computer's file calls reach
/// it: a WSL session's Linux `root` as its distro's share, any other root as
/// it is. A WSL root must be an absolute Linux path in a valid distro.
pub fn session_folder(root: &str, wsl_distro: Option<&str>) -> Result<std::path::PathBuf, String> {
    match wsl_distro {
        None => Ok(std::path::PathBuf::from(root)),
        Some(d) if valid_distro(d) && root.starts_with('/') => Ok(share_path(d, root)),
        Some(d) => Err(format!("{root} is not a folder in the WSL distro {d}")),
    }
}

/// `path` is `dir` or inside it, comparing Linux paths by component.
pub fn linux_within(path: &str, dir: &str) -> bool {
    let dir = dir.trim_end_matches('/');
    dir.is_empty() || path == dir || path.strip_prefix(dir).is_some_and(|r| r.starts_with('/'))
}

/// `path` without `.` components or doubled slashes. `..` is refused before this.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn tidy_linux(path: &str) -> String {
    let parts: Vec<&str> = path
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    format!("/{}", parts.join("/"))
}

#[cfg_attr(not(windows), allow(dead_code))]
pub const ESCAPES: &str = "path escapes working directory";

/// Resolve a file tool's path inside a WSL session's `root` (a canonical
/// Linux path in `distro`) to the share path to read or write. `rel` may be
/// relative to the root, an absolute Linux path inside it, or a share path
/// of the same distro; `..`, a Windows path and anything outside the root
/// are refused. A path through a symlink is resolved inside the distro and
/// must still land inside the root.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn resolve_in_share(distro: &str, root: &str, rel: &str) -> Result<std::path::PathBuf, String> {
    if rel.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(ESCAPES.to_string());
    }
    let linux = if rel.is_empty() || rel == "." {
        root.to_string()
    } else if let Some((d, p)) = parse_wsl_unc(rel) {
        if !d.eq_ignore_ascii_case(distro) {
            return Err(ESCAPES.to_string());
        }
        p
    } else if (rel.len() >= 2 && rel.as_bytes()[1] == b':') || rel.starts_with(r"\\") {
        // C:\…, or another share: not in this distro.
        return Err(ESCAPES.to_string());
    } else {
        let rel = rel.replace('\\', "/");
        if rel.starts_with('/') {
            rel
        } else {
            format!("{root}/{rel}")
        }
    };
    let linux = tidy_linux(&linux);
    if !linux_within(&linux, root) {
        return Err(ESCAPES.to_string());
    }
    let share = share_path(distro, &linux);
    match std::fs::symlink_metadata(&share) {
        Ok(m) if !m.file_type().is_symlink() => return Ok(share),
        // "File not found" (not "path not found"): its folder is a real one,
        // so no symlink is in the way; a new file to write.
        Err(e) if e.raw_os_error() == Some(2) => return Ok(share),
        _ => {}
    }
    // A symlink, or a folder on the way that is one (or is missing).
    let real = realpath_lenient(distro, &linux)?;
    if !linux_within(&real, root) {
        return Err(ESCAPES.to_string());
    }
    Ok(share_path(distro, &real))
}

/// No console window for `wsl.exe` from the GUI app.
#[cfg(windows)]
fn no_window(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn no_window(_cmd: &mut std::process::Command) {}

/// `realpath -m` inside `distro`: symlinks resolved, missing components
/// allowed. Blocking.
#[cfg_attr(not(windows), allow(dead_code))]
fn realpath_lenient(distro: &str, linux: &str) -> Result<String, String> {
    let mut cmd = std::process::Command::new("wsl.exe");
    cmd.args(["-d", distro, "--exec", "realpath", "-m", "--", linux])
        .env("WSL_UTF8", "1")
        .stdin(std::process::Stdio::null());
    no_window(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("Couldn't run wsl.exe: {e}"))?;
    let real = String::from_utf8_lossy(&out.stdout)
        .trim_end_matches('\n')
        .to_string();
    if !out.status.success() || !real.starts_with('/') {
        return Err(format!(
            "Couldn't resolve {linux} in {distro}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(real)
}

/// `path` with a final symlink followed, when it is on a WSL distro's share:
/// Windows can't read through a Linux symlink there, so a repo whose
/// `CLAUDE.md` links to its `AGENTS.md`, or whose `.claude/skills` links to
/// `.agents/skills`, would look empty. Asks the distro's `realpath` only
/// for a symlink; anything else, or a path it can't resolve, comes back as
/// it is. Blocking.
pub fn follow_share_link(path: &std::path::Path) -> std::path::PathBuf {
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    if !is_link {
        return path.to_path_buf();
    }
    let Some((distro, linux)) = parse_wsl_unc(&path.to_string_lossy()) else {
        return path.to_path_buf();
    };
    match realpath_lenient(&distro, &linux) {
        Ok(real) => share_path(&distro, &real),
        Err(e) => {
            log::warn!("Couldn't follow {linux} in {distro}: {e}");
            path.to_path_buf()
        }
    }
}

/// A resolved share path as the model should see it: relative to the root,
/// with `/`. None when `resolved` isn't on the share of `workdir`.
pub fn share_display(workdir: &std::path::Path, resolved: &std::path::Path) -> Option<String> {
    let (d1, root) = parse_wsl_unc(&workdir.to_string_lossy())?;
    let (d2, path) = parse_wsl_unc(&resolved.to_string_lossy())?;
    if !d1.eq_ignore_ascii_case(&d2) || !linux_within(&path, &root) {
        return None;
    }
    let rel = path[root.trim_end_matches('/').len()..].trim_start_matches('/');
    Some(if rel.is_empty() {
        ".".to_string()
    } else {
        rel.to_string()
    })
}
