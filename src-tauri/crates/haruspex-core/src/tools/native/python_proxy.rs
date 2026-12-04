//! Policy-enforcing HTTP/HTTPS CONNECT proxy for sandboxed `uv` Python runs.
//!
//! Enforces `sandboxNetAccess` (`none` / `internet` / `lan` / `all`) on the
//! host side after DNS resolution (preventing DNS-rebinding and raw-socket
//! bypasses when paired with a Linux `CLONE_NEWNET` namespace and a Unix
//! domain socket bridge).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// Network access policy matching `Settings → Chat → Network access` (`sandboxNetAccess`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PythonNetMode {
    /// No outbound network access at all.
    None,
    /// Public internet only: blocks loopback, link-local, and RFC1918/ULA LAN addresses.
    Internet,
    /// Public internet + local network: blocks loopback and link-local metadata addresses.
    Lan,
    /// Unrestricted network (including localhost), while filesystem/credential sandbox stays on.
    All,
}

impl PythonNetMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "disabled" => Self::None,
            "internet" | "public" => Self::Internet,
            "lan" => Self::Lan,
            "all" => Self::All,
            _ => Self::Internet,
        }
    }
}

fn is_ipv4_private_or_lan(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_unspecified()
        || ip.is_documentation()
        // CGNAT 100.64.0.0/10
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
        // Reserved 240.0.0.0/4 & 0.0.0.0/8
        || o[0] == 0
        || o[0] >= 240
}

fn is_ipv6_private_or_lan(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_ipv4_private_or_lan(v4);
    }
    let segs = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        // Unique Local Addresses fc00::/7
        || (segs[0] & 0xfe00) == 0xfc00
        // Link-local fe80::/10
        || (segs[0] & 0xffc0) == 0xfe80
}

fn is_loopback_or_metadata(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_unspecified()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return v4.is_loopback()
                    || v4.is_unspecified()
                    || v4.is_link_local()
                    || v4.is_broadcast()
                    || v4.is_multicast();
            }
            let segs = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xffc0) == 0xfe80
        }
    }
}

/// True if connecting to `ip` is permitted under `mode`.
pub fn is_ip_allowed(ip: IpAddr, mode: PythonNetMode) -> bool {
    match mode {
        PythonNetMode::None => false,
        PythonNetMode::All => true,
        PythonNetMode::Lan => !is_loopback_or_metadata(ip),
        PythonNetMode::Internet => match ip {
            IpAddr::V4(v4) => !is_ipv4_private_or_lan(v4),
            IpAddr::V6(v6) => !is_ipv6_private_or_lan(v6),
        },
    }
}

/// Resolve `host:port` and connect to the first IP address permitted by `mode`,
/// rejecting if any resolved IP violates the policy (blocks DNS-rebinding mixes).
async fn connect_checked(host: &str, port: u16, mode: PythonNetMode) -> Result<TcpStream, String> {
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    if clean_host.is_empty() || port == 0 {
        return Err("Invalid target host or port".into());
    }
    if matches!(
        clean_host.to_ascii_lowercase().as_str(),
        "localhost" | "localhost.localdomain"
    ) && !matches!(mode, PythonNetMode::All)
    {
        return Err(format!(
            "Connection to '{clean_host}' is blocked by Python sandbox network policy"
        ));
    }

    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((clean_host, port))
        .await
        .map_err(|e| format!("DNS resolution failed for {clean_host}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("No addresses resolved for {clean_host}"));
    }
    for addr in &addrs {
        if !is_ip_allowed(addr.ip(), mode) {
            return Err(format!(
                "Connection to {} ({}) is blocked by Python sandbox network policy",
                clean_host,
                addr.ip()
            ));
        }
    }
    let mut last_err = String::from("connection failed");
    for addr in addrs {
        match TcpStream::connect(addr).await {
            Ok(stream) => return Ok(stream),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!(
        "Failed to connect to {clean_host}:{port}: {last_err}"
    ))
}

fn parse_host_port(authority: &str, default_port: u16) -> Option<(String, u16)> {
    let trimmed = authority.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        let after = &rest[end + 1..];
        let port = if let Some(p) = after.strip_prefix(':') {
            p.parse::<u16>().ok()?
        } else {
            default_port
        };
        return Some((host.to_string(), port));
    }
    if let Some((h, p)) = trimmed.rsplit_once(':') {
        if let Ok(port) = p.parse::<u16>() {
            return Some((h.to_string(), port));
        }
    }
    Some((trimmed.to_string(), default_port))
}

/// The user name in a TCP proxy's credential. The password is the per-run key.
const PROXY_USER: &str = "haruspex";

/// The `Proxy-Authorization` value a client holding `key` sends.
fn proxy_authorization(key: &str) -> String {
    use base64::Engine as _;
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{PROXY_USER}:{key}"))
    )
}

