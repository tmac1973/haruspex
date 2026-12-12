//! The Windows calls behind [`super`]: the container's profile, the folders
//! granted to it, and starting Python (or a sandboxed command) in it.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, WAIT_FAILED};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSidToSidW, GetNamedSecurityInfoW, SetEntriesInAclW,
    SetNamedSecurityInfoW, ACCESS_MODE, DENY_ACCESS, EXPLICIT_ACCESS_W, GRANT_ACCESS,
    NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID,
    TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    AclSizeInformation, AddAce, DeriveCapabilitySidsFromName, EqualSid, FreeSid, GetAce,
    GetAclInformation, InitializeAcl, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION,
    CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, NO_INHERITANCE, OBJECT_INHERIT_ACE,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_CAPABILITIES,
    SID_AND_ATTRIBUTES, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::SystemServices::FILE_PERSISTENT_ACLS;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, InitializeProcThreadAttributeList, ResumeThread,
    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use super::{Kind, Launch, Net, TOOLCHAIN_CAPABILITY};

/// "Modify": read, write, execute and delete.
const MODIFY: u32 = 0x0013_01bf;
/// "Read and execute".
const READ_EXECUTE: u32 = 0x0012_00a9;
/// An allow entry's ACE type, and a deny entry's.
const ALLOW_ACE: u8 = 0;
const DENY_ACE: u8 = 1;
/// `HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS)`.
const PROFILE_EXISTS: i32 = 0x8007_00b7_u32 as i32;
/// `GetDriveTypeW`'s answer for a network drive.
const DRIVE_REMOTE: u32 = 4;
/// An ACE's flag for an entry it inherited rather than holds itself.
const INHERITED_ACE: u8 = 0x10;
/// Where Windows lists the AppContainer profiles a user has, one key per SID.
const MAPPINGS: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Mappings";
/// The capabilities for [`Net::All`]: `internetClient` and
/// `privateNetworkClientServer`.
const ALL_NETWORK: [&str; 2] = ["S-1-15-3-1", "S-1-15-3-3"];

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

fn last_error(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

/// A SID Windows allocated, freed the way it was made.
struct Sid {
    ptr: PSID,
    /// From `Derive…`/`Create…` (`FreeSid`), or a string (`LocalFree`).
    local: bool,
}

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: allocated by the call that `local` names.
        unsafe {
            if self.local {
                LocalFree(self.ptr);
            } else {
                FreeSid(self.ptr);
            }
        }
    }
}

/// The SID of `folder`'s container for `kind`, making its profile the first
/// time. The profile's display name is the folder, which Windows keeps (it
/// drops the description), so [`release_folders`] can find it to take the
/// grant off.
fn container_sid(kind: Kind, folder: &Path) -> Result<Sid, String> {
    let name = kind.container_name(folder);
    let wname = wide(&name);
    let plain = super::plain_path(folder);
    let folder_text = plain.to_string_lossy();
    let display = wide(if folder_text.len() < 256 {
        folder_text.as_ref()
    } else {
        "Haruspex"
    });
    let mut sid: PSID = null_mut();
    // SAFETY: the strings are NUL-terminated; `sid` is ours to receive.
    let made = unsafe {
        CreateAppContainerProfile(
            wname.as_ptr(),
            display.as_ptr(),
            display.as_ptr(),
            null(),
            0,
            &mut sid,
        )
    };
    if made == 0 {
        return Ok(Sid {
            ptr: sid,
            local: false,
        });
    }
    if made != PROFILE_EXISTS {
        return Err(format!("couldn't make its container ({made:#x})"));
    }
    // SAFETY: as above.
    let found = unsafe { DeriveAppContainerSidFromAppContainerName(wname.as_ptr(), &mut sid) };
    if found != 0 {
        return Err(format!("couldn't find its container ({found:#x})"));
    }
    Ok(Sid {
        ptr: sid,
        local: false,
    })
}

fn string_sid(s: &str) -> Result<Sid, String> {
    let mut sid: PSID = null_mut();
    // SAFETY: NUL-terminated input; `sid` is ours to receive.
    if unsafe { ConvertStringSidToSidW(wide(s).as_ptr(), &mut sid) } == 0 {
        return Err(last_error("couldn't read a capability"));
    }
    Ok(Sid {
        ptr: sid,
        local: true,
    })
}

/// The SID of the capability named `name`. Windows derives it from the name
/// alone, so it is the same on every run.
fn capability_sid(name: &str) -> Result<Sid, String> {
    let mut groups: *mut PSID = null_mut();
    let mut group_count = 0u32;
    let mut caps: *mut PSID = null_mut();
    let mut cap_count = 0u32;
    // SAFETY: NUL-terminated name; the out pointers are ours, freed below.
    let ok = unsafe {
        DeriveCapabilitySidsFromName(
            wide(name).as_ptr(),
            &mut groups,
            &mut group_count,
            &mut caps,
            &mut cap_count,
        )
    };
    if ok == 0 {
        return Err(last_error("couldn't make its toolchain capability"));
    }
    // SAFETY: each array holds its count of SIDs, every one and the arrays
    // themselves allocated with LocalAlloc. The first capability SID is
    // kept (and freed by `Sid`); the rest is freed here.
    unsafe {
        for i in 0..group_count as usize {
            LocalFree(*groups.add(i));
        }
        LocalFree(groups.cast());
        let kept = (cap_count > 0).then(|| *caps);
        for i in 1..cap_count as usize {
            LocalFree(*caps.add(i));
        }
        LocalFree(caps.cast());
        kept.map(|ptr| Sid { ptr, local: true })
            .ok_or_else(|| "couldn't make its toolchain capability".to_string())
    }
}

