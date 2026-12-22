//! The Code tab's web preview: a session's folder served over HTTP, for the
//! desktop's preview window, for a browser on `haruspex-server`, and for
//! the Playwright MCP server, which can open an `http://127.0.0.1` page but
//! not one of the app's own schemes.
//!
//! Each session gets a random token, the first segment of every URL, mapped
//! to its folder. The same token answers in two places:
//!
//! - A loopback listener, on a port the OS picks, from the first preview
//!   until the last stops: `http://127.0.0.1:<port>/<token>/mockup/index.html`.
//!   The desktop's window frames it, and Playwright opens it. The page runs
//!   in that origin, never the app's, so it can't reach IPC.
//! - The owner API's own origin, for a browser that can't reach this
//!   computer's loopback: `/preview/<token>/mockup/index.html`
//!   ([`PreviewServer::web_router`]). Every response there carries a
//!   `sandbox` CSP, so the page runs in an opaque origin of its own: it
//!   can't read the API's cookie or storage, script the web client, or make
//!   a same-origin call to `/api`.
//!
//! See `paths` for what a request may name, `http` for what a response
//! carries, `console` for what a page logged, and `drive` for how the agent
//! reads and works the page.

mod console;
mod drive;
mod http;
pub mod paths;
pub mod tool;

pub use console::{ConsoleEntry, ConsoleLog};
pub use drive::{PageAction, PageReply, ACTIONS};

use crate::fs_tools::path::strip_verbatim;
use crate::sync_util::LockExt;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// Where the owner API serves previews: `/preview/<token>/<path>`.
pub const WEB_PREFIX: &str = "/preview";

/// What the loopback listener's pages may be framed by when nobody says.
const NO_FRAMES: &str = "frame-ancestors 'none'";

/// Called with a session's key and a file the first time that file is
/// served to it: the desktop's reload watcher's way in.
type OnServed = Box<dyn Fn(&str, &Path) + Send + Sync>;

struct Mapping {
    key: String,
    /// Canonical, without `\\?\`.
    root: PathBuf,
    /// Files served so far, so the watcher hears of each once.
    served: HashSet<PathBuf>,
    /// The last time the session asked for it or a page was served from it.
    used: Instant,
    /// What its page logged, when the server keeps it.
    console: ConsoleLog,
    /// The agent's actions on its page.
    drive: Arc<drive::Channel>,
}

struct Running {
    port: u16,
    shutdown: oneshot::Sender<()>,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    /// By token.
    mappings: HashMap<String, Mapping>,
    /// Session key → token.
    tokens: HashMap<String, String>,
}

struct Shared {
    state: Mutex<State>,
    on_served: OnceLock<OnServed>,
    /// The loopback listener's `frame-ancestors` policy.
    frame_ancestors: &'static str,
    /// How long a session's address lasts unused, when nothing stops it.
    idle: OnceLock<Duration>,
    /// Set when the loopback listener's pages carry the console bridge.
    console: OnceLock<()>,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock_or_recover()
    }

    /// The folder `token` serves, if any.
    fn root_for(&self, token: &str) -> Option<PathBuf> {
        let mut st = self.lock();
        let m = st.mappings.get_mut(token)?;
        m.used = Instant::now();
        Some(m.root.clone())
    }

    /// Note that `file` went to `token`'s session, telling the watcher the
    /// first time.
    fn served(&self, token: &str, file: &Path) {
        let key = {
            let mut st = self.lock();
            let Some(m) = st.mappings.get_mut(token) else {
                return;
            };
            if !m.served.insert(file.to_path_buf()) {
                return;
            }
            m.key.clone()
        };
        if let Some(hook) = self.on_served.get() {
            hook(&key, file);
        }
    }

    /// Whether the loopback listener's pages carry the console bridge.
    fn keeps_console(&self) -> bool {
        self.console.get().is_some()
    }

    /// `token`'s action channel.
    fn channel(&self, token: &str) -> Option<Arc<drive::Channel>> {
        self.lock().mappings.get(token).map(|m| m.drive.clone())
    }

    /// Take a batch of lines `token`'s page logged.
    fn logged(&self, token: &str, body: &[u8]) -> bool {
        let mut st = self.lock();
        let Some(m) = st.mappings.get_mut(token) else {
            return false;
        };
        m.console.take(token, body);
        true
    }
}

/// What [`PreviewServer::act`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Acted {
    pub reply: PageReply,
    /// The page it went to, relative to the session's folder, when the
    /// action took the window to another page of the session's.
    pub page: Option<String>,
}

/// A page a session's address serves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Served {
    token: String,
    /// The page under the token, each segment percent-encoded.
    path: String,
}

impl Served {
    /// The page on the owner API's origin, from its root:
    /// `/preview/<token>/<path>`.
    pub fn web_path(&self) -> String {
        format!("{WEB_PREFIX}/{}/{}", self.token, self.path)
    }