/// Whether `headers` carry `expected` as their `Proxy-Authorization`.
fn is_authorized(headers: &[String], expected: &str) -> bool {
    headers.iter().any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("proxy-authorization") && value.trim() == expected
        })
    })
}

/// Serve one proxy connection. `required_auth` is the `Proxy-Authorization`
/// value the client must send, for a proxy other programs could reach.
async fn handle_proxy_stream<S>(
    stream: S,
    mode: PythonNetMode,
    required_auth: Option<std::sync::Arc<str>>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    match reader.read_line(&mut request_line).await {
        Ok(0) | Err(_) => return,
        Ok(_) => {}
    }

    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 3 {
        let _ = reader
            .get_mut()
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await;
        return;
    }
    let method = parts[0];
    let target = parts[1];
    let version = parts[2];

    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                if line == "\r\n" || line == "\n" {
                    break;
                }
                if headers.len() < 128 {
                    headers.push(line);
                }
            }
        }
    }

    if let Some(expected) = &required_auth {
        if !is_authorized(&headers, expected) {
            let _ = reader
                .get_mut()
                .write_all(
                    b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"haruspex\"\r\nContent-Length: 0\r\n\r\n",
                )
                .await;
            return;
        }
    }

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = parse_host_port(target, 443) else {
            let _ = reader
                .get_mut()
                .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
                .await;
            return;
        };
        let mut upstream = match connect_checked(&host, port, mode).await {
            Ok(s) => s,
            Err(msg) => {
                let resp = format!(
                    "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{}",
                    msg.len(),
                    msg
                );
                let _ = reader.get_mut().write_all(resp.as_bytes()).await;
                return;
            }
        };
        if reader
            .get_mut()
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .is_err()
        {
            return;
        }
        let mut client = reader.into_inner();
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        return;
    }

    // Plain HTTP forward proxy (`GET http://host[:port]/path HTTP/1.1`).
    let Some(rest) = target.strip_prefix("http://") else {
        let _ = reader
            .get_mut()
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await;
        return;
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let Some((host, port)) = parse_host_port(authority, 80) else {
        let _ = reader
            .get_mut()
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await;
        return;
    };

    let mut upstream = match connect_checked(&host, port, mode).await {
        Ok(s) => s,
        Err(msg) => {
            let resp = format!(
                "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{}",
                msg.len(),
                msg
            );
            let _ = reader.get_mut().write_all(resp.as_bytes()).await;
            return;
        }
    };

    let mut forward = format!("{method} {path} {version}\r\n");
    let mut has_host = false;
    for h in &headers {
        let lower = h.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:") || lower.starts_with("proxy-authorization:") {
            continue;
        }
        if lower.starts_with("host:") {
            has_host = true;
        }
        forward.push_str(h);
    }
    if !has_host {
        forward.push_str(&format!("Host: {authority}\r\n"));
    }
    forward.push_str("Connection: close\r\n\r\n");

    if upstream.write_all(forward.as_bytes()).await.is_err() {
        return;
    }

    // Forward any already-buffered request body bytes, then stream bidirectionally.
    let buffered = reader.buffer().to_vec();
    let mut client = reader.into_inner();
    if !buffered.is_empty() && upstream.write_all(&buffered).await.is_err() {
        return;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

/// A socket's address holds 107 bytes, and a scratch folder's path alone can
/// be longer (`~/.cache/<app>/python/python-scratch/<session id>/`). On Linux,
/// name the socket through a handle on its folder, which is short whatever the
/// folder is. The handle must stay open until the address has been used.
#[cfg(unix)]
fn short_socket_path(socket_path: &Path) -> std::io::Result<(PathBuf, Option<std::fs::File>)> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        if let (Some(folder), Some(name)) = (socket_path.parent(), socket_path.file_name()) {
            let folder = std::fs::File::open(folder)?;
            let through = PathBuf::from(format!("/proc/self/fd/{}", folder.as_raw_fd())).join(name);
            return Ok((through, Some(folder)));
        }
    }
    Ok((socket_path.to_path_buf(), None))
}