/// A file's DACL, kept with the descriptor that owns it.
struct Dacl {
    acl: *mut ACL,
    descriptor: PSECURITY_DESCRIPTOR,
}

impl Drop for Dacl {
    fn drop(&mut self) {
        // SAFETY: allocated by GetNamedSecurityInfoW.
        unsafe { LocalFree(self.descriptor) };
    }
}

/// What to tell `SetNamedSecurityInfoW` when writing back `dacl`: the DACL,
/// and that it stays protected when it was. Without that it would start
/// inheriting from its parent: Node's MSI protects `C:\Program Files\nodejs`,
/// and one grant there left it inheriting all of Program Files' entries.
fn dacl_write(dacl: &Dacl) -> u32 {
    use windows_sys::Win32::Security::{GetSecurityDescriptorControl, SE_DACL_PROTECTED};
    let mut control = 0u16;
    let mut revision = 0u32;
    // SAFETY: `dacl.descriptor` is the file's own, from GetNamedSecurityInfoW.
    let read =
        unsafe { GetSecurityDescriptorControl(dacl.descriptor, &mut control, &mut revision) };
    if read != 0 && control & SE_DACL_PROTECTED != 0 {
        DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION
    } else {
        DACL_SECURITY_INFORMATION
    }
}

fn dacl_of(path: &[u16]) -> Result<Dacl, String> {
    let mut acl: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: `path` is NUL-terminated; the out pointers are ours.
    let status = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(format!(
            "couldn't read its permissions: {}",
            std::io::Error::from_raw_os_error(status as i32)
        ));
    }
    Ok(Dacl { acl, descriptor })
}

