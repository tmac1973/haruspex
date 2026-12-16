//! What sandboxed Python may reach on disk, on Linux.
//!
//! [`super::enter_with_net`] gives the command its own mount namespace. This
//! module decides what that namespace shows, and builds it:
//!
//! - **Writable:** the working folder and the run's scratch folder.
//! - **Readable:** the Python environment and the interpreter it runs, and
//!   the system (`/usr`, `/etc` and the like), all read-only.
//! - **Gone:** the home folder, every other disk and network share, `/tmp`,
//!   and the user's sockets. An empty folder stands where each was.
//!
//! Hiding is by default and showing by name: the home folder is covered
//! whole and only the listed folders are put back, so a file the user saves
//! tomorrow is hidden without anyone listing it.
//!
//! The work is split in two. [`plan`] runs before the fork, reads
//! `/proc/self/mountinfo` and the file system, and turns every path into a C
//! string. [`apply`] runs in the child between fork and exec, where only
//! system calls are safe: it allocates nothing.

use std::collections::VecDeque;
use std::ffi::{CStr, CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use super::Failure;

/// Folders the system runs from. A file system mounted at or under one of
/// these stays visible, read-only. `/` itself is one too.
const SYSTEM_PREFIXES: [&str; 17] = [
    "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/etc", "/boot", "/efi", "/opt", "/var",
    "/nix", "/gnu", "/snap", "/sysroot", "/ostree", "/run",
];

/// Folders the kernel fills. Nothing under them is a disk of the user's.
const KERNEL_PREFIXES: [&str; 3] = ["/proc", "/sys", "/dev"];

/// Folders that hold the user's files or other programs' temporary ones, on
/// whatever file system: covered even where they are plain folders.
const DATA_DIRS: [&str; 6] = ["/tmp", "/var/tmp", "/media", "/mnt", "/run/media", "/srv"];

/// Covers that stay writable: private, in memory, and gone with the run. A
/// library that insists on `/tmp` or on shared memory still works.
const WRITABLE_COVERS: [&str; 3] = ["/tmp", "/var/tmp", "/dev/shm"];

/// The most a writable cover may hold, so a script can't fill the memory
/// through it.
const WRITABLE_COVER_OPTIONS: &CStr = c"mode=0700,size=268435456";
const SEALED_COVER_OPTIONS: &CStr = c"mode=0755";

/// The most folders that can be put back. Four are ever asked for.
const MAX_EXPOSES: usize = 16;

/// How long the child may take to build its view. A lookup of a network
/// share whose server is gone can wait for ever; the alarm ends the child
/// instead, and the run fails.
const BUILD_SECONDS: libc::c_uint = 20;

const NOSYMFOLLOW: libc::c_ulong = 0x100;

/// One line of `/proc/self/mountinfo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    /// The number the kernel knows it by.
    pub id: u64,
    pub point: PathBuf,
    /// The flags a remount has to pass again (`nosuid`, `nodev`, `noexec`,
    /// `nosymfollow`): a user namespace may not clear them.
    pub flags: libc::c_ulong,
    pub read_only: bool,
    pub fstype: String,
}

/// A field of `mountinfo`, with its `\040`-style escapes undone.
fn unescape(field: &str) -> PathBuf {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = (bytes[i] == b'\\' && i + 3 < bytes.len())
            .then(|| std::str::from_utf8(&bytes[i + 1..i + 4]).ok())
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        match octal {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    PathBuf::from(OsStr::from_bytes(&out))
}

/// Every mount in `mountinfo`'s text, in its order. A line that doesn't
/// parse is left out.
pub fn parse_mountinfo(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let mut fields = before.split(' ');
            let id = fields.next()?.parse().ok()?;
            let point = unescape(fields.nth(3)?);
            let options = fields.next()?;
            let mut flags = 0;
            let mut read_only = false;
            for option in options.split(',') {
                match option {
                    "ro" => read_only = true,
                    "nosuid" => flags |= libc::MS_NOSUID,
                    "nodev" => flags |= libc::MS_NODEV,
                    "noexec" => flags |= libc::MS_NOEXEC,
                    "nosymfollow" => flags |= NOSYMFOLLOW,
                    _ => {}
                }
            }
            Some(Mount {
                id,
                point,
                flags,
                read_only,
                fstype: after.split(' ').next()?.to_string(),
            })
        })
        .collect()
}

/// What a path is, as far as the plan cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    /// A file, a socket, or anything else that isn't a folder.
    Other,
}

/// What is at a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub kind: Kind,
    /// The mount the path leads into, where the kernel tells.
    pub mount: Option<u64>,
}