/// The security a proxy pipe is created with (Windows): its owner, SYSTEM
/// and administrators, and read and write for every AppContainer, at low
/// integrity so a container's process may write to it.
#[cfg(windows)]
mod pipe_security {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    const SDDL: &str = "D:P(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AC)S:(ML;;NW;;;LW)";

    pub struct PipeSecurity {
        descriptor: PSECURITY_DESCRIPTOR,
        attributes: Box<SECURITY_ATTRIBUTES>,
    }

    // SAFETY: the descriptor is only read, by the pipe calls, after it is made.
    unsafe impl Send for PipeSecurity {}

    impl PipeSecurity {
        pub fn new() -> Result<Self, String> {
            let wide: Vec<u16> = SDDL.encode_utf16().chain(Some(0)).collect();
            let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            // SAFETY: `wide` is a NUL-terminated string; the out pointer is ours.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(format!(
                    "Failed to describe the Python proxy pipe's access: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let attributes = Box::new(SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            });
            Ok(Self {
                descriptor,
                attributes,
            })
        }

        pub fn as_ptr(&self) -> *mut std::ffi::c_void {
            (&*self.attributes as *const SECURITY_ATTRIBUTES)
                .cast_mut()
                .cast()
        }
    }

    impl Drop for PipeSecurity {
        fn drop(&mut self) {
            // SAFETY: made by ConvertStringSecurityDescriptorToSecurityDescriptorW.
            unsafe { LocalFree(self.descriptor) };
        }
    }
}

/// Active per-run proxy endpoint (either a Unix domain socket bridged into a
/// Linux `CLONE_NEWNET` sandbox, or a host loopback TCP listener).
pub enum ProxyEndpoint {
    #[cfg(unix)]
    UnixSocket(PathBuf),
    /// A named pipe, for Python in a Windows AppContainer, which can't reach
    /// another program on loopback but can open a pipe that admits it.
    #[cfg(windows)]
    Pipe(String),
    Tcp(SocketAddr),
}

pub struct PythonNetProxy {
    pub endpoint: ProxyEndpoint,
    /// The key a client of a TCP proxy must present. A socket in the run's
    /// own scratch folder needs none: only that run can open it.
    key: Option<String>,
    task: JoinHandle<()>,
    cleanup_path: Option<PathBuf>,
}