/// Whether `dacl` already holds an entry of `ace_type` for `sid` covering
/// `access`: for an allow entry, one that reaches what's inside too.
fn has_entry(dacl: &Dacl, sid: &Sid, access: u32, ace_type: u8) -> bool {
    if dacl.acl.is_null() {
        return false;
    }
    let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `dacl.acl` is a valid ACL; `info` is sized for the class asked.
    let ok = unsafe {
        GetAclInformation(
            dacl.acl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    };
    if ok == 0 {
        return false;
    }
    let inherits = (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE) as u8;
    (0..info.AceCount).any(|i| {
        let mut ace: *mut std::ffi::c_void = null_mut();
        // SAFETY: `i` is below the ACL's count.
        if unsafe { GetAce(dacl.acl, i, &mut ace) } == 0 {
            return false;
        }
        // SAFETY: every ACE starts with its header; only allow and deny ACEs
        // (types 0 and 1, laid out alike) are read further, as
        // ACCESS_ALLOWED_ACE.
        unsafe {
            let header = &*(ace as *const ACE_HEADER);
            if header.AceType != ace_type
                || (ace_type == ALLOW_ACE && header.AceFlags & inherits != inherits)
            {
                return false;
            }
            let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
            allowed.Mask & access == access
                && EqualSid((&allowed.SidStart as *const u32).cast_mut().cast(), sid.ptr) != 0
        }
    })
}

/// Give `sid` `access` to `path` and everything in it.
fn set_access(path: &Path, sid: &Sid, access: u32) -> Result<(), String> {
    set_entry(path, sid, access, GRANT_ACCESS)
}

/// Keep `sids` out of the file `path`, whatever its folder grants them: its
/// DACL stops inheriting, keeps every other entry (the inherited ones made
/// its own) and drops every entry for them, so nothing allows them in.
///
/// Not a deny entry: an AppContainer's access check doesn't honour one for
/// its package or a capability. On wintest, `credentials.toml` carried a
/// deny for both and the container still read it through the allow it
/// inherited from the granted cargo folder.
fn shut_out(path: &Path, sids: &[&Sid]) -> Result<(), String> {
    let wpath = wide(path);
    let dacl = dacl_of(&wpath)?;
    if dacl.acl.is_null() {
        // No DACL lets everyone in: there is nothing to take them out of.
        return Err(format!(
            "{} has no permissions to keep it out of",
            path.display()
        ));
    }
    let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `dacl.acl` is a valid ACL; `info` is sized for the class asked.
    let ok = unsafe {
        GetAclInformation(
            dacl.acl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    };
    if ok == 0 {
        return Err(last_error("couldn't read its permissions"));
    }
    // Kept entries, denials first, each made the file's own.
    let mut deny = Vec::new();
    let mut rest = Vec::new();
    for i in 0..info.AceCount {
        let mut ace: *mut std::ffi::c_void = null_mut();
        // SAFETY: `i` is below the ACL's count.
        if unsafe { GetAce(dacl.acl, i, &mut ace) } == 0 {
            return Err(last_error("couldn't read its permissions"));
        }
        // SAFETY: every ACE starts with its header and is `AceSize` long;
        // only allow and deny ACEs (types 0 and 1, laid out alike) are read
        // further, as ACCESS_ALLOWED_ACE.
        let (ace_type, bytes, theirs) = unsafe {
            let header = &*(ace as *const ACE_HEADER);
            let bytes =
                std::slice::from_raw_parts(ace as *const u8, header.AceSize as usize).to_vec();
            let theirs = (header.AceType == ALLOW_ACE || header.AceType == DENY_ACE) && {
                let entry = &*(ace as *const ACCESS_ALLOWED_ACE);
                let entry_sid = (&entry.SidStart as *const u32).cast_mut().cast();
                sids.iter().any(|sid| EqualSid(entry_sid, sid.ptr) != 0)
            };
            (header.AceType, bytes, theirs)
        };
        if theirs {
            continue;
        }
        let mut own = bytes;
        own[1] &= !INHERITED_ACE;
        if ace_type == DENY_ACE {
            deny.push(own);
        } else {
            rest.push(own);
        }
    }
    let size = std::mem::size_of::<ACL>() + deny.iter().chain(&rest).map(Vec::len).sum::<usize>();
    // u32s, for the ACL's alignment.
    let mut buf = vec![0u32; size.div_ceil(4)];
    let new_acl = buf.as_mut_ptr() as *mut ACL;
    // SAFETY: `dacl.acl` is a valid ACL; `buf` holds `size` bytes, enough
    // for the header and every kept entry.
    unsafe {
        let revision = u32::from((*dacl.acl).AclRevision);
        if InitializeAcl(new_acl, size as u32, revision) == 0 {
            return Err(last_error("couldn't build its permissions"));
        }
        for entry in deny.iter().chain(&rest) {
            if AddAce(
                new_acl,
                revision,
                u32::MAX,
                entry.as_ptr().cast(),
                entry.len() as u32,
            ) == 0
            {
                return Err(last_error("couldn't build its permissions"));
            }
        }
    }
    // SAFETY: `wpath` is NUL-terminated; `new_acl` lives in `buf` until after.
    let status = unsafe {
        SetNamedSecurityInfoW(
            wpath.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new_acl,
            null(),
        )
    };
    if status != 0 {
        return Err(format!(
            "couldn't keep it out of {}: {}",
            path.display(),
            std::io::Error::from_raw_os_error(status as i32)
        ));
    }
    Ok(())
}

fn set_entry(path: &Path, sid: &Sid, access: u32, mode: ACCESS_MODE) -> Result<(), String> {
    let wpath = wide(path);
    let dacl = dacl_of(&wpath)?;
    let (ace_type, inheritance) = if mode == DENY_ACCESS {
        (DENY_ACE, NO_INHERITANCE)
    } else {
        (ALLOW_ACE, SUB_CONTAINERS_AND_OBJECTS_INHERIT)
    };
    if has_entry(&dacl, sid, access, ace_type) {
        return Ok(());
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: mode,
        grfInheritance: inheritance,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: sid.ptr.cast(),
        },
    };
    let mut new_acl: *mut ACL = null_mut();
    // SAFETY: one valid entry; `dacl.acl` is the file's own; `new_acl` is ours.
    let status = unsafe { SetEntriesInAclW(1, &entry, dacl.acl, &mut new_acl) };
    if status != 0 {
        return Err(format!(
            "couldn't change the permissions of {}: {}",
            path.display(),
            std::io::Error::from_raw_os_error(status as i32)
        ));
    }
    // Windows carries an inheritable entry down to what's already inside,
    // in one call (4 s for 50,000 files, where icacls /T takes 23 s).
    // SAFETY: `wpath` is NUL-terminated; `new_acl` is valid until freed below.
    let status = unsafe {
        SetNamedSecurityInfoW(
            wpath.as_ptr(),
            SE_FILE_OBJECT,
            dacl_write(&dacl),
            null_mut(),
            null_mut(),
            new_acl,
            null(),
        )
    };
    // SAFETY: allocated by SetEntriesInAclW.
    unsafe { LocalFree(new_acl.cast()) };
    if status != 0 {
        return Err(format!(
            "couldn't give it {}: {}",
            path.display(),
            std::io::Error::from_raw_os_error(status as i32)
        ));
    }
    Ok(())
}

/// Take every entry for `sids` off `path` and what inherited it, in one
/// pass over the tree.
fn revoke(path: &Path, sids: &[Sid]) -> Result<(), String> {
    if sids.is_empty() {
        return Ok(());
    }
    let wpath = wide(path);
    let dacl = dacl_of(&wpath)?;
    let entries: Vec<EXPLICIT_ACCESS_W> = sids
        .iter()
        .map(|sid| EXPLICIT_ACCESS_W {
            grfAccessPermissions: 0,
            grfAccessMode: REVOKE_ACCESS,
            grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                ptstrName: sid.ptr.cast(),
            },
        })
        .collect();
    let mut new_acl: *mut ACL = null_mut();
    // SAFETY: `entries` are valid; `dacl.acl` is the file's own.
    let status = unsafe {
        SetEntriesInAclW(
            entries.len() as u32,
            entries.as_ptr(),
            dacl.acl,
            &mut new_acl,
        )
    };
    if status != 0 {
        return Err(format!(
            "couldn't change the permissions of {}: {}",
            path.display(),
            std::io::Error::from_raw_os_error(status as i32)
        ));
    }
    // SAFETY: as in `set_access`.
    let status = unsafe {
        SetNamedSecurityInfoW(
            wpath.as_ptr(),
            SE_FILE_OBJECT,
            dacl_write(&dacl),
            null_mut(),
            null_mut(),
            new_acl,
            null(),
        )
    };
    // SAFETY: allocated by SetEntriesInAclW.
    unsafe { LocalFree(new_acl.cast()) };
    if status != 0 {
        return Err(format!(
            "couldn't change the permissions of {}: {}",
            path.display(),
            std::io::Error::from_raw_os_error(status as i32)
        ));
    }
    Ok(())
}