/// Look at `path` without asking a network share's server: the kernel
/// answers from what it has cached, so a share whose server is gone does not
/// hold the app up here. `None` when nothing is there, or it can't be seen.
pub fn look(path: &Path) -> Option<Seen> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `statx` writes into the buffer it is given, and only on success.
    let seen = unsafe {
        let mut buffer: libc::statx = std::mem::zeroed();
        let done = libc::statx(
            libc::AT_FDCWD,
            path.as_ptr(),
            libc::AT_STATX_DONT_SYNC | libc::AT_NO_AUTOMOUNT,
            libc::STATX_TYPE | libc::STATX_MNT_ID,
            &mut buffer,
        );
        (done == 0).then_some(buffer)?
    };
    let is_dir = u32::from(seen.stx_mode) & libc::S_IFMT == libc::S_IFDIR;
    Some(Seen {
        kind: if is_dir { Kind::Dir } else { Kind::Other },
        mount: (seen.stx_mask & libc::STATX_MNT_ID != 0).then_some(seen.stx_mnt_id),
    })
}

/// What the command is to reach.
#[derive(Clone, Debug, Default)]
pub struct Reach {
    /// The user's home folder, covered whole. `None` covers none.
    pub home: Option<PathBuf>,
    pub uid: u32,
    /// Folders the command reads and writes: the working folder, its scratch.
    pub writable: Vec<PathBuf>,
    /// Folders it only reads: the Python environment, the interpreter.
    pub readable: Vec<PathBuf>,
    /// Folders it must never see, wherever they are: the app's own.
    pub private_dirs: Vec<PathBuf>,
    /// Credential folders and files, hidden where the home folder is not.
    pub private_home_dirs: Vec<PathBuf>,
    pub private_files: Vec<PathBuf>,
    /// Links the interpreter is found through, as `(link, target)`. Those
    /// that a cover hides are made again inside it.
    pub links: Vec<(PathBuf, PathBuf)>,
    /// Where the command starts.
    pub cwd: PathBuf,
}

/// A folder put back after the covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expose {
    pub path: PathBuf,
    pub writable: bool,
    /// The flags of the mount it is on, for making it read-only.
    pub flags: libc::c_ulong,
    /// The folders to make first, top down: the part of its path, itself
    /// included, that a cover hides.
    pub make: Vec<PathBuf>,
}

/// The plan, in paths. [`plan`] makes it and turns it into a [`Confinement`];
/// tests read it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// Folders to put an empty one over, with whether it stays writable.
    pub covers: Vec<(PathBuf, bool)>,
    /// Files to put `/dev/null` over.
    pub files: Vec<PathBuf>,
    pub exposes: Vec<Expose>,
    /// Private folders and files inside a folder that is put back, covered
    /// once it is: covered any earlier, an outer cover would hide the cover.
    pub inner_covers: Vec<PathBuf>,
    pub inner_files: Vec<PathBuf>,
    /// Links to make again, with the folders to make first.
    pub links: Vec<(PathBuf, PathBuf, Vec<PathBuf>)>,
    /// Mounts to make read-only, with the flags to keep.
    pub read_only: Vec<(PathBuf, libc::c_ulong)>,
}

fn inside(path: &Path, dir: &Path) -> bool {
    path.starts_with(dir)
}

fn strictly_inside(path: &Path, dir: &Path) -> bool {
    path != dir && path.starts_with(dir)
}

/// Whether a file system mounted at `point` is one of the user's disks or
/// shares, to cover: anything that is neither the system's nor the kernel's.
fn is_data_mount(point: &Path) -> bool {
    point != Path::new("/")
        && !SYSTEM_PREFIXES
            .iter()
            .chain(&KERNEL_PREFIXES)
            .any(|prefix| inside(point, Path::new(prefix)))
}

/// The folders to make inside a cover so that `path` (or, with `itself`
/// false, its parent) exists there: each part of the path that is strictly
/// inside a cover, top down.
fn folders_to_make(path: &Path, covers: &[(PathBuf, bool)], itself: bool) -> Vec<PathBuf> {
    let mut all: Vec<&Path> = path.ancestors().collect();
    all.reverse();
    if !itself {
        all.pop();
    }
    all.into_iter()
        .filter(|part| covers.iter().any(|(cover, _)| strictly_inside(part, cover)))
        .map(Path::to_path_buf)
        .collect()
}

