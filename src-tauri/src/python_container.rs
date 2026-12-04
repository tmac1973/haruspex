//! Sandboxed Python on Windows: an AppContainer (docs/windows-python-sandbox.md).
//!
//! An AppContainer process carries a package SID of its own, and the file
//! system, named pipes and the network all check it; almost nothing grants
//! it access. So Python reaches the folders granted to its container (its
//! working folder, its scratch folder, its environment and the interpreter
//! behind it) and none of the user's others, and it reaches no other program
//! on loopback.
//!
//! A `tokio::process::Command` can't start a process in an AppContainer, so,
//! as on Linux, the app starts itself as a helper ([`HELPER_FLAG`]
//! `--python …`): the helper makes the container, grants the folders, starts
//! Python in a kill-on-close job and exits with its exit code. Python inherits
//! the helper's standard handles, so the runner reads its output and its
//! timeout kills it as before: killing the helper closes the job.
//!
//! What's here apart from Windows ([`Launch`], [`container_name`],
//! [`interpreter_folders`]) is plain data, tested everywhere.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// One container per working folder: two sessions on a project share it,
/// and a session on another project can't read this one. A folder names the
/// same container however it's written: in any case, with a trailing
/// separator, or as the `\\?\` path `canonicalize` gives on Windows.
pub fn container_name(folder: &Path) -> String {
    use sha2::{Digest, Sha256};
    let plain = plain_path(folder);
    let text = plain.to_string_lossy().to_lowercase();
    let key = text.trim_end_matches(['\\', '/']);
    let digest = Sha256::digest(key.as_bytes());
    format!("Haruspex.Python.{}", &crate::hash_util::hex(&digest)[..16])
}

/// `folder` as a person writes it: without the `\\?\` (or `\\?\UNC\`)
/// prefix `canonicalize` adds on Windows.
pub fn plain_path(folder: &Path) -> PathBuf {
    match folder.to_string_lossy().strip_prefix(r"\\?\UNC\") {
        Some(share) => PathBuf::from(format!(r"\\{share}")),
        None => crate::file_util::strip_verbatim(folder),
    }
}

/// What a container may reach on the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Net {
    /// Nothing outside; the policy proxy's pipe is its only way out.
    Isolated,
    /// The internet and the local network (`internetClient`,
    /// `privateNetworkClientServer`); this computer only through the proxy.
    All,
}

/// The helper's instructions: what to grant, and what to run where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    /// Where Python runs, which names its container.
    pub cwd: PathBuf,
    /// Granted modify.
    pub writable: Vec<PathBuf>,
    /// Granted read and execute.
    pub readable: Vec<PathBuf>,
    pub net: Net,
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl Launch {
    /// The arguments after `HELPER_FLAG --python`.
    pub fn to_args(&self) -> Vec<OsString> {
        let mut out: Vec<OsString> = vec!["--cwd".into(), self.cwd.clone().into()];
        for w in &self.writable {
            out.push("--write".into());
            out.push(w.clone().into());
        }
        for r in &self.readable {
            out.push("--read".into());
            out.push(r.clone().into());
        }
        out.push("--net".into());
        out.push(match self.net {
            Net::Isolated => "isolated".into(),
            Net::All => "all".into(),
        });
        out.push("--".into());
        out.push(self.program.clone().into());
        out.extend(self.args.iter().cloned());
        out
    }

    pub fn from_args(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut cwd = None;
        let mut writable = Vec::new();
        let mut readable = Vec::new();
        let mut net = Net::Isolated;
        let value = |args: &mut dyn Iterator<Item = OsString>, flag: &str| {
            args.next().ok_or_else(|| format!("{flag} needs a value"))
        };
        loop {
            let Some(flag) = args.next() else {
                return Err("no program to run".into());
            };
            match flag.to_str() {
                Some("--cwd") => cwd = Some(PathBuf::from(value(&mut args, "--cwd")?)),
                Some("--write") => writable.push(PathBuf::from(value(&mut args, "--write")?)),
                Some("--read") => readable.push(PathBuf::from(value(&mut args, "--read")?)),
                Some("--net") => {
                    net = match value(&mut args, "--net")?.to_str() {
                        Some("all") => Net::All,
                        Some("isolated") => Net::Isolated,
                        other => return Err(format!("unknown network mode {other:?}")),
                    }
                }
                Some("--") => break,
                _ => return Err(format!("unknown argument {flag:?}")),
            }
        }
        let program = PathBuf::from(args.next().ok_or("no program to run")?);
        Ok(Launch {
            cwd: cwd.ok_or("no working folder")?,
            writable,
            readable,
            net,
            program,
            args: args.collect(),
        })
    }
}

/// The `home` a venv's `pyvenv.cfg` names: the folder of the interpreter
/// it runs.
pub fn venv_home(pyvenv_cfg: &str) -> Option<PathBuf> {
    pyvenv_cfg.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "home")
            .then(|| PathBuf::from(value.trim()))
            .filter(|p| !p.as_os_str().is_empty())
    })
}