fn sid_string(sid: PSID) -> Option<String> {
    let mut text: windows_sys::core::PWSTR = null_mut();
    // SAFETY: `sid` is a valid SID; `text` is ours, freed below.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return None;
    }
    // SAFETY: a NUL-terminated string Windows allocated.
    let out = unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    };
    // SAFETY: allocated by ConvertSidToStringSidW.
    unsafe { LocalFree(text.cast()) };
    Some(out)
}

/// The SIDs that `dacl`'s own allow entries (not inherited ones) name.
fn explicit_allow_sids(dacl: &Dacl) -> Vec<String> {
    if dacl.acl.is_null() {
        return Vec::new();
    }
    let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: as in `already_granted`.
    let ok = unsafe {
        GetAclInformation(
            dacl.acl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    };
    if ok == 0 {
        return Vec::new();
    }
    (0..info.AceCount)
        .filter_map(|i| {
            let mut ace: *mut std::ffi::c_void = null_mut();
            // SAFETY: `i` is below the ACL's count; only allow ACEs are read
            // further.
            unsafe {
                if GetAce(dacl.acl, i, &mut ace) == 0 {
                    return None;
                }
                let header = &*(ace as *const ACE_HEADER);
                if header.AceType != 0 || header.AceFlags & INHERITED_ACE != 0 {
                    return None;
                }
                let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
                sid_string((&allowed.SidStart as *const u32).cast_mut().cast())
            }
        })
        .collect()
}

/// An AppContainer profile of this user's: its SID, its name, and its
/// display name (for ours, the working folder).
struct Profile {
    sid: String,
    name: String,
    display: Option<String>,
}

fn profiles() -> Vec<Profile> {
    let mut key: HKEY = null_mut();
    // SAFETY: NUL-terminated path; `key` is ours, closed below.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            wide(MAPPINGS).as_ptr(),
            0,
            KEY_READ,
            &mut key,
        )
    } != 0
    {
        return Vec::new();
    }
    let value = |sub: &[u16], name: &str| -> Option<String> {
        let mut buf = [0u16; 2048];
        let mut size = std::mem::size_of_val(&buf) as u32;
        // SAFETY: `sub` and the name are NUL-terminated; `buf` is `size` bytes.
        let status = unsafe {
            RegGetValueW(
                key,
                sub.as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        (status == 0).then(|| {
            let len = (size as usize / 2).saturating_sub(1);
            String::from_utf16_lossy(&buf[..len])
        })
    };
    let mut out = Vec::new();
    for index in 0.. {
        let mut sub = [0u16; 256];
        let mut len = sub.len() as u32;
        // SAFETY: `sub` holds `len` characters; the rest is unused.
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                sub.as_mut_ptr(),
                &mut len,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if status != 0 {
            break;
        }
        let sub = &sub[..=len as usize];
        if let Some(name) = value(sub, "Moniker") {
            out.push(Profile {
                sid: String::from_utf16_lossy(&sub[..len as usize]),
                name,
                display: value(sub, "DisplayName"),
            });
        }
    }
    // SAFETY: opened above.
    unsafe { RegCloseKey(key) };
    out
}

/// Give back what Haruspex's containers hold on folders no session uses:
/// delete every container whose working folder isn't in `in_use`, taking its
/// grant off that folder, and take entries for containers that no longer
/// exist off `shared` (the environment and interpreter every container
/// reads). A later run in a folder grants it again; a container's SID comes
/// from its name, so it is the same one.
pub fn release_folders(in_use: &[PathBuf], shared: &[PathBuf]) {
    // A folder as stored and as resolved (`sandboxed_python` names the
    // container from the resolved one; a junction resolves elsewhere).
    let keep: HashSet<String> = in_use
        .iter()
        .flat_map(|f| [Some(f.clone()), std::fs::canonicalize(f).ok()])
        .flatten()
        .map(|f| super::container_name(&f).to_lowercase())
        .collect();
    for profile in profiles() {
        let name = profile.name.to_lowercase();
        let folder = profile.display.as_deref().map(Path::new);
        // A command's container is kept while its folder is there: a job's
        // folder is in no session's list, and its container holds no grant
        // anywhere else but the folder's git data.
        if name.starts_with(&Kind::Command.prefix().to_lowercase())
            && !folder.is_some_and(|f| f.is_absolute() && f.is_dir())
        {
            // SAFETY: NUL-terminated name.
            unsafe { DeleteAppContainerProfile(wide(&profile.name).as_ptr()) };
            continue;
        }
        if !name.starts_with(&Kind::Python.prefix().to_lowercase()) || keep.contains(&name) {
            continue;
        }
        if let (Some(folder), Ok(sid)) = (
            profile.display.as_deref().map(Path::new),
            string_sid(&profile.sid),
        ) {
            if folder.is_absolute() && folder.exists() {
                if let Err(e) = revoke(folder, &[sid]) {
                    log::warn!("[python] couldn't take a sandbox grant off a folder: {e}");
                }
            }
        }
        // SAFETY: NUL-terminated name.
        unsafe { DeleteAppContainerProfile(wide(&profile.name).as_ptr()) };
    }
    let live: HashSet<String> = profiles()
        .into_iter()
        .map(|p| p.sid.to_uppercase())
        .collect();
    for folder in shared {
        let Ok(dacl) = dacl_of(&wide(folder)) else {
            continue;
        };
        // An AppContainer's SID (S-1-15-2-…) with no profile behind it.
        let stale: Vec<Sid> = explicit_allow_sids(&dacl)
            .into_iter()
            .filter(|s| s.starts_with("S-1-15-2-") && !live.contains(&s.to_uppercase()))
            .filter_map(|s| string_sid(&s).ok())
            .collect();
        drop(dacl);
        if let Err(e) = revoke(folder, &stale) {
            log::warn!("[python] couldn't tidy the sandbox's Python folders: {e}");
        }
    }
}

/// The SID of `folder`'s container, as Windows lists it, while it exists.
#[cfg(test)]
pub fn container_sid_of(folder: &Path) -> Option<String> {
    let name = super::container_name(folder).to_lowercase();
    profiles()
        .into_iter()
        .find(|p| p.name.to_lowercase() == name)
        .map(|p| p.sid)
}

/// Whether `folder` has a command container, as Windows lists them.
#[cfg(test)]
pub fn command_container_exists(folder: &Path) -> bool {
    let name = Kind::Command.container_name(folder).to_lowercase();
    profiles().iter().any(|p| p.name.to_lowercase() == name)
}

/// [`TOOLCHAIN_CAPABILITY`]'s SID, as text.
#[cfg(test)]
pub fn toolchain_capability_sid() -> String {
    let sid = capability_sid(TOOLCHAIN_CAPABILITY).unwrap();
    sid_string(sid.ptr).unwrap()
}

/// Whether `path`'s DACL is protected (inherits nothing).
#[cfg(test)]
pub fn dacl_protected(path: &Path) -> bool {
    dacl_of(&wide(path)).is_ok_and(|d| dacl_write(&d) & PROTECTED_DACL_SECURITY_INFORMATION != 0)
}

/// Whether `sid` holds its own entry on `on`.
#[cfg(test)]
pub fn holds_grant(sid: &str, on: &Path) -> bool {
    dacl_of(&wide(on))
        .map(|d| {
            explicit_allow_sids(&d)
                .iter()
                .any(|s| s.eq_ignore_ascii_case(sid))
        })
        .unwrap_or(false)
}

/// `ALL APPLICATION PACKAGES`: every AppContainer, the sandbox's included.
const APP_PACKAGES: &str = "S-1-15-2-1";
const INHERIT_ONLY: u8 = 0x08;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;
const FILE_READ_ATTRIBUTES: u32 = 0x0080;
/// What `lstat` on a folder needs, and passing through it: synchronize,
/// traverse and read attributes. Not its list of names.
const SEE: u32 = 0x0010_0000 | 0x0020 | FILE_READ_ATTRIBUTES;

/// Over `folder`'s allow entries for the toolchain capability or `ALL
/// APPLICATION PACKAGES` whose rights pass `rights`: whether one applies to
/// the folder itself, and whether one is inherited by what's inside. `None`
/// when its permissions can't be read.
fn sandbox_allows(folder: &Path, rights: impl Fn(u32) -> bool) -> Option<(bool, bool)> {
    let dacl = dacl_of(&wide(folder)).ok()?;
    let sids = [
        string_sid(APP_PACKAGES).ok()?,
        capability_sid(TOOLCHAIN_CAPABILITY).ok()?,
    ];
    if dacl.acl.is_null() {
        return Some((true, true));
    }
    let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `dacl.acl` is a valid ACL; `info` is sized for the class asked.
    let ok = unsafe {
        GetAclInformation(
            dacl.acl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    };
    if ok == 0 {
        return None;
    }
    let inherits = (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE) as u8;
    let (mut itself, mut inside) = (false, false);
    for i in 0..info.AceCount {
        let mut ace: *mut std::ffi::c_void = null_mut();
        // SAFETY: `i` is below the ACL's count.
        if unsafe { GetAce(dacl.acl, i, &mut ace) } == 0 {
            continue;
        }
        // SAFETY: every ACE starts with its header; only allow ACEs are read
        // further, as ACCESS_ALLOWED_ACE.
        unsafe {
            let header = &*(ace as *const ACE_HEADER);
            if header.AceType != ALLOW_ACE {
                continue;
            }
            let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
            let entry_sid = (&allowed.SidStart as *const u32).cast_mut().cast();
            if !sids.iter().any(|sid| EqualSid(entry_sid, sid.ptr) != 0) || !rights(allowed.Mask) {
                continue;
            }
            if header.AceFlags & INHERIT_ONLY == 0 {
                itself = true;
            }
            if header.AceFlags & inherits == inherits {
                inside = true;
            }
        }
    }
    Some((itself, inside))
}

/// Whether a sandboxed command may read `folder` and what's in it: an
/// allow entry for the toolchain capability or `ALL APPLICATION PACKAGES`
/// on the folder and one its contents inherit. Program Files gives both, but
/// an installer may replace a folder's permissions (Node's leaves it out).
/// A folder whose permissions can't be read counts as readable: a grant
/// could do no more.
pub fn sandbox_reads(folder: &Path) -> bool {
    let reads = |mask: u32| {
        mask & READ_EXECUTE == READ_EXECUTE
            || mask & GENERIC_ALL != 0
            || (mask & GENERIC_READ != 0 && mask & GENERIC_EXECUTE != 0)
    };
    sandbox_allows(folder, reads).is_none_or(|(itself, inside)| itself && inside)
}

/// Whether a sandboxed command may read `folder`'s own attributes, as
/// Node's `realpath` does for every folder above a path (`lstat`). A drive's
/// root and `C:\Users` give AppContainers nothing.
pub fn sandbox_sees(folder: &Path) -> bool {
    let sees =
        |mask: u32| mask & FILE_READ_ATTRIBUTES != 0 || mask & (GENERIC_READ | GENERIC_ALL) != 0;
    sandbox_allows(folder, sees).is_none_or(|(itself, _)| itself)
}

/// Let sandboxed commands (the toolchain capability) read and run what's in
/// `folder`. Needs the right to change its permissions: an administrator's,
/// for a folder under Program Files.
pub fn grant_sandbox_read(folder: &Path) -> Result<(), String> {
    set_access(folder, &capability_sid(TOOLCHAIN_CAPABILITY)?, READ_EXECUTE)
}

/// Let sandboxed commands read `folder`'s own attributes and pass through
/// it, and nothing of what's inside ([`SEE`], not inherited).
pub fn grant_sandbox_see(folder: &Path) -> Result<(), String> {
    add_own_entry(folder, &capability_sid(TOOLCHAIN_CAPABILITY)?, SEE)
}

/// Allow `sid` `access` to `path` itself, nothing inside inheriting it.
///
/// Not through `SetNamedSecurityInfoW`, which carries inheritance down to
/// everything inside whenever it writes a folder's DACL: for one entry on
/// the profile folder it re-wrote the whole profile, minutes on wintest.
/// `SetFileSecurityW` writes the folder's own descriptor and nothing more,
/// which is all an entry that isn't inherited needs.
fn add_own_entry(path: &Path, sid: &Sid, access: u32) -> Result<(), String> {
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorControl, InitializeSecurityDescriptor, SetFileSecurityW,
        SetSecurityDescriptorControl, SetSecurityDescriptorDacl, SECURITY_DESCRIPTOR,
        SE_DACL_AUTO_INHERITED, SE_DACL_PROTECTED,
    };
    let wpath = wide(path);
    let dacl = dacl_of(&wpath)?;
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: sid.ptr.cast(),
        },
    };
    let mut new_acl: *mut ACL = null_mut();
    // SAFETY: one valid entry; `dacl.acl` is the file's own; `new_acl` is ours.
    let status = unsafe { SetEntriesInAclW(1, &entry, dacl.acl, &mut new_acl) };
    if status != 0 {
        return Err(format!(
            "couldn't change the permissions of {}: {}",
            path.display(),
            std::io::Error::from_raw_os_error(status as i32)
        ));
    }
    let keep = SE_DACL_AUTO_INHERITED | SE_DACL_PROTECTED;
    let mut sd: SECURITY_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let sd_ptr: PSECURITY_DESCRIPTOR = (&mut sd as *mut SECURITY_DESCRIPTOR).cast();
    // SAFETY: `dacl.descriptor` is the file's; `sd` is ours and points at
    // `new_acl`, which lives until it's freed after the write.
    let ok = unsafe {
        let mut control = 0u16;
        let mut revision = 0u32;
        GetSecurityDescriptorControl(dacl.descriptor, &mut control, &mut revision) != 0
            && InitializeSecurityDescriptor(sd_ptr, 1) != 0
            && SetSecurityDescriptorDacl(sd_ptr, 1, new_acl, 0) != 0
            && SetSecurityDescriptorControl(sd_ptr, keep, control & keep) != 0
            && SetFileSecurityW(wpath.as_ptr(), DACL_SECURITY_INFORMATION, sd_ptr) != 0
    };
    let result = if ok {
        Ok(())
    } else {
        Err(last_error(&format!(
            "couldn't change the permissions of {}",
            path.display()
        )))
    };
    // SAFETY: allocated by SetEntriesInAclW.
    unsafe { LocalFree(new_acl.cast()) };
    result
}