/// Decide the view: what to cover, what to put back, what to make read-only.
///
/// `mounts` is the mount table before anything changes, and `look` says what
/// is at a path (`None` when nothing is).
pub fn layout(reach: &Reach, mounts: &[Mount], look: &dyn Fn(&Path) -> Option<Seen>) -> Layout {
    let kind = |path: &Path| look(path).map(|seen| seen.kind);
    // What to put back. A folder inside another one that is put back needs
    // nothing of its own, unless it is to be writable inside a read-only one.
    let mut wanted: Vec<(PathBuf, bool)> = reach
        .writable
        .iter()
        .map(|p| (p.clone(), true))
        .chain(reach.readable.iter().map(|p| (p.clone(), false)))
        .collect();
    wanted.sort();
    wanted.dedup_by(|later, kept| {
        // Sorted, so the writable entry of a pair is `later`: keep that one.
        let same = later.0 == kept.0;
        if same {
            kept.1 = true;
        }
        same
    });
    let nested = |index: usize| {
        let (path, writable) = &wanted[index];
        wanted.iter().any(|(outer, outer_writable)| {
            strictly_inside(path, outer) && (*outer_writable || !writable)
        })
    };
    let wanted: Vec<(PathBuf, bool)> = (0..wanted.len())
        .filter(|&index| !nested(index))
        .map(|index| wanted[index].clone())
        .collect();
    let in_wanted = |path: &Path| wanted.iter().any(|(w, _)| inside(path, w));
    let is_dir = |path: &Path| kind(path) == Some(Kind::Dir);

    // Broad covers: the home folder, the user's disks and shares, the shared
    // temporary folders. One the command works in, or inside, is the user's
    // choice of working folder and stays.
    let covers: Vec<(PathBuf, bool)> = reach
        .home
        .iter()
        .cloned()
        .chain(DATA_DIRS.iter().map(PathBuf::from))
        .chain(std::iter::once(PathBuf::from("/dev/shm")))
        .chain(
            mounts
                .iter()
                .filter(|m| is_data_mount(&m.point))
                .map(|m| m.point.clone()),
        )
        .filter(|path| !in_wanted(path))
        .map(|path| (path, false))
        .collect();
    // Private covers: the user's sockets, the credential folders, the app's
    // own. These are hidden even inside a working folder. One that holds a
    // folder to put back (a notebook's scratch folder, in the app's data) is
    // covered whole like the home folder, and that folder put back in it.
    let is_wanted = |path: &Path| wanted.iter().any(|(w, _)| w == path);
    let outermost = |mut list: Vec<PathBuf>| {
        list.retain(|path| is_dir(path));
        list.sort();
        list.dedup();
        let all = list.clone();
        // A cover inside another is already gone.
        list.retain(|path| !all.iter().any(|outer| strictly_inside(path, outer)));
        list
    };
    let (inner_covers, private): (Vec<PathBuf>, Vec<PathBuf>) = [
        format!("/run/user/{}", reach.uid),
        "/run/dbus".to_string(),
        "/run/podman".to_string(),
    ]
    .into_iter()
    .map(PathBuf::from)
    .chain(reach.private_dirs.iter().cloned())
    .chain(reach.private_home_dirs.iter().cloned())
    .filter(|path| !is_wanted(path))
    .partition(|path| in_wanted(path));
    let inner_covers = outermost(inner_covers);
    let writable_cover = |path: &Path| WRITABLE_COVERS.iter().any(|w| path == Path::new(w));
    let covers: Vec<(PathBuf, bool)> = outermost(
        covers
            .into_iter()
            .map(|(path, _)| path)
            .chain(private)
            .collect(),
    )
    .into_iter()
    .map(|path| {
        let writable = writable_cover(&path);
        (path, writable)
    })
    .collect();
    let covered = |path: &Path| covers.iter().any(|(cover, _)| inside(path, cover));

    let (inner_files, files): (Vec<PathBuf>, Vec<PathBuf>) =
        std::iter::once(PathBuf::from("/run/docker.sock"))
            .chain(reach.private_files.iter().cloned())
            .filter(|path| kind(path).is_some() && !is_dir(path))
            .partition(|path| in_wanted(path));
    let files: Vec<PathBuf> = files.into_iter().filter(|path| !covered(path)).collect();
    let inner_files: Vec<PathBuf> = inner_files
        .into_iter()
        .filter(|path| !inner_covers.iter().any(|cover| inside(path, cover)))
        .collect();

    // The mount a path is on: the one the kernel names, else the one whose
    // mount point is nearest above it.
    let mount_of = |path: &Path| {
        look(path)
            .and_then(|seen| seen.mount)
            .and_then(|id| mounts.iter().find(|m| m.id == id))
            .or_else(|| {
                mounts
                    .iter()
                    .filter(|m| inside(path, &m.point))
                    .max_by_key(|m| m.point.as_os_str().len())
            })
    };
    // Whether a mount's own path still leads into it. One with another
    // mounted over it, or over a folder above it, can't be reached to change,
    // and needs no change.
    let on_top = |m: &Mount| {
        look(&m.point)
            .and_then(|seen| seen.mount)
            .is_none_or(|id| id == m.id)
    };
    let exposes: Vec<Expose> = wanted
        .iter()
        // A read-only folder nothing covers is visible and read-only already.
        .filter(|(path, writable)| *writable || covered(path))
        .map(|(path, writable)| Expose {
            path: path.clone(),
            writable: *writable,
            flags: mount_of(path).map_or(0, |m| m.flags),
            make: folders_to_make(path, &covers, true),
        })
        .collect();
    let exposed = |path: &Path| exposes.iter().any(|e| inside(path, &e.path));
    let exposed_writable =
        |path: &Path| exposes.iter().any(|e| e.writable && inside(path, &e.path));

    let mut links: Vec<(PathBuf, PathBuf, Vec<PathBuf>)> = reach
        .links
        .iter()
        .filter(|(link, _)| covered(link) && !exposed(link))
        .map(|(link, target)| {
            (
                link.clone(),
                target.clone(),
                folders_to_make(link, &covers, false),
            )
        })
        .collect();
    links.dedup();

    // Every mount still in view becomes read-only, the kernel's own aside:
    // `/proc` is replaced once the command has its own process ids.
    let read_only: Vec<(PathBuf, libc::c_ulong)> = mounts
        .iter()
        .filter(|m| !m.read_only)
        .filter(|m| !inside(&m.point, Path::new("/proc")))
        .filter(|m| on_top(m))
        .filter(|m| !exposed_writable(&m.point))
        // Under a cover, only what was put back is there to remount.
        .filter(|m| !covered(&m.point) || exposed(&m.point))
        .map(|m| (m.point.clone(), m.flags))
        .collect();

    Layout {
        covers,
        files,
        exposes,
        inner_covers,
        inner_files,
        links,
        read_only,
    }
}