impl PythonNetProxy {
    /// Start a Unix-domain-socket proxy inside `socket_path` (Unix only).
    /// Reachable across a Linux `CLONE_NEWNET` boundary via the shared scratch mount.
    #[cfg(unix)]
    pub fn start_unix(socket_path: &Path, mode: PythonNetMode) -> Result<Self, String> {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::remove_file(socket_path);
        let (bind_at, _folder) = short_socket_path(socket_path)
            .map_err(|e| format!("Failed to open the Python proxy socket's folder: {e}"))?;
        let listener = tokio::net::UnixListener::bind(&bind_at)
            .map_err(|e| format!("Failed to bind Python proxy socket: {e}"))?;
        let _ = std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600));
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(handle_proxy_stream(stream, mode, None));
            }
        });
        Ok(Self {
            endpoint: ProxyEndpoint::UnixSocket(socket_path.to_path_buf()),
            key: None,
            task,
            cleanup_path: Some(socket_path.to_path_buf()),
        })
    }

    /// Start a loopback TCP proxy on `127.0.0.1:0` (Windows / non-netns fallback).
    ///
    /// Any program on the computer can connect to a loopback port, so the
    /// proxy answers only a client that presents this run's key, which the
    /// run is given in its proxy URL ([`Self::tcp_url`]).
    pub async fn start_tcp(mode: PythonNetMode) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Failed to bind Python proxy TCP listener: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("Failed to read Python proxy TCP address: {e}"))?;
        let key = uuid::Uuid::new_v4().simple().to_string();
        let required: std::sync::Arc<str> = proxy_authorization(&key).into();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(handle_proxy_stream(stream, mode, Some(required.clone())));
            }
        });
        Ok(Self {
            endpoint: ProxyEndpoint::Tcp(addr),
            key: Some(key),
            task,
            cleanup_path: None,
        })
    }

    /// Start a proxy on a named pipe that any AppContainer may open (Windows).
    ///
    /// A container's SID isn't known here, and any AppContainer on the
    /// computer could find the pipe by name, so, like the TCP proxy, it answers
    /// only a client that presents this run's key ([`Self::key`]).
    #[cfg(windows)]
    pub fn start_pipe(mode: PythonNetMode) -> Result<Self, String> {
        use tokio::net::windows::named_pipe::ServerOptions;
        let name = format!(
            r"\\.\pipe\haruspex-python-{}",
            uuid::Uuid::new_v4().simple()
        );
        let security = pipe_security::PipeSecurity::new()?;
        let create = |first: bool| {
            let mut options = ServerOptions::new();
            options
                .first_pipe_instance(first)
                .reject_remote_clients(true);
            // SAFETY: `security` outlives every instance: the task owns it.
            unsafe { options.create_with_security_attributes_raw(&name, security.as_ptr()) }
        };
        let mut server =
            create(true).map_err(|e| format!("Failed to create the Python proxy pipe: {e}"))?;
        let key = uuid::Uuid::new_v4().simple().to_string();
        let required: std::sync::Arc<str> = proxy_authorization(&key).into();
        let pipe = name.clone();
        let task = tokio::spawn(async move {
            let security = security;
            let name = pipe;
            loop {
                if server.connect().await.is_err() {
                    break;
                }
                let next = {
                    let mut options = ServerOptions::new();
                    options.reject_remote_clients(true);
                    // SAFETY: as above.
                    unsafe { options.create_with_security_attributes_raw(&name, security.as_ptr()) }
                };
                let Ok(next) = next else { break };
                let stream = std::mem::replace(&mut server, next);
                tokio::spawn(handle_proxy_stream(stream, mode, Some(required.clone())));
            }
        });
        Ok(Self {
            endpoint: ProxyEndpoint::Pipe(name),
            key: Some(key),
            task,
            cleanup_path: None,
        })
    }

    /// The key a client must present, for a proxy other programs can reach.
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// The proxy URL to hand a run, with its key, when this is a TCP proxy.
    pub fn tcp_url(&self) -> Option<String> {
        match (&self.endpoint, &self.key) {
            (ProxyEndpoint::Tcp(addr), Some(key)) => {
                Some(format!("http://{PROXY_USER}:{key}@{addr}"))
            }
            _ => None,
        }
    }
}