/// Start `exe` with `args` as an administrator (Windows asks first), hidden,
/// and wait for its exit code. `Ok(None)` when the person said no.
pub fn run_elevated(exe: &Path, args: &[OsString]) -> Result<Option<u32>, String> {
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    const SW_HIDE: i32 = 0;
    const ERROR_CANCELLED: i32 = 1223;
    let mut line: Vec<u16> = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            line.push(u16::from(b' '));
        }
        line.extend(quote(arg));
    }
    line.push(0);
    let verb = wide("runas");
    let file = wide(exe);
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = line.as_ptr();
    info.nShow = SW_HIDE;
    // SAFETY: every string is NUL-terminated and outlives the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_CANCELLED) {
            return Ok(None);
        }
        return Err(format!("couldn't start it as an administrator: {err}"));
    }
    let process = info.hProcess;
    if process.is_null() {
        return Err("Windows started it without a process to wait for".into());
    }
    let mut code = 0u32;
    // SAFETY: `process` is the handle asked for with SEE_MASK_NOCLOSEPROCESS.
    unsafe {
        WaitForSingleObject(process, INFINITE);
        let got = GetExitCodeProcess(process, &mut code);
        CloseHandle(process);
        if got == 0 {
            return Err(last_error("couldn't read its exit code"));
        }
    }
    Ok(Some(code))
}