/// Follow `path` to the file it names, link by link, adding each link met to
/// `links` as `(where the link is, what it says)`. `None` when it leads
/// nowhere.
pub fn resolve_collecting_links(
    path: &Path,
    links: &mut Vec<(PathBuf, PathBuf)>,
) -> Option<PathBuf> {
    let mut todo: VecDeque<std::ffi::OsString> = VecDeque::new();
    let push_front = |todo: &mut VecDeque<std::ffi::OsString>, path: &Path| {
        for part in path.components().rev() {
            match part {
                Component::Normal(name) => todo.push_front(name.to_os_string()),
                Component::ParentDir => todo.push_front("..".into()),
                _ => {}
            }
        }
    };
    if !path.is_absolute() {
        return None;
    }
    push_front(&mut todo, path);
    let mut current = PathBuf::from("/");
    let mut followed = 0;
    while let Some(part) = todo.pop_front() {
        if part == ".." {
            current.pop();
            continue;
        }
        let next = current.join(&part);
        let meta = std::fs::symlink_metadata(&next).ok()?;
        if !meta.file_type().is_symlink() {
            current = next;
            continue;
        }
        followed += 1;
        if followed > 40 {
            return None;
        }
        let target = std::fs::read_link(&next).ok()?;
        links.push((next, target.clone()));
        if target.is_absolute() {
            current = PathBuf::from("/");
        }
        push_front(&mut todo, &target);
    }
    Some(current)
}

/// A [`Layout`] as C strings, for [`apply`].
pub struct Confinement {
    covers: Vec<(CString, bool)>,
    files: Vec<CString>,
    exposes: Vec<PreparedExpose>,
    inner_covers: Vec<CString>,
    inner_files: Vec<CString>,
    links: Vec<(CString, CString, Vec<CString>)>,
    read_only: Vec<(CString, libc::c_ulong)>,
    cwd: CString,
}

struct PreparedExpose {
    path: CString,
    writable: bool,
    flags: libc::c_ulong,
    make: Vec<CString>,
}

fn c_path(path: &Path) -> Result<CString, String> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| format!("{} is not a path the sandbox can use", path.display()))
}

fn c_paths(paths: &[PathBuf]) -> Result<Vec<CString>, String> {
    paths.iter().map(|p| c_path(p)).collect()
}

/// Read the mount table and the disk, and prepare the view `reach` asks for.
pub fn plan(reach: &Reach) -> Result<Confinement, String> {
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo")
        .map_err(|e| format!("couldn't read the mount table: {e}"))?;
    for path in reach.writable.iter().chain(&reach.readable) {
        if look(path).map(|seen| seen.kind) != Some(Kind::Dir) {
            return Err(format!("{} is not a folder", path.display()));
        }
    }
    let layout = layout(reach, &parse_mountinfo(&mountinfo), &look);
    if layout.exposes.len() > MAX_EXPOSES {
        return Err("too many folders to put back".to_string());
    }
    Ok(Confinement {
        covers: layout
            .covers
            .iter()
            .map(|(path, writable)| Ok((c_path(path)?, *writable)))
            .collect::<Result<_, String>>()?,
        files: c_paths(&layout.files)?,
        inner_covers: c_paths(&layout.inner_covers)?,
        inner_files: c_paths(&layout.inner_files)?,
        exposes: layout
            .exposes
            .iter()
            .map(|e| {
                Ok(PreparedExpose {
                    path: c_path(&e.path)?,
                    writable: e.writable,
                    flags: e.flags,
                    make: c_paths(&e.make)?,
                })
            })
            .collect::<Result<_, String>>()?,
        links: layout
            .links
            .iter()
            .map(|(link, target, make)| Ok((c_path(link)?, c_path(target)?, c_paths(make)?)))
            .collect::<Result<_, String>>()?,
        read_only: layout
            .read_only
            .iter()
            .map(|(path, flags)| Ok((c_path(path)?, *flags)))
            .collect::<Result<_, String>>()?,
        cwd: c_path(&reach.cwd)?,
    })
}