impl Drop for PythonNetProxy {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(p) = &self.cleanup_path {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Read up to `limit` bytes from `reader`, draining any excess so the child
/// process never blocks on a full pipe and Haruspex never OOMs on huge output.
pub async fn read_bounded_stream<R: AsyncRead + Unpin>(
    mut reader: R,
    limit: usize,
) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if out.len() < limit {
                    let take = (limit - out.len()).min(n);
                    out.extend_from_slice(&buf[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
        }
    }
    (out, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_mode_policy_blocks_loopback_and_lan_appropriately() {
        let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let lan = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));
        let metadata = IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254));
        let public = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));

        assert!(!is_ip_allowed(loopback, PythonNetMode::None));
        assert!(!is_ip_allowed(public, PythonNetMode::None));

        assert!(!is_ip_allowed(loopback, PythonNetMode::Internet));
        assert!(!is_ip_allowed(lan, PythonNetMode::Internet));
        assert!(!is_ip_allowed(metadata, PythonNetMode::Internet));
        assert!(is_ip_allowed(public, PythonNetMode::Internet));

        assert!(!is_ip_allowed(loopback, PythonNetMode::Lan));
        assert!(!is_ip_allowed(metadata, PythonNetMode::Lan));
        assert!(is_ip_allowed(lan, PythonNetMode::Lan));
        assert!(is_ip_allowed(public, PythonNetMode::Lan));

        assert!(is_ip_allowed(loopback, PythonNetMode::All));
    }

    #[tokio::test]
    async fn proxy_rejects_loopback_under_internet_and_lan_modes() {
        let proxy = PythonNetProxy::start_tcp(PythonNetMode::Lan).await.unwrap();
        let ProxyEndpoint::Tcp(addr) = proxy.endpoint else {
            panic!("expected TCP endpoint");
        };
        let request = |authorization: String| async move {
            let mut client = TcpStream::connect(addr).await.unwrap();
            client
                .write_all(
                    format!(
                        "CONNECT 127.0.0.1:8788 HTTP/1.1\r\nHost: 127.0.0.1:8788\r\n{authorization}\r\n"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            let mut resp = Vec::new();
            client.read_to_end(&mut resp).await.unwrap();
            String::from_utf8_lossy(&resp).into_owned()
        };
        let key = proxy.key.clone().unwrap();
        let with_key = request(format!(
            "Proxy-Authorization: {}\r\n",
            proxy_authorization(&key)
        ))
        .await;
        assert!(
            with_key.starts_with("HTTP/1.1 403 Forbidden"),
            "expected 403 Forbidden, got: {with_key}"
        );

        // Another program on the computer, which has no key or guesses one.
        for stranger in [
            String::new(),
            format!("Proxy-Authorization: {}\r\n", proxy_authorization("guess")),
        ] {
            let refused = request(stranger).await;
            assert!(
                refused.starts_with("HTTP/1.1 407 Proxy Authentication Required"),
                "expected 407, got: {refused}"
            );
        }
        // The URL a run is given carries the key.
        assert_eq!(
            proxy.tcp_url().unwrap(),
            format!("http://haruspex:{key}@{addr}")
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_socket_binds_in_a_folder_whose_path_is_longer_than_an_address() {
        let dir = tempfile::tempdir().unwrap();
        // Longer than the 107 bytes a socket address holds.
        let deep = dir.path().join("s".repeat(60)).join("t".repeat(60));
        std::fs::create_dir_all(&deep).unwrap();
        let socket = deep.join(".haruspex_net_0123456789abcdef.sock");
        assert!(socket.as_os_str().len() > 107);

        let proxy = PythonNetProxy::start_unix(&socket, PythonNetMode::Internet).unwrap();
        assert!(socket.exists());
        drop(proxy);
        assert!(!socket.exists(), "the socket is removed with the proxy");
    }

    #[tokio::test]
    async fn read_bounded_stream_caps_output_without_oom() {
        let big = vec![b'x'; 500_000];
        let (out, trunc) = read_bounded_stream(&big[..], 1024).await;
        assert_eq!(out.len(), 1024);
        assert!(trunc);
    }
}