/// Refuse a working folder the sandbox can't keep Python to: on a network
/// drive, which an AppContainer can't open, or on a drive that holds no
/// permissions (FAT32, exFAT), where a grant can't be made.
pub fn check_folder(folder: &Path) -> Result<(), String> {
    let wfolder = wide(folder);
    let shown = super::plain_path(folder);
    let mut root = [0u16; 1024];
    // SAFETY: NUL-terminated input; `root` is the size given.
    if unsafe { GetVolumePathNameW(wfolder.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
        // Unknown: the grant reports what's wrong.
        return Ok(());
    }
    // SAFETY: `root` is NUL-terminated by the call above.
    if unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_REMOTE {
        return Err(format!(
            "{} is on a network drive, and sandboxed Python can't work there. Use a folder on this computer.",
            shown.display()
        ));
    }
    let mut flags = 0u32;
    // SAFETY: as above; only the flags are asked for.
    let read = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    };
    if read != 0 && flags & FILE_PERSISTENT_ACLS == 0 {
        return Err(format!(
            "{} is on a drive without file permissions (FAT32 or exFAT), so sandboxed Python can't be kept to it. Use a folder on an NTFS drive.",
            shown.display()
        ));
    }
    Ok(())
}

/// The environment block for Python: the helper's own, which the runner
/// already cut down, with what Windows programs expect to find.
fn environment_block() -> Vec<u16> {
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    vars.sort_by_key(|(k, _)| k.to_string_lossy().to_uppercase());
    let mut block = Vec::new();
    for (key, value) in vars {
        block.extend(key.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

fn quote(arg: &OsStr) -> Vec<u16> {
    let s = arg.to_string_lossy();
    if !s.is_empty() && !s.contains([' ', '\t', '"']) {
        return s.encode_utf16().collect();
    }
    // The rules `CommandLineToArgvW` reads back: backslashes double before
    // a quote, and a quote is escaped.
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in s.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                out.push('"');
                slashes = 0;
                continue;
            }
            _ => {}
        }
        if c != '\\' {
            out.extend(std::iter::repeat_n('\\', slashes));
            slashes = 0;
            out.push(c);
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out.encode_utf16().collect()
}

/// Start `launch` in `sid`'s container, holding `extra` capabilities as well
/// as its network's, wait for it, and return its exit code.
fn run(launch: &Launch, sid: &Sid, extra: Vec<Sid>) -> Result<u32, String> {
    let mut caps: Vec<Sid> = match launch.net {
        Net::Isolated => Vec::new(),
        Net::All => ALL_NETWORK
            .iter()
            .map(|s| string_sid(s))
            .collect::<Result<_, _>>()?,
    };
    caps.extend(extra);
    let mut cap_list: Vec<SID_AND_ATTRIBUTES> = caps
        .iter()
        .map(|c| SID_AND_ATTRIBUTES {
            Sid: c.ptr,
            Attributes: 0x4, // SE_GROUP_ENABLED
        })
        .collect();
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: sid.ptr,
        Capabilities: if cap_list.is_empty() {
            null_mut()
        } else {
            cap_list.as_mut_ptr()
        },
        CapabilityCount: cap_list.len() as u32,
        Reserved: 0,
    };
    let mut size = 0usize;
    // SAFETY: the first call only reports the size.
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
    let mut list_buf = vec![0u8; size];
    let list = list_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
    // SAFETY: `list_buf` is the size asked for; `security` outlives the process
    // creation below.
    unsafe {
        if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0 {
            return Err(last_error("couldn't prepare its container"));
        }
        if UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            (&security as *const SECURITY_CAPABILITIES).cast(),
            std::mem::size_of::<SECURITY_CAPABILITIES>(),
            null_mut(),
            null(),
        ) == 0
        {
            return Err(last_error("couldn't prepare its container"));
        }
    }
    let mut line: Vec<u16> = quote(launch.program.as_os_str());
    for arg in &launch.args {
        line.push(u16::from(b' '));
        line.extend(quote(arg));
    }
    line.push(0);
    let env = environment_block();
    let cwd = wide(&launch.cwd);
    // SAFETY: plain structs, zero is their empty state.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    // SAFETY: reading this process's own standard handles.
    unsafe {
        startup.StartupInfo.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
        startup.StartupInfo.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
        startup.StartupInfo.hStdError = GetStdHandle(STD_ERROR_HANDLE);
    }
    startup.lpAttributeList = list;
    // A job that ends everything in it when its last handle closes: the
    // helper's, so a runner that kills the helper ends Python and whatever
    // Python started.
    // SAFETY: plain Win32 calls on handles made here.
    let job: HANDLE = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(last_error("couldn't make its job"));
    }
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `limits` is the struct the class names.
    unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
    }
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: every buffer is NUL-terminated and lives across the call; the
    // standard handles are inherited, as `STARTF_USESTDHANDLES` asks.
    let made = unsafe {
        CreateProcessW(
            null(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_SUSPENDED
                | CREATE_NO_WINDOW
                | CREATE_UNICODE_ENVIRONMENT,
            env.as_ptr().cast(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    };
    if made == 0 {
        return Err(last_error(&format!(
            "couldn't start {}",
            launch.program.display()
        )));
    }
    let mut code = 0u32;
    // SAFETY: the handles are this process's, from CreateProcessW.
    unsafe {
        if AssignProcessToJobObject(job, info.hProcess) == 0 {
            let error = last_error("couldn't put it in its job");
            windows_sys::Win32::System::Threading::TerminateProcess(info.hProcess, 1);
            return Err(error);
        }
        ResumeThread(info.hThread);
        CloseHandle(info.hThread);
        if WaitForSingleObject(info.hProcess, INFINITE) == WAIT_FAILED {
            return Err(last_error("lost track of it"));
        }
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    // The job's handle closes as the helper exits.
    Ok(code)
}

/// Grant a command's toolchain folders to `cap`. A toolchain that can't be granted (a folder
/// the user doesn't own, say) is left as it is: the command then fails on
/// it as it would on any folder it can't read, and the rest still work.
fn grant_toolchains(launch: &Launch, cap: &Sid) {
    for folder in &launch.shared_writable {
        let _ = set_access(folder, cap, MODIFY);
    }
    for folder in &launch.shared_readable {
        let _ = set_access(folder, cap, READ_EXECUTE);
    }
}

/// Keep `launch`'s denied files from the container and its capability.
/// These do have to hold, so a failure stops the run.
fn deny_files(launch: &Launch, sid: &Sid, cap: &Sid) -> Result<(), String> {
    for file in launch.denied.iter().filter(|f| f.is_file()) {
        shut_out(file, &[sid, cap])?;
    }
    Ok(())
}

/// The helper: `args` are what follows `HELPER_FLAG --python` or
/// `--command` (see [`Launch::to_args`]). Grants the folders, runs the
/// program, and exits with its code; any failure says what it couldn't do,
/// on stderr, and exits 125.
pub fn helper_main(kind: Kind, args: Vec<OsString>) -> ! {
    use std::io::Write;
    let outcome = Launch::from_args(args).and_then(|launch| {
        let sid = container_sid(kind, &launch.cwd)?;
        for folder in &launch.writable {
            set_access(folder, &sid, MODIFY)?;
        }
        for folder in &launch.readable {
            set_access(folder, &sid, READ_EXECUTE)?;
        }
        let extra = match kind {
            Kind::Python => Vec::new(),
            Kind::Command => {
                let cap = capability_sid(TOOLCHAIN_CAPABILITY)?;
                grant_toolchains(&launch, &cap);
                deny_files(&launch, &sid, &cap)?;
                vec![cap]
            }
        };
        run(&launch, &sid, extra)
    });
    match outcome {
        Ok(code) => std::process::exit(code as i32),
        Err(why) => {
            let who = match kind {
                Kind::Python => "Python's sandbox",
                Kind::Command => "The network sandbox",
            };
            let _ = writeln!(std::io::stderr(), "{who}: {why}");
            std::process::exit(125);
        }
    }
}
