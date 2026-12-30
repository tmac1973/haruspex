//! Commands the host answers for `/api/v1/rpc/{cmd}` that core doesn't own:
//! the desktop's saved voices, notebook backups and diagnostics, which still
//! live in the Tauri crate. The host names which commands it takes and
//! whether each one reads or changes something; core checks the caller's
//! role before it passes the call on.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use serde_json::Value;

/// What a host command needs of the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostRpcAccess {
    /// Reads only: an owner session with read scope.
    Read,
    /// Changes something: an owner session with Drive scope.
    Drive,
    /// Administers the computer: the devices, Remote control itself. Only an
    /// administrator's device ([`crate::http_api::Role::is_admin`]).
    Admin,
}

/// Who is calling a host command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostRpcCaller {
    /// The server user, for a command that works on their data. None on the
    /// desktop and on a server with no users.
    pub user_id: Option<String>,
    /// Whether the caller's device is an administrator's
    /// ([`crate::http_api::Role::is_admin`]): for a command that is open to
    /// every user but changes something of the instance's for an admin, such
    /// as `secret_set` with a key that isn't a user's own.
    pub admin: bool,
    /// The folder the call names ([`HostRpc::folder_arg`]), canonical and one
    /// the caller may work in. A command that needs one uses this and never
    /// the argument, so an unchecked folder is refused.
    pub folder: Option<PathBuf>,
}

pub type HostRpcFuture = Pin<Box<dyn Future<Output = Result<Value, String>> + Send>>;

/// Which arguments of a host command name a folder on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderArg {
    /// This one names the folder the command works in.
    At(&'static str),
    /// `parent` names the folder a new one called `name` is made in. With no
    /// `name` in the call it is [`FolderArg::At`] `parent`.
    NewIn {
        parent: &'static str,
        name: &'static str,
    },
}

/// The host's own RPC commands.
pub trait HostRpc: Send + Sync {
    /// `None` when the host has no command `cmd`.
    fn access(&self, cmd: &str) -> Option<HostRpcAccess>;

    /// The argument of `cmd` that names a folder on this computer, when it
    /// has one. Core lets through only a folder the caller may work in
    /// (`HaruspexCore::folder_for`, `parent_for`), as [`HostRpcCaller::folder`]. Without a
    /// default, so a host that wraps another can't forget to pass it on.
    fn folder_arg(&self, cmd: &str) -> Option<FolderArg>;

    /// Run `cmd`, which [`HostRpc::access`] named, with its JSON arguments,
    /// for `caller`.
    fn call(&self, cmd: &str, args: Value, caller: HostRpcCaller) -> HostRpcFuture;
}

/// The default when the host answers no commands of its own.
pub struct NoHostRpc;

impl HostRpc for NoHostRpc {
    fn access(&self, _: &str) -> Option<HostRpcAccess> {
        None
    }

    fn folder_arg(&self, _: &str) -> Option<FolderArg> {
        None
    }

    fn call(&self, cmd: &str, _: Value, _: HostRpcCaller) -> HostRpcFuture {
        let msg = format!("Unknown RPC command: {cmd}");
        Box::pin(async move { Err(msg) })
    }
}