    /// The page on the loopback listener on `port`.
    pub fn loopback_url(&self, port: u16) -> String {
        format!("http://127.0.0.1:{port}/{}/{}", self.token, self.path)
    }
}

/// The listener and the sessions it serves. Cloning shares them.
#[derive(Clone)]
pub struct PreviewServer(Arc<Shared>);

impl Default for PreviewServer {
    fn default() -> Self {
        Self::new(NO_FRAMES)
    }
}

impl PreviewServer {
    /// A server whose loopback pages may be framed as `frame_ancestors` says
    /// (a whole `frame-ancestors …` directive).
    pub fn new(frame_ancestors: &'static str) -> Self {
        Self(Arc::new(Shared {
            state: Mutex::default(),
            on_served: OnceLock::new(),
            frame_ancestors,
            idle: OnceLock::new(),
            console: OnceLock::new(),
        }))
    }

    /// Add the console bridge to every HTML page the loopback listener serves,
    /// and keep what each session's page logs ([`Self::console`]).
    pub fn with_console(self) -> Self {
        let _ = self.0.console.set(());
        self
    }

    /// What `key`'s page logged since it last loaded, if `key` is served.
    pub fn console(&self, key: &str) -> Option<ConsoleLog> {
        let st = self.0.lock();
        let token = st.tokens.get(key)?;
        st.mappings.get(token).map(|m| m.console.clone())
    }

