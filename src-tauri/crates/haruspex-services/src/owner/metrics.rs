//! `/api/v1/metrics`: numbers about the running server in Prometheus' text
//! format, for a scraper.
//!
//! A scraper can't sign in, so the endpoint has a token of its own
//! (`haruspex-server --metrics-token-file`), sent as `Authorization: Bearer`.
//! With no token set the route isn't there at all. It is not one of the
//! owner's devices: the token reads these numbers and nothing else, and no
//! device token or signed-in browser reads them. Nothing here names a user
//! or carries what they wrote; the labels are fixed words.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::extract::State;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use crate::server_util::BoxFuture;

pub const PATH: &str = "/api/v1/metrics";

/// Prometheus' text exposition format, version 0.0.4.
const CONTENT_TYPE_TEXT: &str = "text/plain; version=0.0.4; charset=utf-8";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gauge,
    Counter,
}

/// One number, with fixed labels.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub name: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    pub labels: Vec<(&'static str, String)>,
    pub value: f64,
}

impl Sample {
    pub fn gauge(name: &'static str, help: &'static str, value: f64) -> Self {
        Sample {
            name,
            help,
            kind: Kind::Gauge,
            labels: Vec::new(),
            value,
        }
    }

    pub fn counter(name: &'static str, help: &'static str, value: f64) -> Self {
        Sample {
            kind: Kind::Counter,
            ..Self::gauge(name, help, value)
        }
    }

    pub fn label(mut self, key: &'static str, value: impl Into<String>) -> Self {
        self.labels.push((key, value.into()));
        self
    }
}

/// What the host reports at each scrape: turns, jobs, the inference queue and
/// so on. The server's is `haruspex-server`'s `metrics.rs`.
pub trait Source: Send + Sync + 'static {
    fn samples(&self) -> BoxFuture<Vec<Sample>>;
}

/// The HTTP numbers, counted by every request the owner server answers. They
/// last across a restart of the listener: [`Metrics`] is the server's, not
/// one listener's.
#[derive(Default)]
struct Http {
    /// By status class, 1xx to 5xx.
    by_class: [AtomicU64; 5],
    /// Answers of 401 and 403: a missing or wrong token, cookie or password,
    /// or a role that may not do it.
    auth_failures: AtomicU64,
}

impl Http {
    fn count(&self, status: StatusCode) {
        let class = usize::from(status.as_u16() / 100).clamp(1, 5) - 1;
        self.by_class[class].fetch_add(1, Ordering::Relaxed);
        if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            self.auth_failures.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn samples(&self) -> Vec<Sample> {
        let mut out: Vec<Sample> = ["1xx", "2xx", "3xx", "4xx", "5xx"]
            .iter()
            .zip(&self.by_class)
            .map(|(class, n)| {
                Sample::counter(
                    "haruspex_http_requests_total",
                    "HTTP requests answered, by status class.",
                    n.load(Ordering::Relaxed) as f64,
                )
                .label("code", *class)
            })
            .collect();
        out.push(Sample::counter(
            "haruspex_http_auth_failures_total",
            "Requests refused with 401 or 403.",
            self.auth_failures.load(Ordering::Relaxed) as f64,
        ));
        out
    }
}

/// The metrics endpoint: its token, its numbers and the HTTP counters.
pub struct Metrics {
    /// SHA-256 of the token, so a comparison takes the same time however
    /// much of a guess is right.
    token: [u8; 32],
    source: Arc<dyn Source>,
    http: Http,
}

fn digest(token: &str) -> [u8; 32] {
    let d = ring::digest::digest(&ring::digest::SHA256, token.as_bytes());
    let mut out = [0; 32];
    out.copy_from_slice(d.as_ref());
    out
}

impl Metrics {
    /// Refuses a token shorter than 16 characters: it is all that guards
    /// the endpoint, and the sign-in throttle doesn't cover it.
    pub fn new(token: &str, source: Arc<dyn Source>) -> Result<Self, String> {
        let token = token.trim();
        if token.chars().count() < 16 {
            return Err("the metrics token must be at least 16 characters".into());
        }
        Ok(Metrics {
            token: digest(token),
            source,
            http: Http::default(),
        })
    }

    /// Read the token from `path`: its first line, trimmed.
    pub fn from_token_file(
        path: &std::path::Path,
        source: Arc<dyn Source>,
    ) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("Can't read the metrics token {}: {e}", path.display()))?;
        Self::new(text.lines().next().unwrap_or(""), source)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    fn allows(&self, headers: &HeaderMap) -> bool {
        headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|t| digest(t.trim()) == self.token)
    }

    /// Everything, as Prometheus' text format.
    pub async fn render(&self) -> String {
        let mut samples = vec![Sample::gauge(
            "haruspex_build_info",
            "Which Haruspex this is; always 1.",
            1.0,
        )
        .label("version", env!("CARGO_PKG_VERSION"))];
        samples.extend(self.source.samples().await);
        samples.extend(self.http.samples());
        render(&samples)
    }
}

