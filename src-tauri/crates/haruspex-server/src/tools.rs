//! The host tools turns call on (`haruspex_services::host_tools::bridge`),
//! built from the server's own hosts: generation and video tools on its
//! sidecars and servers, the office writers and `check_3d` on the helper
//! scripts of the web client it serves.

use std::path::PathBuf;
use std::sync::Arc;

use haruspex_services::host_tools::bridge::HostTools;
use haruspex_services::host_tools::check3d::server::HelperAssets;
use haruspex_services::host_tools::check3d::HeadlessCheck3d;
use haruspex_services::host_tools::office::{OfficeHost, SCRIPT};
use haruspex_services::owner::host_rpc::HostRpcEnv;

use crate::host::{Folders, ServerHost};

/// A helper script: from the repository's `static/helpers/` in a dev build,
/// which `npm run dev` rebuilds; otherwise from the built web client's
/// `helpers/`.
fn helper_path(folders: &Folders, name: &str) -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../static/helpers")
            .join(name);
        if dev.is_file() {
            return Some(dev);
        }
    }
    let built = folders.web.as_ref()?.join("helpers").join(name);
    built.is_file().then_some(built)
}

/// `check_3d`'s helper scripts, read as [`helper_path`] finds them.
struct WebHelpers(Folders);

impl HelperAssets for WebHelpers {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(helper_path(&self.0, name)?).ok()
    }
}

/// The office writers' host: the cache folder, and the builder run where it
/// lies.
fn office_host(folders: &Folders) -> OfficeHost {
    let script = folders.clone();
    OfficeHost {
        cache_dir: Ok(folders.cache.clone()),
        script: Arc::new(move || helper_path(&script, SCRIPT)),
    }
}

/// Hand core the host tools, and the models job's judge on `check_3d`'s
/// browser.
pub fn wire(host: &ServerHost) {
    let s = &host.0;
    let tools = Arc::new(
        HostTools::new(
            Arc::downgrade(&s.core),
            s.terminals.clone(),
            s.code_bg.clone(),
            s.tasks.clone(),
        )
        .with_media(host.media_host(), s.db.clone())
        .with_office(office_host(&s.folders))
        .with_check3d(HeadlessCheck3d::new(
            Arc::new(WebHelpers(s.folders.clone())),
            s.db.clone(),
        )),
    );
    tools.warm_up();
    if let Some(judges) = tools.model_judges() {
        s.core.set_model_judges(judges);
    }
    s.core.tools.set_host_bridge(tools);
}