/// `/proc/self/fd/<fd>`, written into `buffer` with no allocation.
fn fd_path(fd: libc::c_int, buffer: &mut [u8; 32]) -> &CStr {
    const PREFIX: &[u8] = b"/proc/self/fd/";
    buffer[..PREFIX.len()].copy_from_slice(PREFIX);
    let mut digits = [0u8; 12];
    let mut count = 0;
    let mut rest = fd.max(0) as u32;
    loop {
        digits[count] = b'0' + (rest % 10) as u8;
        count += 1;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    let mut at = PREFIX.len();
    while count > 0 {
        count -= 1;
        buffer[at] = digits[count];
        at += 1;
    }
    buffer[at] = 0;
    // The buffer holds the prefix, at most ten digits and one NUL.
    CStr::from_bytes_until_nul(&buffer[..=at]).unwrap_or(c"/proc/self/fd/0")
}

unsafe fn errno() -> libc::c_int {
    *libc::__errno_location()
}

/// Make each folder in `folders`. One that is already there is fine.
unsafe fn make_folders(folders: &[CString]) -> Result<(), Failure> {
    for folder in folders {
        if libc::mkdir(folder.as_ptr(), 0o755) != 0 && errno() != libc::EEXIST {
            return Err(Failure::last("make a folder for what it may reach"));
        }
    }
    Ok(())
}

unsafe fn make_read_only(path: &CStr, flags: libc::c_ulong) -> libc::c_int {
    libc::mount(
        std::ptr::null(),
        path.as_ptr(),
        std::ptr::null(),
        libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY | flags,
        std::ptr::null(),
    )
}

/// Put an empty folder over `path`.
unsafe fn cover(path: &CStr, options: &CStr) -> Result<(), Failure> {
    let done = libc::mount(
        c"tmpfs".as_ptr(),
        path.as_ptr(),
        c"tmpfs".as_ptr(),
        libc::MS_NOSUID | libc::MS_NODEV,
        options.as_ptr().cast(),
    );
    if done != 0 {
        return Err(Failure::last("hide a private folder"));
    }
    Ok(())
}

/// Put `/dev/null` over the file at `path`.
unsafe fn blank(path: &CStr) -> Result<(), Failure> {
    let none = std::ptr::null();
    let done = libc::mount(
        c"/dev/null".as_ptr(),
        path.as_ptr(),
        none,
        libc::MS_BIND,
        none.cast(),
    );
    if done != 0 {
        return Err(Failure::last("hide a private file"));
    }
    Ok(())
}

/// Build the view in `c`. For a child between fork and exec, already in its
/// own mount namespace with every mount private: system calls only.
///
/// # Safety
/// The caller is single-threaded and owns its mount namespace.
pub unsafe fn apply(c: &Confinement) -> Result<(), Failure> {
    let none = std::ptr::null();
    // Ends the child even where the app itself ignores the signal.
    libc::signal(libc::SIGALRM, libc::SIG_DFL);
    libc::alarm(BUILD_SECONDS);

    // Hold each folder to put back before anything covers it. Opened here,
    // in the new namespace: a handle from before it would name a mount this
    // namespace doesn't have.
    let mut handles = [-1 as libc::c_int; MAX_EXPOSES];
    for (expose, handle) in c.exposes.iter().zip(handles.iter_mut()) {
        *handle = libc::open(
            expose.path.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        );
        if *handle < 0 {
            return Err(Failure::last("open a folder it may reach"));
        }
    }

    for (path, writable) in &c.covers {
        let options = if *writable {
            WRITABLE_COVER_OPTIONS
        } else {
            SEALED_COVER_OPTIONS
        };
        cover(path, options)?;
    }
    for path in &c.files {
        blank(path)?;
    }

    // Put the folders back, each from its handle: the path may now lead into
    // an empty cover, and the handle still names the real folder.
    for (expose, handle) in c.exposes.iter().zip(handles) {
        make_folders(&expose.make)?;
        let mut buffer = [0u8; 32];
        if libc::mount(
            fd_path(handle, &mut buffer).as_ptr(),
            expose.path.as_ptr(),
            none,
            libc::MS_BIND | libc::MS_REC,
            none.cast(),
        ) != 0
        {
            return Err(Failure::last("put back a folder it may reach"));
        }
        libc::close(handle);
    }
    for (link, target, make) in &c.links {
        make_folders(make)?;
        if libc::symlink(target.as_ptr(), link.as_ptr()) != 0 && errno() != libc::EEXIST {
            return Err(Failure::last("put back a link to Python"));
        }
    }
    // What stays private inside a folder that was put back.
    for path in &c.inner_covers {
        cover(path, SEALED_COVER_OPTIONS)?;
    }
    for path in &c.inner_files {
        blank(path)?;
    }

    for expose in c.exposes.iter().filter(|e| !e.writable) {
        if make_read_only(&expose.path, expose.flags) != 0 {
            return Err(Failure::last("make Python's own files read-only"));
        }
    }
    for (path, flags) in &c.read_only {
        // One this user can't even look up, the command can't reach either.
        if make_read_only(path, *flags) != 0 && !matches!(errno(), libc::EACCES | libc::ENOENT) {
            return Err(Failure::last("make the rest of the disk read-only"));
        }
    }
    let sealed = c
        .covers
        .iter()
        .filter(|(_, writable)| !writable)
        .map(|(path, _)| path)
        .chain(&c.inner_covers);
    for path in sealed {
        if make_read_only(path, libc::MS_NOSUID | libc::MS_NODEV) != 0 {
            return Err(Failure::last("close a hidden folder"));
        }
    }

    // The working folder was entered before any of this, so the command
    // still stood on the old, now read-only, view of it.
    if libc::chdir(c.cwd.as_ptr()) != 0 {
        return Err(Failure::last("enter its working folder"));
    }
    libc::alarm(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "\
22 1 0:20 / / rw,noatime shared:1 - btrfs /dev/nvme0n1p2 rw,ssd
23 22 0:5 / /dev rw,nosuid shared:2 - devtmpfs dev rw
24 23 0:21 / /dev/shm rw,nosuid,nodev shared:3 - tmpfs tmpfs rw
25 22 0:22 / /proc rw,nosuid,nodev,noexec,relatime shared:5 - proc proc rw
26 22 0:23 / /run rw,nosuid,nodev shared:6 - tmpfs run rw
27 22 0:20 /@home /home rw,noatime shared:7 - btrfs /dev/nvme0n1p2 rw
28 22 0:24 / /tmp rw,noatime shared:8 - tmpfs tmpfs rw
29 22 0:20 /@cache /var/cache rw,noatime shared:9 - btrfs /dev/nvme0n1p2 rw
30 22 259:1 / /boot rw,relatime shared:10 - vfat /dev/nvme0n1p1 rw
31 22 0:40 / /net\\040share rw,nosuid,noexec,noatime shared:11 - nfs4 nas:/share rw
32 26 0:41 / /run/user/1000 rw,nosuid,nodev,relatime shared:12 - tmpfs tmpfs rw
33 32 0:42 / /run/user/1000/doc rw,nosuid,nodev,relatime shared:13 - fuse.portal portal rw
34 22 0:43 / /usr/share/ro ro,relatime shared:14 - squashfs /dev/loop0 ro
";

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    fn dir() -> Seen {
        Seen {
            kind: Kind::Dir,
            mount: None,
        }
    }

    /// Every folder named is there; nothing else is.
    fn dirs(list: &'static [&'static str]) -> impl Fn(&Path) -> Option<Seen> {
        move |path| list.iter().any(|d| Path::new(d) == path).then(dir)
    }

    const DISK: &[&str] = &[
        "/home",
        "/home/me",
        "/home/me/.ssh",
        "/home/me/proj",
        "/home/me/.cache/app/python/scratch/s1",
        "/home/me/.cache/app/python/venv",
        "/home/me/.local/share/uv/python/cpython-3.13.1",
        "/tmp",
        "/var/tmp",
        "/dev/shm",
        "/net share",
        "/run/user/1000",
        "/data/app",
    ];

    fn reach() -> Reach {
        Reach {
            home: Some("/home/me".into()),
            uid: 1000,
            writable: paths(&["/home/me/proj", "/home/me/.cache/app/python/scratch/s1"]),
            readable: paths(&[
                "/home/me/.cache/app/python/venv",
                "/home/me/.local/share/uv/python/cpython-3.13.1",
            ]),
            private_dirs: paths(&["/data/app"]),
            private_home_dirs: paths(&["/home/me/.ssh"]),
            private_files: Vec::new(),
            links: vec![(
                "/home/me/.local/share/uv/python/cpython-3.13".into(),
                "cpython-3.13.1".into(),
            )],
            cwd: "/home/me/proj".into(),
        }
    }

    #[test]
    fn the_mount_table_is_read_with_its_escapes_and_flags() {
        let mounts = parse_mountinfo(TABLE);
        assert_eq!(mounts.len(), 13);
        let share = &mounts[9];
        assert_eq!(share.id, 31);
        assert_eq!(share.point, Path::new("/net share"));
        assert_eq!(share.flags, libc::MS_NOSUID | libc::MS_NOEXEC);
        assert_eq!(share.fstype, "nfs4");
        assert!(mounts[12].read_only);
        assert!(!mounts[0].read_only);
    }

    #[test]
    fn the_home_folder_and_the_users_disks_are_covered_whole() {
        let plan = layout(&reach(), &parse_mountinfo(TABLE), &dirs(DISK));
        let covers: Vec<(&str, bool)> = plan
            .covers
            .iter()
            .map(|(p, w)| (p.to_str().unwrap(), *w))
            .collect();
        assert_eq!(
            covers,
            [
                ("/data/app", false),
                ("/dev/shm", true),
                // The separate /home mount takes the home folder with it,
                // and with that its credential folders.
                ("/home", false),
                ("/net share", false),
                ("/run/user/1000", false),
                ("/tmp", true),
                ("/var/tmp", true),
            ]
        );
    }

    #[test]
    fn only_the_named_folders_are_put_back() {
        let plan = layout(&reach(), &parse_mountinfo(TABLE), &dirs(DISK));
        let exposes: Vec<(&str, bool)> = plan
            .exposes
            .iter()
            .map(|e| (e.path.to_str().unwrap(), e.writable))
            .collect();
        assert_eq!(
            exposes,
            [
                ("/home/me/.cache/app/python/scratch/s1", true),
                ("/home/me/.cache/app/python/venv", false),
                ("/home/me/.local/share/uv/python/cpython-3.13.1", false),
                ("/home/me/proj", true),
            ]
        );
        // Each is made again inside the cover, from the top.
        assert_eq!(plan.exposes[3].make, paths(&["/home/me", "/home/me/proj"]));
        // The link the interpreter is found through, and its folder.
        assert_eq!(plan.links.len(), 1);
        assert_eq!(
            plan.links[0].2,
            paths(&[
                "/home/me",
                "/home/me/.local",
                "/home/me/.local/share",
                "/home/me/.local/share/uv",
                "/home/me/.local/share/uv/python"
            ])
        );
    }

    #[test]
    fn a_hidden_folder_that_holds_the_working_folder_is_covered_around_it() {
        // A notebook's scratch folder, in a server's data folder outside
        // the home folder: the data folder is covered whole, and only the
        // notebook's folder comes back.
        let mut reach = reach();
        reach.writable[0] = "/data/app/notebook_work/ab12".into();
        reach.cwd = "/data/app/notebook_work/ab12".into();
        let disk: &[&str] = &[
            "/home",
            "/home/me",
            "/home/me/.cache/app/python/scratch/s1",
            "/data/app",
            "/data/app/notebook_work",
            "/data/app/notebook_work/ab12",
        ];
        let plan = layout(&reach, &parse_mountinfo(TABLE), &dirs(disk));
        assert!(plan
            .covers
            .iter()
            .any(|(p, w)| p == Path::new("/data/app") && !*w));
        assert!(plan.inner_covers.is_empty());
        let notebook = plan
            .exposes
            .iter()
            .find(|e| e.path == Path::new("/data/app/notebook_work/ab12"))
            .expect("the notebook's folder is put back");
        assert!(notebook.writable);
        assert_eq!(
            notebook.make,
            paths(&["/data/app/notebook_work", "/data/app/notebook_work/ab12"])
        );
    }

    #[test]
    fn what_stays_in_view_becomes_read_only() {
        let plan = layout(&reach(), &parse_mountinfo(TABLE), &dirs(DISK));
        let read_only: Vec<&str> = plan
            .read_only
            .iter()
            .map(|(p, _)| p.to_str().unwrap())
            .collect();
        // Not /proc (replaced later), not what a cover hides, not what is
        // read-only already.
        assert_eq!(read_only, ["/", "/dev", "/run", "/var/cache", "/boot"]);
    }

    #[test]
    fn a_mount_that_another_hides_is_left_alone() {
        // /var/cache lies under a later mount on /var, so its path leads into
        // that one. Asking to change "the mount at /var/cache" would fail.
        let table = format!("{TABLE}40 22 0:50 / /var rw,relatime shared:20 - ext4 /dev/sdb1 rw\n");
        let on_disk = |path: &Path| {
            let mount = match path.to_str().unwrap() {
                "/var" | "/var/cache" => Some(40),
                "/boot" => Some(30),
                _ => None,
            };
            Some(Seen {
                kind: Kind::Dir,
                mount,
            })
        };
        let mut reach = reach();
        reach.home = None;
        reach.writable = paths(&["/work"]);
        reach.readable.clear();
        let plan = layout(&reach, &parse_mountinfo(&table), &on_disk);
        let read_only: Vec<&str> = plan
            .read_only
            .iter()
            .map(|(p, _)| p.to_str().unwrap())
            .collect();
        assert!(read_only.contains(&"/var"));
        assert!(read_only.contains(&"/boot"));
        assert!(!read_only.contains(&"/var/cache"));
    }

    #[test]
    fn what_is_at_a_path_is_read_from_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("file"), b"").unwrap();
        assert_eq!(look(dir.path()).map(|seen| seen.kind), Some(Kind::Dir));
        assert_eq!(
            look(&dir.path().join("file")).map(|seen| seen.kind),
            Some(Kind::Other)
        );
        assert_eq!(look(&dir.path().join("nothing")), None);
        // The root is a mount, and the kernel says which.
        let table = std::fs::read_to_string("/proc/self/mountinfo").unwrap();
        let root = look(Path::new("/")).unwrap();
        if let Some(id) = root.mount {
            assert!(parse_mountinfo(&table)
                .iter()
                .any(|m| m.id == id && m.point == Path::new("/")));
        }
    }

    #[test]
    fn a_working_folder_that_is_the_home_folder_keeps_it_but_not_its_credentials() {
        let mut reach = reach();
        reach.writable = paths(&["/home/me"]);
        reach.readable.clear();
        reach.cwd = "/home/me".into();
        // No separate /home mount here, so only the home folder rule applies.
        let table = TABLE.replace(
            "27 22 0:20 /@home /home rw,noatime shared:7 - btrfs /dev/nvme0n1p2 rw\n",
            "",
        );
        let plan = layout(&reach, &parse_mountinfo(&table), &dirs(DISK));
        let covers: Vec<&str> = plan
            .covers
            .iter()
            .map(|(p, _)| p.to_str().unwrap())
            .collect();
        assert!(!covers.contains(&"/home/me"));
        assert_eq!(plan.inner_covers, paths(&["/home/me/.ssh"]));
        assert_eq!(plan.exposes.len(), 1);
        assert!(plan.exposes[0].make.is_empty());
    }

    #[test]
    fn credentials_inside_a_working_folder_are_covered_after_it_is_put_back() {
        // The home folder is the working folder, and lies on a separate /home
        // mount, which is covered. Covering .ssh first would be undone when
        // /home is covered and the home folder put back.
        let mut reach = reach();
        reach.writable = paths(&["/home/me"]);
        reach.readable.clear();
        reach.private_files = paths(&["/home/me/.netrc"]);
        let on_disk = |path: &Path| match path.to_str().unwrap() {
            "/home/me/.netrc" => Some(Seen {
                kind: Kind::Other,
                mount: None,
            }),
            other => DISK.contains(&other).then(dir),
        };
        let plan = layout(&reach, &parse_mountinfo(TABLE), &on_disk);
        assert!(plan.covers.iter().any(|(p, _)| p == Path::new("/home")));
        assert!(!plan
            .covers
            .iter()
            .any(|(p, _)| p == Path::new("/home/me/.ssh")));
        assert_eq!(plan.inner_covers, paths(&["/home/me/.ssh"]));
        assert_eq!(plan.inner_files, paths(&["/home/me/.netrc"]));
        assert!(plan.files.is_empty());
    }

    #[test]
    fn a_working_folder_on_another_disk_is_put_back_and_the_disk_stays_hidden() {
        let mut reach = reach();
        reach.writable = paths(&["/net share/proj"]);
        reach.cwd = "/net share/proj".into();
        const WITH_PROJ: &[&str] = &["/net share", "/net share/proj", "/home", "/home/me", "/tmp"];
        let plan = layout(&reach, &parse_mountinfo(TABLE), &dirs(WITH_PROJ));
        assert!(plan
            .covers
            .iter()
            .any(|(p, _)| p == Path::new("/net share")));
        let expose = plan.exposes.iter().find(|e| e.writable).unwrap();
        assert_eq!(expose.path, Path::new("/net share/proj"));
        // Its mount's flags come with it.
        assert_eq!(expose.flags, libc::MS_NOSUID | libc::MS_NOEXEC);
        assert_eq!(expose.make, paths(&["/net share/proj"]));
    }

    #[test]
    fn a_folder_inside_one_already_put_back_needs_nothing() {
        let mut reach = reach();
        reach.writable = paths(&["/home/me/proj", "/home/me/proj/sub"]);
        reach.readable = paths(&["/home/me/proj/venv"]);
        const NESTED: &[&str] = &[
            "/home",
            "/home/me",
            "/home/me/proj",
            "/home/me/proj/sub",
            "/home/me/proj/venv",
        ];
        let plan = layout(&reach, &parse_mountinfo(TABLE), &dirs(NESTED));
        assert_eq!(plan.exposes.len(), 1);
        assert_eq!(plan.exposes[0].path, Path::new("/home/me/proj"));
    }

    #[test]
    fn the_handle_path_is_written_without_allocating() {
        let mut buffer = [0u8; 32];
        assert_eq!(fd_path(7, &mut buffer), c"/proc/self/fd/7");
        assert_eq!(fd_path(1048575, &mut buffer), c"/proc/self/fd/1048575");
    }

    #[test]
    fn links_are_followed_and_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("real-3.13.1/bin")).unwrap();
        std::fs::write(root.join("real-3.13.1/bin/python3.13"), b"").unwrap();
        std::os::unix::fs::symlink("real-3.13.1", root.join("real-3.13")).unwrap();
        std::fs::create_dir_all(root.join("venv/bin")).unwrap();
        std::os::unix::fs::symlink(
            root.join("real-3.13/bin/python3.13"),
            root.join("venv/bin/python"),
        )
        .unwrap();

        let mut links = Vec::new();
        let real = resolve_collecting_links(&root.join("venv/bin/python"), &mut links).unwrap();
        assert_eq!(real, root.join("real-3.13.1/bin/python3.13"));
        assert_eq!(
            links,
            [
                (
                    root.join("venv/bin/python"),
                    root.join("real-3.13/bin/python3.13")
                ),
                (root.join("real-3.13"), PathBuf::from("real-3.13.1")),
            ]
        );
        assert_eq!(
            resolve_collecting_links(&root.join("nowhere"), &mut links),
            None
        );
    }
}