/// The folders `program` needs to read: its venv (`…\Scripts\python.exe`)
/// and the interpreter the venv points at, both as named and with links
/// resolved, since `uv` names the interpreter through a junction and a grant
/// on the junction doesn't reach the folder behind it. For an interpreter
/// outside a venv, its own folder.
pub fn interpreter_folders(program: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut push = |p: PathBuf| {
        let resolved = std::fs::canonicalize(&p)
            .map(|c| crate::file_util::strip_verbatim(&c))
            .unwrap_or_else(|_| p.clone());
        for candidate in [p, resolved] {
            if !out.contains(&candidate) {
                out.push(candidate);
            }
        }
    };
    let venv = program.parent().and_then(Path::parent);
    let home = venv
        .and_then(|v| std::fs::read_to_string(v.join("pyvenv.cfg")).ok())
        .and_then(|cfg| venv_home(&cfg));
    match (venv, home) {
        (Some(venv), Some(home)) => {
            push(venv.to_path_buf());
            push(home);
        }
        _ => {
            if let Some(dir) = program.parent() {
                push(dir.to_path_buf());
            }
        }
    }
    out
}

#[cfg(windows)]
pub use windows::{check_folder, helper_main, release_folders};
#[cfg(all(windows, test))]
pub use windows::{container_sid_of, holds_grant};

#[cfg(windows)]
mod windows;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_names_one_container_whatever_its_case() {
        let a = container_name(Path::new(r"C:\Users\Tim\Projects\Game"));
        let b = container_name(Path::new(r"c:\users\tim\projects\game"));
        assert_eq!(a, b);
        assert_eq!(
            a,
            container_name(Path::new(r"\\?\C:\Users\Tim\Projects\Game"))
        );
        assert_eq!(a, container_name(Path::new(r"C:\Users\Tim\Projects\Game\")));
        assert!(a.starts_with("Haruspex.Python.") && a.len() <= 64, "{a}");
        assert_ne!(a, container_name(Path::new(r"C:\Users\Tim\Projects\Other")));
    }

    #[test]
    fn a_resolved_path_reads_as_written() {
        assert_eq!(
            plain_path(Path::new(r"\\?\UNC\nas\share\proj")),
            PathBuf::from(r"\\nas\share\proj")
        );
        assert_eq!(
            plain_path(Path::new(r"\\?\V:\proj")),
            PathBuf::from(r"V:\proj")
        );
        assert_eq!(plain_path(Path::new(r"C:\proj")), PathBuf::from(r"C:\proj"));
    }

    #[test]
    fn the_helpers_instructions_survive_the_trip() {
        let launch = Launch {
            cwd: PathBuf::from(r"C:\proj with space"),
            writable: vec![
                PathBuf::from(r"C:\proj with space"),
                PathBuf::from(r"C:\scratch"),
            ],
            readable: vec![PathBuf::from(r"C:\venv"), PathBuf::from(r"C:\py")],
            net: Net::All,
            program: PathBuf::from(r"C:\venv\Scripts\python.exe"),
            args: vec!["-I".into(), "--cwd".into(), r"C:\scratch\run.py".into()],
        };
        assert_eq!(Launch::from_args(launch.to_args()).unwrap(), launch);
        assert!(Launch::from_args(vec![OsString::from("--cwd")]).is_err());
        assert!(Launch::from_args(vec![OsString::from("--bogus")]).is_err());
    }

    #[test]
    fn a_venv_names_its_interpreter() {
        let cfg = "home = C:\\Users\\t\\AppData\\Roaming\\uv\\python\\cpython-3.12-windows-x86_64-none\nimplementation = CPython\n";
        assert_eq!(
            venv_home(cfg),
            Some(PathBuf::from(
                r"C:\Users\t\AppData\Roaming\uv\python\cpython-3.12-windows-x86_64-none"
            ))
        );
        assert_eq!(venv_home("implementation = CPython\n"), None);
    }

    #[test]
    fn a_venvs_python_needs_the_venv_and_its_interpreter() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base");
        let venv = dir.path().join("venv");
        std::fs::create_dir_all(venv.join("Scripts")).unwrap();
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(
            venv.join("pyvenv.cfg"),
            format!("home = {}\n", base.display()),
        )
        .unwrap();
        let canon = |p: &Path| crate::file_util::strip_verbatim(&std::fs::canonicalize(p).unwrap());
        let folders = interpreter_folders(&venv.join("Scripts").join("python.exe"));
        assert!(folders.contains(&canon(&venv)), "{folders:?}");
        assert!(folders.contains(&canon(&base)), "{folders:?}");
        // Outside a venv: the interpreter's own folder.
        let plain = interpreter_folders(&base.join("python.exe"));
        assert!(plain.contains(&canon(&base)), "{plain:?}");
        assert!(!plain.contains(&canon(&venv)));
    }
}