    /// Have `key`'s page, in the preview window, do `action`, and say what
    /// happened. Waits up to `wait` for the page to take it and answer, and
    /// when it leaves for another page, up to `wait` again for that one to
    /// load. Needs [`Self::with_console`], whose script does the work.
    pub async fn act(
        &self,
        key: &str,
        action: &PageAction,
        wait: Duration,
    ) -> Result<Acted, String> {
        action.check()?;
        let closed = || "No preview window is open for this session: call show_preview first.";
        if !self.0.keeps_console() {
            return Err(closed().into());
        }
        let (ch, loads) = {
            let st = self.0.lock();
            let token = st.tokens.get(key).ok_or_else(closed)?;
            let m = st.mappings.get(token).ok_or_else(closed)?;
            (m.drive.clone(), m.console.loads)
        };
        let (id, rx) = ch.send(action);
        let reply = match tokio::time::timeout(wait, rx).await {
            Ok(Ok(reply)) => reply,
            _ => {
                return Err(if ch.cancel(id) {
                    "The page took the action but didn't answer. It may have gone to a page \
                     outside the session's folder."
                } else {
                    "The page in the preview window didn't take the action. It may still be \
                     loading, or its own Content-Security-Policy blocks Haruspex's script."
                }
                .into());
            }
        };
        let mut page = None;
        if reply.navigating {
            let start = Instant::now();
            while start.elapsed() < wait {
                tokio::time::sleep(Duration::from_millis(100)).await;
                match self.console(key) {
                    Some(log) if log.loads != loads => {
                        page = Some(log.page);
                        break;
                    }
                    Some(_) => {}
                    None => return Err(closed().into()),
                }
            }
            // Its first paint, and the window's reload of a page it framed.
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        Ok(Acted { reply, page })
    }

    /// Forget a session's address once it has gone `idle` unused: for a host
    /// with no window whose closing stops it.
    /// Only the first limit set takes effect.
    pub fn with_idle_limit(self, idle: Duration) -> Self {
        let _ = self.0.idle.set(idle);
        self
    }

    /// Set the hook `served` calls; only the first call takes effect.
    pub fn on_served(&self, hook: impl Fn(&str, &Path) + Send + Sync + 'static) {
        let _ = self.0.on_served.set(Box::new(hook));
    }

    /// Serve `root` for `key` (a session) on the loopback listener and
    /// return the address of `rel`.
    pub async fn serve(&self, key: &str, root: &str, rel: &str) -> Result<String, String> {
        let served = self.map(key, root, rel)?;
        let port = self.ensure_running().await?;
        Ok(served.loopback_url(port))
    }

    /// Give `key` (a session) an address for `root`, keeping the one it has,
    /// and say where `rel` is under it. `rel` is an `.html` or `.htm` file
    /// relative to `root`. Starts no listener: see [`Self::serve`] and
    /// [`Self::web_router`].
    pub fn map(&self, key: &str, root: &str, rel: &str) -> Result<Served, String> {
        let root = Path::new(root)
            .canonicalize()
            .map(|p| strip_verbatim(&p))
            .map_err(|_| format!("The session folder is missing: {root}"))?;
        if !root.is_dir() {
            return Err(format!("Not a folder: {}", root.display()));
        }
        let rel = rel.replace('\\', "/");
        // Relative to the folder only: `/etc/x.html` would otherwise be read
        // as the folder's own `etc/x.html`.
        if rel.starts_with('/') {
            return Err(paths::Refusal::Outside.message(&rel));
        }
        let segs = paths::segments(&rel).map_err(|r| r.message(&rel))?;
        let lower = rel.to_ascii_lowercase();
        if !(lower.ends_with(".html") || lower.ends_with(".htm")) {
            return Err(format!("Only .html and .htm files can be previewed: {rel}"));
        }
        paths::resolve(&root, &rel).map_err(|r| r.message(&rel))?;

        let token = {
            let mut st = self.0.lock();
            self.forget_idle(&mut st, key);
            let token = match st.tokens.get(key) {
                Some(t) => t.clone(),
                None => {
                    let t = new_token();
                    st.tokens.insert(key.to_string(), t.clone());
                    t
                }
            };
            let m = st.mappings.entry(token.clone()).or_insert_with(|| Mapping {
                key: key.to_string(),
                root: root.clone(),
                served: HashSet::new(),
                used: Instant::now(),
                console: ConsoleLog::default(),
                drive: Arc::default(),
            });
            m.used = Instant::now();
            // A session whose folder moved (a fork into a worktree reuses
            // nothing, but be safe): serve the folder it names now.
            if m.root != root {
                m.root = root.clone();
                m.served.clear();
            }
            token
        };
        let path: Vec<String> = segs
            .iter()
            .map(|s| urlencoding::encode(s).into_owned())
            .collect();
        Ok(Served {
            token,
            path: path.join("/"),
        })
    }

    /// Drop the addresses unused for longer than the idle limit, bar `keep`'s.
    fn forget_idle(&self, st: &mut State, keep: &str) {
        let Some(&idle) = self.0.idle.get() else {
            return;
        };
        let stale: Vec<String> = st
            .mappings
            .iter()
            .filter(|(_, m)| m.key != keep && m.used.elapsed() > idle)
            .map(|(t, _)| t.clone())
            .collect();
        for token in stale {
            if let Some(m) = st.mappings.remove(&token) {
                st.tokens.remove(&m.key);
            }
        }
    }

    /// Stop serving `key`; the listener stops with the last session.
    pub fn stop(&self, key: &str) {
        let mut st = self.0.lock();
        if let Some(token) = st.tokens.remove(key) {
            st.mappings.remove(&token);
        }
        if st.mappings.is_empty() {
            if let Some(running) = st.running.take() {
                let _ = running.shutdown.send(());
            }
        }
    }

    /// `GET /preview/<token>/<path>`, for the owner API to merge into its
    /// own router (see the module's doc).
    pub fn web_router(&self) -> axum::Router {
        http::web_router(self.0.clone())
    }

    /// The listener's port, starting it if it isn't running.
    async fn ensure_running(&self) -> Result<u16, String> {
        if let Some(r) = &self.0.lock().running {
            return Ok(r.port);
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Couldn't start the preview server: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Couldn't start the preview server: {e}"))?
            .port();
        let mut st = self.0.lock();
        // Another call got there while this one was binding: use its.
        if let Some(r) = &st.running {
            return Ok(r.port);
        }
        let (tx, rx) = oneshot::channel();
        let router = http::loopback_router(self.0.clone(), port);
        tokio::spawn(async move {
            let serve = axum::serve(listener, router).with_graceful_shutdown(async {
                let _ = rx.await;
            });
            if let Err(e) = serve.await {
                log::warn!("preview: server stopped: {e}");
            }
        });
        st.running = Some(Running { port, shutdown: tx });
        Ok(port)
    }

    #[cfg(test)]
    fn port(&self) -> Option<u16> {
        self.0.lock().running.as_ref().map(|r| r.port)
    }
}

fn new_token() -> String {
    crate::hash_util::random_hex(16).expect("the system's random source")
}

/// The key a server user's session is served under: two users' session ids
/// never share an address.
pub fn user_session_key(user_id: Option<&str>, session_id: &str) -> String {
    match user_id {
        Some(user) => format!("{user}/{session_id}"),
        None => session_id.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    pub(super) fn site() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("mockup")).unwrap();
        fs::write(dir.path().join("mockup/index.html"), "<h1>hi</h1>").unwrap();
        fs::write(dir.path().join("notes.md"), "# notes").unwrap();
        dir
    }

    fn root(dir: &tempfile::TempDir) -> String {
        dir.path().to_string_lossy().into_owned()
    }

    #[tokio::test]
    async fn serve_checks_the_path_and_returns_its_address() {
        let dir = site();
        let server = PreviewServer::default();
        let url = server
            .serve("s1", &root(&dir), "mockup/index.html")
            .await
            .unwrap();
        assert!(url.starts_with("http://127.0.0.1:"), "{url}");
        assert!(url.ends_with("/mockup/index.html"), "{url}");
        let body = reqwest::get(&url).await.unwrap().text().await.unwrap();
        assert_eq!(body, "<h1>hi</h1>");

        let err = |e: Result<String, String>| e.unwrap_err();
        assert!(err(server.serve("s1", &root(&dir), "../x.html").await).starts_with("Not inside"));
        assert!(
            err(server.serve("s1", &root(&dir), "/mockup/index.html").await)
                .starts_with("Not inside")
        );
        assert!(err(server.serve("s1", &root(&dir), "notes.md").await).starts_with("Only .html"));
        assert!(err(server.serve("s1", &root(&dir), "gone.html").await).starts_with("Not found"));
        assert!(err(server.serve("s1", "/no/such/folder", "a.html").await).contains("missing"));
        server.stop("s1");
    }

    #[tokio::test]
    async fn a_path_with_spaces_is_encoded() {
        let dir = site();
        fs::write(dir.path().join("my page.html"), "x").unwrap();
        let server = PreviewServer::default();
        let url = server
            .serve("s", &root(&dir), "my page.html")
            .await
            .unwrap();
        assert!(url.ends_with("/my%20page.html"), "{url}");
        assert_eq!(reqwest::get(&url).await.unwrap().status(), 200);
        server.stop("s");
    }

    #[tokio::test]
    async fn one_port_a_token_each_and_it_stops_with_the_last() {
        let a = site();
        let b = site();
        let server = PreviewServer::default();
        let ua = server
            .serve("a", &root(&a), "mockup/index.html")
            .await
            .unwrap();
        let ub = server
            .serve("b", &root(&b), "mockup/index.html")
            .await
            .unwrap();
        let port = server.port().unwrap();
        assert!(ua.contains(&format!(":{port}/")) && ub.contains(&format!(":{port}/")));
        assert_ne!(ua, ub);
        // The same session keeps its address.
        assert_eq!(
            server
                .serve("a", &root(&a), "mockup/index.html")
                .await
                .unwrap(),
            ua
        );

        server.stop("a");
        assert_eq!(reqwest::get(&ua).await.unwrap().status(), 404);
        assert_eq!(reqwest::get(&ub).await.unwrap().status(), 200);

        server.stop("b");
        assert!(server.port().is_none());
        // Graceful shutdown takes a moment to close the socket.
        for _ in 0..50 {
            if tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err()
            {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the listener on {port} is still up");
    }

    #[tokio::test]
    async fn the_hook_hears_of_each_file_once() {
        let dir = site();
        let server = PreviewServer::default();
        let seen = Arc::new(Mutex::new(Vec::<(String, PathBuf)>::new()));
        let sink = seen.clone();
        server.on_served(move |s, p| sink.lock().unwrap().push((s.to_string(), p.to_path_buf())));
        let url = server
            .serve("s", &root(&dir), "mockup/index.html")
            .await
            .unwrap();
        reqwest::get(&url).await.unwrap();
        reqwest::get(&url).await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "s");
        assert!(seen[0].1.ends_with("mockup/index.html"));
        server.stop("s");
    }

    #[test]
    fn mapping_starts_no_listener_and_names_the_web_path() {
        let dir = site();
        let server = PreviewServer::default();
        let served = server.map("s", &root(&dir), "mockup/index.html").unwrap();
        assert!(server.port().is_none());
        let path = served.web_path();
        assert!(path.starts_with("/preview/"), "{path}");
        assert!(path.ends_with("/mockup/index.html"), "{path}");
        // The token is the loopback address's too.
        assert_eq!(
            served.loopback_url(1),
            format!("http://127.0.0.1:1{}", &path["/preview".len()..])
        );
    }

    #[test]
    fn an_idle_address_is_forgotten_when_another_session_asks() {
        let dir = site();
        let server = PreviewServer::default().with_idle_limit(Duration::from_millis(20));
        let old = server.map("old", &root(&dir), "mockup/index.html").unwrap();
        std::thread::sleep(Duration::from_millis(40));
        // Its own session asking again keeps it.
        assert_eq!(
            server.map("old", &root(&dir), "mockup/index.html").unwrap(),
            old
        );
        std::thread::sleep(Duration::from_millis(40));
        server.map("new", &root(&dir), "mockup/index.html").unwrap();
        assert!(server.0.root_for(&old.token).is_none());
        assert_ne!(
            server.map("old", &root(&dir), "mockup/index.html").unwrap(),
            old
        );
    }

    #[test]
    fn users_sessions_have_keys_of_their_own() {
        assert_eq!(user_session_key(None, "s"), "s");
        assert_eq!(user_session_key(Some("u1"), "s"), "u1/s");
        assert_ne!(
            user_session_key(Some("u1"), "s"),
            user_session_key(Some("u2"), "s")
        );
    }
}