/// Samples as text, `# HELP` and `# TYPE` once for each name, in the order
/// the names first come.
fn render(samples: &[Sample]) -> String {
    let mut names: Vec<&'static str> = Vec::new();
    for s in samples {
        if !names.contains(&s.name) {
            names.push(s.name);
        }
    }
    let mut out = String::new();
    for name in names {
        let mut first = true;
        for s in samples.iter().filter(|s| s.name == name) {
            if first {
                let kind = match s.kind {
                    Kind::Gauge => "gauge",
                    Kind::Counter => "counter",
                };
                let _ = writeln!(out, "# HELP {name} {}", s.help);
                let _ = writeln!(out, "# TYPE {name} {kind}");
                first = false;
            }
            out.push_str(name);
            if !s.labels.is_empty() {
                out.push('{');
                for (i, (k, v)) in s.labels.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    let _ = write!(out, "{k}=\"{}\"", escape(v));
                }
                out.push('}');
            }
            let _ = writeln!(out, " {}", s.value);
        }
    }
    out
}

fn escape(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

async fn scrape(State(m): State<Arc<Metrics>>, headers: HeaderMap) -> Response {
    if !m.allows(&headers) {
        return (
            StatusCode::UNAUTHORIZED,
            [("www-authenticate", "Bearer")],
            "a metrics token is needed\n",
        )
            .into_response();
    }
    (
        [
            (CONTENT_TYPE, CONTENT_TYPE_TEXT),
            (CACHE_CONTROL, "no-store"),
        ],
        m.render().await,
    )
        .into_response()
}

async fn count(
    State(m): State<Arc<Metrics>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let response = next.run(req).await;
    m.http.count(response.status());
    response
}

/// Add `/api/v1/metrics` to `router`, and count every request it answers.
/// The route stands outside every other route's sign-in: its token is its
/// own.
pub fn mount(router: Router, metrics: Arc<Metrics>) -> Router {
    router
        .route(PATH, get(scrape).with_state(metrics.clone()))
        .layer(axum::middleware::from_fn_with_state(metrics, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Source for Fixed {
        fn samples(&self) -> BoxFuture<Vec<Sample>> {
            Box::pin(async {
                vec![
                    Sample::gauge("haruspex_turns_running", "Turns running.", 2.0)
                        .label("kind", "chat"),
                    Sample::gauge("haruspex_turns_running", "Turns running.", 0.0)
                        .label("kind", "code"),
                ]
            })
        }
    }

    const TOKEN: &str = "0123456789abcdef-scrape";

    #[test]
    fn samples_are_written_as_prometheus_text() {
        let text = render(&[
            Sample::gauge("a", "The a.", 1.5).label("k", "say \"hi\"\n"),
            Sample::counter("b", "The b.", 3.0),
            Sample::gauge("a", "The a.", 2.0).label("k", "two"),
        ]);
        assert_eq!(
            text,
            "# HELP a The a.\n# TYPE a gauge\na{k=\"say \\\"hi\\\"\\n\"} 1.5\na{k=\"two\"} 2\n\
             # HELP b The b.\n# TYPE b counter\nb 3\n"
        );
    }

    #[test]
    fn a_short_token_is_refused() {
        assert!(Metrics::new("short", Arc::new(Fixed)).is_err());
        assert!(Metrics::new(TOKEN, Arc::new(Fixed)).is_ok());
    }

    #[test]
    fn the_token_comes_from_the_first_line_of_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        std::fs::write(&path, format!("  {TOKEN}  \nsecond line\n")).unwrap();
        let m = Metrics::from_token_file(&path, Arc::new(Fixed)).unwrap();
        let mut h = HeaderMap::new();
        h.insert(AUTHORIZATION, format!("Bearer {TOKEN}").parse().unwrap());
        assert!(m.allows(&h));
        let missing = Metrics::from_token_file(&dir.path().join("nope"), Arc::new(Fixed));
        assert!(missing.err().unwrap().contains("metrics token"));
    }

    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn the_endpoint_needs_its_token_and_counts_requests() {
        let m = Arc::new(Metrics::new(TOKEN, Arc::new(Fixed)).unwrap());
        let router = Router::new().route("/open", get(|| async { "hi" })).route(
            "/closed",
            get(|| async { StatusCode::UNAUTHORIZED.into_response() }),
        );
        let base = serve(mount(router, m)).await;
        let http = reqwest::Client::new();
        let get = |path: &str| http.get(format!("{base}{path}"));

        assert_eq!(get("/open").send().await.unwrap().status(), 200);
        assert_eq!(get("/closed").send().await.unwrap().status(), 401);
        assert_eq!(get(PATH).send().await.unwrap().status(), 401);
        let wrong = get(PATH).bearer_auth("0123456789abcdef-guess").send();
        assert_eq!(wrong.await.unwrap().status(), 401);

        let r = get(PATH).bearer_auth(TOKEN).send().await.unwrap();
        assert_eq!(r.status(), 200);
        assert!(r.headers()[CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/plain; version=0.0.4"));
        let body = r.text().await.unwrap();
        let version = env!("CARGO_PKG_VERSION");
        assert!(body.contains(&format!("haruspex_build_info{{version=\"{version}\"}} 1\n")));
        assert!(body.contains("haruspex_turns_running{kind=\"chat\"} 2\n"));
        assert_eq!(
            body.matches("# TYPE haruspex_turns_running gauge").count(),
            1
        );
        // The open page, before this scrape: the scrape itself is counted
        // once it has answered.
        assert!(body.contains("haruspex_http_requests_total{code=\"2xx\"} 1\n"));
        // The closed page and the two refused scrapes.
        assert!(body.contains("haruspex_http_requests_total{code=\"4xx\"} 3\n"));
        assert!(body.contains("haruspex_http_auth_failures_total 3\n"));
    }
}
