//! The Windows calls behind [`super`]: the container's profile, the folders
//! granted to it, and starting Python in it.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, WAIT_FAILED};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSidToSidW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW,
    EXPLICIT_ACCESS_W, GRANT_ACCESS, NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS, SE_FILE_OBJECT,
    TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    AclSizeInformation, EqualSid, FreeSid, GetAce, GetAclInformation, ACCESS_ALLOWED_ACE,
    ACE_HEADER, ACL, ACL_SIZE_INFORMATION, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION,
    OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR, PSID, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, InitializeProcThreadAttributeList, ResumeThread,
    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use super::{container_name, Launch, Net};

/// "Modify": read, write, execute and delete.
const MODIFY: u32 = 0x0013_01bf;
/// "Read and execute".
const READ_EXECUTE: u32 = 0x0012_00a9;
/// `HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS)`.
const PROFILE_EXISTS: i32 = 0x8007_00b7_u32 as i32;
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

/// The SID of `name`'s container, making its profile the first time.
fn container_sid(name: &str) -> Result<Sid, String> {
    let wname = wide(name);
    let mut sid: PSID = null_mut();
    // SAFETY: the strings are NUL-terminated; `sid` is ours to receive.
    let made = unsafe {
        CreateAppContainerProfile(
            wname.as_ptr(),
            wname.as_ptr(),
            wname.as_ptr(),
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

/// Whether `dacl` already lets `sid` do `access` here and below.
fn already_granted(dacl: &Dacl, sid: &Sid, access: u32) -> bool {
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
        // SAFETY: every ACE starts with its header; only allow ACEs (type 0)
        // are read further, as ACCESS_ALLOWED_ACE.
        unsafe {
            let header = &*(ace as *const ACE_HEADER);
            if header.AceType != 0 || header.AceFlags & inherits != inherits {
                return false;
            }
            let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
            allowed.Mask & access == access
                && EqualSid((&allowed.SidStart as *const u32).cast_mut().cast(), sid.ptr) != 0
        }
    })
}

/// Give or take away `sid`'s access to `path` and everything in it.
fn set_access(path: &Path, sid: &Sid, access: u32, grant: bool) -> Result<(), String> {
    let wpath = wide(path);
    let dacl = dacl_of(&wpath)?;
    if grant && already_granted(&dacl, sid, access) {
        return Ok(());
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: if grant { GRANT_ACCESS } else { REVOKE_ACCESS },
        grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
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
            DACL_SECURITY_INFORMATION,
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

/// Take a working folder's container off it, and delete the container:
/// for a session that's gone. A later run in the folder grants it again.
pub fn forget_folder(folder: &Path) -> Result<(), String> {
    let name = container_name(folder);
    let wname = wide(&name);
    let mut sid: PSID = null_mut();
    // SAFETY: as in `container_sid`.
    if unsafe { DeriveAppContainerSidFromAppContainerName(wname.as_ptr(), &mut sid) } != 0 {
        return Ok(());
    }
    let sid = Sid {
        ptr: sid,
        local: false,
    };
    if folder.exists() {
        set_access(folder, &sid, MODIFY, false)?;
    }
    // SAFETY: NUL-terminated name.
    unsafe { DeleteAppContainerProfile(wname.as_ptr()) };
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

/// Start `launch` in `sid`'s container, wait for it, and return its exit code.
fn run(launch: &Launch, sid: &Sid) -> Result<u32, String> {
    let caps: Vec<Sid> = match launch.net {
        Net::Isolated => Vec::new(),
        Net::All => ALL_NETWORK
            .iter()
            .map(|s| string_sid(s))
            .collect::<Result<_, _>>()?,
    };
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

/// The helper: `args` are what follows `HELPER_FLAG --python` (see
/// [`Launch::to_args`]). Grants the folders, runs Python, and exits with its
/// code; any failure says what it couldn't do, on stderr, and exits 125.
pub fn helper_main(args: Vec<OsString>) -> ! {
    use std::io::Write;
    let outcome = Launch::from_args(args).and_then(|launch| {
        let sid = container_sid(&container_name(&launch.cwd))?;
        for folder in &launch.writable {
            set_access(folder, &sid, MODIFY, true)?;
        }
        for folder in &launch.readable {
            set_access(folder, &sid, READ_EXECUTE, true)?;
        }
        run(&launch, &sid)
    });
    match outcome {
        Ok(code) => std::process::exit(code as i32),
        Err(why) => {
            let _ = writeln!(std::io::stderr(), "Python's sandbox: {why}");
            std::process::exit(125);
        }
    }
}
