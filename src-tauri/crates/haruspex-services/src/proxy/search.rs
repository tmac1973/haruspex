//! Search backends — one async fn + HTML parser per engine. The trait
//! abstraction proposed in design-patterns audit P-1 is deferred; for
//! now the dispatcher in `mod.rs::proxy_search` matches on a provider
//! string and calls the appropriate backend.

use super::bypass::apply_proxy;
use super::config::{
    ENGINE_COOLDOWN, ENGINE_COOLDOWN_SLOW, FETCH_TIMEOUT, RATE_LIMIT_INTERVAL,
    RATE_LIMIT_INTERVAL_SLOW,
};
use super::extract::USER_AGENT;
use super::relevance;
use super::stats::{
    record_engine_result, record_global_both, AutoPosition, GlobalCounter, SearchFailure,
    SearchFailureKind, SearchStats, StatSink,
};
use super::{ProxyConfig, ProxyState, SearchResult};
use log::{info, warn};
use scraper::{ElementRef, Html, Selector};

/// Every engine returns at most this many results per query.
const MAX_RESULTS: usize = 8;

/// Classify a reqwest error: timeouts go to Timeout, everything else
/// (connect, DNS, TLS, broken pipe, response read) is Network. The URL is
/// stripped: it carries the user's query, and a SearXNG instance URL may
/// carry credentials, and this text reaches the log.
fn classify_reqwest_err(e: reqwest::Error, context: &str) -> SearchFailure {
    let kind = if e.is_timeout() {
        SearchFailureKind::Timeout
    } else {
        SearchFailureKind::Network
    };
    SearchFailure::new(kind, format!("{}: {}", context, e.without_url()))
}

/// Build the HTTP client for one search-engine request: shared fetch
/// timeout + the user's proxy, with per-engine extras (the scrape
/// engines' 5-hop redirect cap, DDG's cookie store) layered on through
/// `configure`. One seam instead of per-engine copies so the
/// timeout/proxy handling can't silently drift. Unlike
/// `extract::build_fetch_client` this does NOT install the SSRF
/// redirect validator — search engines are fixed, operator-chosen
/// hosts, not untrusted page URLs — so callers pick their own redirect
/// policy and this helper must never be used for fetching arbitrary
/// URLs.
fn build_search_client(
    proxy: Option<&ProxyConfig>,
    configure: impl FnOnce(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
) -> Result<reqwest::Client, SearchFailure> {
    apply_proxy(
        configure(reqwest::Client::builder().timeout(FETCH_TIMEOUT)),
        proxy,
    )
    .map_err(SearchFailure::other)?
    .build()
    .map_err(|e| SearchFailure::other(format!("Failed to create HTTP client: {}", e)))
}

/// Pass a response through unchanged on 2xx, else map it to a
/// `SearchFailure::Http` tagged `"{label} error: {status}"`. The shared
/// non-2xx form used by the scrape engines and SearXNG (DuckDuckGo and the
/// Brave API word their status errors differently and stay bespoke).
fn ensure_search_success(
    resp: reqwest::Response,
    label: &str,
) -> Result<reqwest::Response, SearchFailure> {
    if resp.status().is_success() {
        Ok(resp)
    } else {
        Err(SearchFailure::new(
            SearchFailureKind::Http,
            format!("{} error: {}", label, resp.status()),
        ))
    }
}

// Shared result-collection skeletons (audit R-search). Engine quirks —
// DDG's `uddg=` redirect decode, Yahoo's `RU=` decode, Brave's
// link-text fallback — stay local to each engine's extraction closure.

/// Trimmed text content of an element — the common title/snippet shape.
fn element_text(e: ElementRef) -> String {
    e.text().collect::<String>().trim().to_string()
}

/// HTML-scrape skeleton shared by DDG / Yahoo / Brave-HTML: iterate the
/// per-result elements, let the engine-specific closure extract (and
/// validate) a `SearchResult`, and stop once `MAX_RESULTS` are collected.
fn scrape_results(
    document: &Html,
    result_selector: &Selector,
    mut extract: impl FnMut(ElementRef) -> Option<SearchResult>,
) -> Vec<SearchResult> {
    let mut results = Vec::new();
    for element in document.select(result_selector) {
        if let Some(result) = extract(element) {
            results.push(result);
        }
        if results.len() >= MAX_RESULTS {
            break;
        }
    }
    results
}

/// JSON→`SearchResult` collection shared by the Brave API and SearXNG —
/// identical apart from where the results array lives (resolved by the
/// caller) and which field carries the snippet.
fn collect_json_results(items: &[serde_json::Value], snippet_field: &str) -> Vec<SearchResult> {
    let mut results = Vec::new();
    for item in items.iter().take(MAX_RESULTS) {
        let title = item
            .get("title")
            .and_then(|t| t.as_str())
            .unwrap_or_default();
        let url = item.get("url").and_then(|u| u.as_str()).unwrap_or_default();
        let snippet = item
            .get(snippet_field)
            .and_then(|s| s.as_str())
            .unwrap_or_default();

        if !title.is_empty() && !url.is_empty() {
            results.push(SearchResult {
                title: title.to_string(),
                url: url.to_string(),
                snippet: snippet.to_string(),
            });
        }
    }
    results
}

/// Reject a result set that parsed cleanly but answers a different question.
///
/// Shared by both rotations, because the failure it catches is a property of
/// the engine's response rather than of the transport that fetched it — Bing
/// served the same decoys to plain HTTP and through a proxy. Empty sets pass
/// straight through: `Empty` already classifies those, and says more.
///
/// A rejection is a real failure, not an empty result, and deliberately so. An
/// engine serving decoys has to earn a cooldown, or it keeps winning the
/// rotation ahead of engines that would have answered.
pub(super) fn reject_if_irrelevant(
    engine: &str,
    query: &str,
    results: Vec<SearchResult>,
) -> Result<Vec<SearchResult>, SearchFailure> {
    if relevance::answers_query(query, &results) {
        return Ok(results);
    }
    warn!(
        "{} answered with {} results about something else — discarding",
        engine,
        results.len()
    );
    Err(SearchFailure::new(
        SearchFailureKind::Irrelevant,
        format!("{} returned results unrelated to the query", engine),
    ))
}

/// Log an empty scrape: the page's size and which of the parser's markup
/// anchors it still has, which is what tells a restructured page from an
/// empty one. Not the HTML itself — a results page carries the query.
fn warn_empty_scrape(label: &str, html: &str, needles: &[&str]) {
    warn!("{}", empty_scrape_summary(label, html, needles));
}

fn empty_scrape_summary(label: &str, html: &str, needles: &[&str]) -> String {
    let anchor = needles
        .iter()
        .find_map(|n| {
            html.find(n)
                .map(|pos| format!("anchor {n:?} at byte {pos}"))
        })
        .unwrap_or_else(|| format!("none of the anchors {needles:?}"));
    format!(
        "{label} parser found 0 results ({} bytes of HTML; {anchor})",
        html.len()
    )
}

/// Form body for DDG's HTML endpoint.
///
/// Split out to be testable: this was `format!("q={}&b={}", query, df)` with
/// `df` already carrying its own `&df=`, so every search posted a stray empty
/// `b=` and the date filter arrived only by accident of that leading `&`. A
/// recency-less search posted `q=...&b=`.
fn ddg_form_body(query: &str, recency: &str) -> String {
    // DDG date filter: df=d (day), df=w (week), df=m (month), df=y (year)
    let df = match recency {
        "day" => "&df=d",
        "week" => "&df=w",
        "month" => "&df=m",
        "year" => "&df=y",
        _ => "",
    };
    format!("q={}{}", urlencoding::encode(query), df)
}

pub(super) async fn search_duckduckgo(
    query: &str,
    recency: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<SearchResult>, SearchFailure> {
    let client = build_search_client(proxy, |b| {
        b.redirect(reqwest::redirect::Policy::limited(5))
            .cookie_store(true)
    })?;

    let response = client
        .post("https://html.duckduckgo.com/html/")
        .header("User-Agent", USER_AGENT)
        .header("Referer", "https://html.duckduckgo.com/")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(ddg_form_body(query, recency))
        .send()
        .await
        .map_err(|e| classify_reqwest_err(e, "Search request failed"))?;

    if !response.status().is_success() {
        return Err(SearchFailure::new(
            SearchFailureKind::Http,
            format!("Search failed with status: {}", response.status()),
        ));
    }

    let html = response
        .text()
        .await
        .map_err(|e| classify_reqwest_err(e, "Failed to read response"))?;

    // Detect bot/captcha page — DDG's own fingerprints, plus the generic
    // challenge shapes so a new interstitial doesn't read as "no results".
    if html.contains("cc=botnet") || html.contains("anomaly.js") || looks_like_bot_challenge(&html)
    {
        warn!("DuckDuckGo returned a bot detection page — search temporarily unavailable");
        return Err(SearchFailure::new(
            SearchFailureKind::RateLimited,
            "Web search is temporarily unavailable (rate limited). Try again in a few minutes."
                .to_string(),
        ));
    }

    parse_ddg_html(&html).map_err(|e| SearchFailure::new(SearchFailureKind::Parse, e))
}

pub(super) fn parse_ddg_html(html: &str) -> Result<Vec<SearchResult>, String> {
    let document = Html::parse_document(html);
    let result_selector =
        Selector::parse(".result__body").map_err(|_| "Failed to parse selector")?;
    let title_selector =
        Selector::parse(".result__a").map_err(|_| "Failed to parse title selector")?;
    let snippet_selector =
        Selector::parse(".result__snippet").map_err(|_| "Failed to parse snippet selector")?;
    let url_selector =
        Selector::parse(".result__url").map_err(|_| "Failed to parse URL selector")?;

    Ok(scrape_results(&document, &result_selector, |element| {
        // Sponsored results sit in a `.result--ad` wrapper around the same
        // `.result__body` markup as organic ones.
        if is_ddg_ad(element) {
            return None;
        }
        let title = element
            .select(&title_selector)
            .next()
            .map(element_text)
            .unwrap_or_default();

        let snippet = element
            .select(&snippet_selector)
            .next()
            .map(element_text)
            .unwrap_or_default();

        // Try to get URL from the link href, or from the .result__url text
        let url = element
            .select(&title_selector)
            .next()
            .and_then(|e| e.value().attr("href"))
            .map(|href| {
                // DDG wraps URLs in a redirect; extract the actual URL
                if let Some(pos) = href.find("uddg=") {
                    let encoded = &href[pos + 5..];
                    let end = encoded.find('&').unwrap_or(encoded.len());
                    urlencoding::decode(&encoded[..end])
                        .unwrap_or_default()
                        .to_string()
                } else {
                    href.to_string()
                }
            })
            .or_else(|| {
                element.select(&url_selector).next().map(|e| {
                    let text = element_text(e);
                    if !text.starts_with("http") {
                        format!("https://{}", text)
                    } else {
                        text
                    }
                })
            })
            .unwrap_or_default();

        (!title.is_empty() && !url.is_empty() && !is_ddg_ad_url(&url)).then_some(SearchResult {
            title,
            url,
            snippet,
        })
    }))
}

/// True when the result element, or a wrapper around it, is marked as an ad.
fn is_ddg_ad(element: ElementRef) -> bool {
    std::iter::once(element)
        .chain(element.ancestors().filter_map(ElementRef::wrap))
        .any(|e| e.value().classes().any(|c| c == "result--ad"))
}

/// DuckDuckGo's ad click-through (`duckduckgo.com/y.js?ad_domain=…`), which
/// carries no `uddg=` destination and so survives the redirect decode.
fn is_ddg_ad_url(url: &str) -> bool {
    // DDG writes protocol-relative hrefs.
    let absolute = match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_string(),
    };
    let Ok(parsed) = url::Url::parse(&absolute) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or_default();
    (host == "duckduckgo.com" || host.ends_with(".duckduckgo.com")) && parsed.path() == "/y.js"
}

/// Phrases that only a bot wall says. Matched at any page size, because a
/// challenge is not always small: Brave's interstitial is ~85 KB, well past
/// anything an interstitial "ought" to be, and treating size as the only guard
/// let it read as an empty result set — no cooldown, and a 15s render timeout
/// burned on every attempt, which is exactly the pathology that let Mojeek
/// waste 150 first-choice attempts.
///
/// Verified 2026-08-17 against live SERPs from Bing (123 KB), DuckDuckGo
/// (33 KB) and Yahoo (371 KB): none contains any of these.
const CHALLENGE_PHRASES: &[&str] = &[
    "verifying you're not a bot",
    "verifying your request",
    "javascript is required to complete this challenge",
    "checking your browser",
    "unusual traffic",
    "are you human",
    "are you a human",
    "quick check before you continue",
    "please solve the captcha",
    "enter the characters you see",
];

/// Words that appear on bot walls *and* in the markup of healthy pages, so
/// they only count on a page small enough to be an interstitial.
///
/// Measured 2026-08-17: Brave's ordinary SERP contains "captcha" and Bing's
/// contains "turnstile". Matching these at any size would report a genuine
/// zero-result query — or a parser broken by a markup change — as a bot wall,
/// cooling the engine down and hiding the real cause behind a wrong diagnosis.
const CHALLENGE_WORDS: &[&str] = &[
    "captcha",
    "enable javascript",
    "anubis",
    "cf-challenge",
    "turnstile",
    "datadome",
];

/// A challenge interstitial is usually a small page. Real SERPs measured on
/// 2026-08-17: DuckDuckGo's HTML endpoint is the smallest at ~33 KB (the same
/// for a query with zero results), Bing ~124 KB, Brave ~317 KB, Yahoo ~430 KB.
/// The small interstitials: Mojeek 5.5 KB, Startpage 10.3 KB. 24 KB sits
/// between the two populations with roughly 2x margin either side.
const MAX_CHALLENGE_PAGE_BYTES: usize = 24 * 1024;

/// Does this page look like a bot wall rather than a SERP?
///
/// Generic on purpose. Every engine that has gone dark did so by serving a
/// challenge with **HTTP 200**, each with wording nobody had a needle for yet.
/// Matching the *class* of page means the next engine to fall over is recorded
/// as blocked rather than as an engine that keeps returning nothing.
///
/// Two tiers, because one was demonstrably not enough: unambiguous phrases
/// match at any size, while words that also occur in healthy markup only count
/// on a page small enough to be an interstitial. Size alone missed Brave's
/// 85 KB challenge; words alone misread Brave's and Bing's ordinary SERPs.
///
/// Still only consulted when a parse yielded zero results, so a SERP with
/// results never reaches here whatever it says.
pub(super) fn looks_like_bot_challenge(html: &str) -> bool {
    let lower = html.to_lowercase();
    if CHALLENGE_PHRASES.iter().any(|p| lower.contains(p)) {
        return true;
    }
    html.len() <= MAX_CHALLENGE_PAGE_BYTES && CHALLENGE_WORDS.iter().any(|w| lower.contains(w))
}

/// Shared skeleton for the plain-GET HTML scrape engines (Brave HTML, Yahoo).
/// Builds the proxied client, GETs `url` with the standard
/// browser-like scrape headers, enforces a 2xx, reads the body, runs `parse`,
/// and — when parsing yields nothing — first consults `on_empty` (so an engine
/// can recognize an anti-bot challenge and surface it as RateLimited) before
/// logging an empty-result warning keyed by `empty_needles`. `label` tags every
/// error and warning. `send_accept` adds the browser-like `Accept: text/html…`
/// header (both current engines send it; engines that tripped bot detection
/// with it passed `false`). DuckDuckGo is intentionally NOT routed through
/// here: it
/// POSTs a form with a cookie store and its own bot-detection handling.
async fn scrape_engine(
    url: &str,
    label: &str,
    proxy: Option<&ProxyConfig>,
    send_accept: bool,
    parse: impl Fn(&str) -> Result<Vec<SearchResult>, String>,
    on_empty: impl Fn(&str) -> Option<SearchFailure>,
    empty_needles: &[&str],
) -> Result<Vec<SearchResult>, SearchFailure> {
    let client = build_search_client(proxy, |b| b.redirect(reqwest::redirect::Policy::limited(5)))?;

    let mut req = client.get(url).header("User-Agent", USER_AGENT);
    if send_accept {
        req = req.header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9",
        );
    }
    let resp = req
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await
        .map_err(|e| classify_reqwest_err(e, &format!("{} search failed", label)))?;

    let resp = ensure_search_success(resp, label)?;

    let html = resp
        .text()
        .await
        .map_err(|e| classify_reqwest_err(e, &format!("Failed to read {} response", label)))?;

    finish_scrape(&html, label, parse, on_empty, empty_needles)
}

/// Parse a fetched SERP, and decide what an empty parse means.
///
/// Split out of `scrape_engine` so an engine that needs a transport of its own
/// — Yahoo's cookie handshake — still shares the challenge classification and
/// the empty-result log line, which are the parts worth keeping
/// identical across engines.
fn finish_scrape(
    html: &str,
    label: &str,
    parse: impl Fn(&str) -> Result<Vec<SearchResult>, String>,
    on_empty: impl Fn(&str) -> Option<SearchFailure>,
    empty_needles: &[&str],
) -> Result<Vec<SearchResult>, SearchFailure> {
    let results = parse(html).map_err(|e| SearchFailure::new(SearchFailureKind::Parse, e))?;

    if results.is_empty() {
        if let Some(failure) = on_empty(html) {
            return Err(failure);
        }
        warn_empty_scrape(label, html, empty_needles);
    }

    Ok(results)
}

// Brave HTML search — scrapes search.brave.com directly without an API key.
// This is distinct from the explicit `brave` provider which uses the paid
// Brave Search API. Brave's HTML page returns server-rendered results with
// no Cloudflare/Turnstile/DataDome challenge as of April 2026, so plain
// HTTP scraping works. The markup uses Svelte build hashes in classnames,
// so we anchor on stable data attributes (`data-type="web"`) and unhashed
// class prefixes (`search-snippet-title`, `generic-snippet`) instead.

/// Brave's time filter for a recency: past day, week, month or year, and
/// nothing for any other.
pub fn brave_time_filter(recency: &str) -> &'static str {
    match recency {
        "day" => "&tf=pd",
        "week" => "&tf=pw",
        "month" => "&tf=pm",
        "year" => "&tf=py",
        _ => "",
    }
}

pub(super) async fn search_brave_html(
    query: &str,
    recency: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<SearchResult>, SearchFailure> {
    let tf = brave_time_filter(recency);

    let url = format!(
        "https://search.brave.com/search?q={}&source=web{}",
        urlencoding::encode(query),
        tf
    );

    scrape_engine(
        &url,
        "Brave HTML",
        proxy,
        true,
        parse_brave_html,
        // Brave has served plain SERPs so far, but it is the one rotation
        // engine with no challenge of its own to fingerprint — so it leans on
        // the generic detector rather than on nothing, which is how Mojeek
        // stayed first choice for 55 days while never returning a result.
        |html| {
            looks_like_bot_challenge(html).then(|| {
                SearchFailure::new(
                    SearchFailureKind::RateLimited,
                    "Brave served an anti-bot challenge — temporarily unavailable.".to_string(),
                )
            })
        },
        &[
            "data-type=\"web\"",
            "search-snippet-title",
            "generic-snippet",
            "result-wrapper",
        ],
    )
    .await
}

pub(super) fn parse_brave_html(html: &str) -> Result<Vec<SearchResult>, String> {
    let document = Html::parse_document(html);
    // Anchor on the stable data attribute that survives Svelte rebuilds.
    let result_selector = Selector::parse(r#"div[data-type="web"]"#)
        .map_err(|_| "Failed to parse brave result selector")?;
    // First http(s) link inside the result is the canonical destination.
    let link_selector =
        Selector::parse(r#"a[href^="http"]"#).map_err(|_| "Failed to parse brave link selector")?;
    // Title div has a stable unhashed class prefix.
    let title_selector = Selector::parse(r#"div[class*="search-snippet-title"]"#)
        .map_err(|_| "Failed to parse brave title selector")?;
    // Snippet body lives inside .generic-snippet (unhashed prefix).
    let snippet_selector = Selector::parse(r#"div[class*="generic-snippet"]"#)
        .map_err(|_| "Failed to parse brave snippet selector")?;

    Ok(scrape_results(&document, &result_selector, |element| {
        let link = element.select(&link_selector).next();
        let url = link
            .and_then(|e| e.value().attr("href"))
            .unwrap_or_default()
            .to_string();

        // Title: prefer the explicit search-snippet-title div; fall back to
        // the link's own text content if the title div is missing or empty
        // (e.g. for some result types Brave reuses the wrapper for).
        let title = element
            .select(&title_selector)
            .next()
            .map(element_text)
            .filter(|s| !s.is_empty())
            .or_else(|| link.map(element_text))
            .unwrap_or_default();

        let snippet = element
            .select(&snippet_selector)
            .next()
            .map(|e| {
                e.text()
                    .collect::<String>()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();

        (!title.is_empty() && !url.is_empty() && url.starts_with("http")).then_some(SearchResult {
            title,
            url,
            snippet,
        })
    }))
}

// Yahoo HTML search — Yahoo's web results are Bing-sourced and server-rendered,
// so plain-HTTP scraping yields Bing-quality results without a browser. Organic
// results live in `div.algo`; the clean page title is the nested `h3.title` (a
// separate absolutely-positioned div holds the favicon + URL breadcrumb, which
// we ignore); result links are wrapped in `r.search.yahoo.com` redirects that
// carry the real destination in the `RU=` path segment.

/// One GET to Yahoo with the standard scrape headers. Separate so the
/// verification handshake below can issue the identical request twice.
async fn yahoo_get(
    client: &reqwest::Client,
    url: &str,
) -> Result<reqwest::Response, SearchFailure> {
    client
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9",
        )
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await
        .map_err(|e| classify_reqwest_err(e, "Yahoo search failed"))
}

pub(super) async fn search_yahoo(
    query: &str,
    _recency: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<SearchResult>, SearchFailure> {
    // Yahoo's freshness param isn't reliably documented on the HTML endpoint, so
    // recency is intentionally not applied here.
    let url = format!(
        "https://search.yahoo.com/search?p={}",
        urlencoding::encode(query)
    );

    // Yahoo answers a cold client with 307 -> /_bv/v.gif ("bot verification"),
    // and that is what took the engine out on 2026-09-10: the redirect target
    // answers 500, so following the bounce — which is all the old
    // `scrape_engine` call could do — turned every search into a Network
    // failure and a 90s cooldown.
    //
    // The bounce is not a wall, it is a cookie drop. The 307 itself carries
    // Set-Cookie for YBV, A1, A3 and A1S, and re-requesting the *original* URL
    // with those in hand returns the real SERP (verified 2026-09-19: 267 KB,
    // seven results, parsed by the unchanged `parse_yahoo_html`). So: keep a
    // cookie jar, don't follow the redirect, and ask exactly once more.
    let client = build_search_client(proxy, |b| {
        b.redirect(reqwest::redirect::Policy::none())
            .cookie_store(true)
    })?;

    let mut resp = yahoo_get(&client, &url).await?;
    if resp.status().is_redirection() {
        // The cookies from that response are in the jar now.
        resp = yahoo_get(&client, &url).await?;
    }
    if resp.status().is_redirection() {
        // Two bounces means the handshake is not the obstacle; treat it as a
        // wall so the engine cools down instead of retrying forever.
        return Err(SearchFailure::new(
            SearchFailureKind::RateLimited,
            "Yahoo kept bouncing to its bot-verification gate.".to_string(),
        ));
    }

    let resp = ensure_search_success(resp, "Yahoo")?;
    let html = resp
        .text()
        .await
        .map_err(|e| classify_reqwest_err(e, "Failed to read Yahoo response"))?;

    finish_scrape(
        &html,
        "Yahoo",
        parse_yahoo_html,
        // No results + a consent/captcha fingerprint means Yahoo bounced us to
        // its gate rather than a SERP — cool the engine down rather than report
        // empty.
        |html| {
            is_yahoo_challenge(html).then(|| {
                SearchFailure::new(
                    SearchFailureKind::RateLimited,
                    "Yahoo served a consent/anti-bot gate — temporarily unavailable.".to_string(),
                )
            })
        },
        &["class=\"algo", "compTitle", "h3 class=\"title", "compText"],
    )
}

fn is_yahoo_challenge(html: &str) -> bool {
    let lower = html.to_lowercase();
    lower.contains("consent.yahoo")
        || lower.contains("guce.yahoo")
        || looks_like_bot_challenge(html)
}

// Bing HTML search — server-rendered organic results in `li.b_algo`, no API
// key. Removed from the rotation in April 2026 when every `/search?q=...`
// returned a Cloudflare Turnstile shell; re-verified working on 2026-08-17
// (five varied queries, ten results each, 123-127 KB pages), so it is back.
// Its bot-detection page is caught by the shared `looks_like_bot_challenge`
// rather than by Bing-specific needles, which is what the earlier version had.

pub(super) async fn search_bing(
    query: &str,
    recency: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<SearchResult>, SearchFailure> {
    // Bing freshness: filters=ex1:"ez1|ez2|ez3" (day/week/month). It exposes
    // no year filter, so "year" falls through to unfiltered.
    let filters = match recency {
        "day" => "&filters=ex1%3a%22ez1%22",
        "week" => "&filters=ex1%3a%22ez2%22",
        "month" => "&filters=ex1%3a%22ez3%22",
        _ => "",
    };

    let url = format!(
        "https://www.bing.com/search?q={}{}",
        urlencoding::encode(query),
        filters
    );

    scrape_engine(
        &url,
        "Bing",
        proxy,
        true,
        parse_bing_html,
        |html| {
            looks_like_bot_challenge(html).then(|| {
                SearchFailure::new(
                    SearchFailureKind::RateLimited,
                    "Bing served an anti-bot challenge — temporarily unavailable.".to_string(),
                )
            })
        },
        &["b_algo", "b_results", "b_caption"],
    )
    .await
}

// Startpage — Google's index, server-rendered, no key. Removed from the plain
// rotation in #201 when it began answering with an Anubis proof-of-work
// interstitial; a headless browser solves that in ~2s, so it lives on in
// browser-assisted mode only. The parser never broke — only its transport did,
// and it is restored unchanged: verified on 2026-08-17 that a rendered SERP
// still yields ten `div.result` with `data-testid="gl-title-link"` anchors.
//
// The markup is Emotion CSS-in-JS, so titles and snippets must be read with
// `text_skipping_style`: Emotion injects `<style>` tags *inside* the result
// anchors and their CSS would otherwise land in the extracted text.

pub(super) fn parse_startpage_html(html: &str) -> Result<Vec<SearchResult>, String> {
    let document = Html::parse_document(html);
    // Each organic result is a div whose class list includes the unhashed
    // token `result` (alongside an Emotion `css-*` hash we ignore).
    let result_selector =
        Selector::parse("div.result").map_err(|_| "Failed to parse startpage result selector")?;
    // Stable test id on the title anchor; its href is the real destination
    // (Startpage does not redirect-wrap organic result links).
    let title_selector = Selector::parse(r#"a[data-testid="gl-title-link"]"#)
        .map_err(|_| "Failed to parse startpage title selector")?;
    let desc_selector = Selector::parse("p.description")
        .map_err(|_| "Failed to parse startpage snippet selector")?;

    Ok(scrape_results(&document, &result_selector, |element| {
        let title_el = element.select(&title_selector).next();
        let url = title_el
            .and_then(|e| e.value().attr("href"))
            .unwrap_or_default()
            .to_string();
        let title = title_el.map(text_skipping_style).unwrap_or_default();
        let snippet = element
            .select(&desc_selector)
            .next()
            .map(text_skipping_style)
            .unwrap_or_default();

        (!title.is_empty() && url.starts_with("http")).then_some(SearchResult {
            title,
            url,
            snippet,
        })
    }))
}

/// Trimmed visible text of an element, ignoring the contents of any nested
/// `<style>`/`<script>`. Startpage injects Emotion `<style>` tags inside its
/// result anchors and snippets, whose CSS rules would otherwise pollute the
/// extracted title/snippet.
fn text_skipping_style(e: ElementRef) -> String {
    let mut buf = String::new();
    for node in e.descendants() {
        let Some(text) = node.value().as_text() else {
            continue;
        };
        let inside_style = node.ancestors().any(|a| {
            a.value()
                .as_element()
                .map(|el| el.name() == "style" || el.name() == "script")
                .unwrap_or(false)
        });
        if !inside_style {
            buf.push_str(text);
        }
    }
    buf.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Decode the real destination from a `bing.com/ck/a?...&u=a1<b64url>&ntb=1`
/// tracking link. The payload is base64url after a two-character `a1` tag, and
/// Bing omits the padding — which `base64::decode` rejects, hence the explicit
/// re-pad. Every organic result on a live SERP used this form (10 of 10 on the
/// page this was written against), so a result whose link fails to decode is
/// dropped rather than reported with a bing.com URL the user didn't ask for.
fn decode_bing_redirect(href: &str) -> Option<String> {
    use base64::Engine as _;
    let pos = href.find("u=a1")?;
    let rest = &href[pos + 4..];
    let end = rest.find('&').unwrap_or(rest.len());
    let mut payload = rest[..end].to_string();
    payload.push_str(&"=".repeat((4 - payload.len() % 4) % 4));
    let bytes = base64::engine::general_purpose::URL_SAFE
        .decode(payload)
        .ok()?;
    let decoded = String::from_utf8(bytes).ok()?;
    decoded.starts_with("http").then_some(decoded)
}

pub(super) fn parse_bing_html(html: &str) -> Result<Vec<SearchResult>, String> {
    let document = Html::parse_document(html);
    // Organic results only — ads render as `li.b_ad`.
    let result_selector =
        Selector::parse("li.b_algo").map_err(|_| "Failed to parse bing result selector")?;
    let title_selector =
        Selector::parse("h2 a").map_err(|_| "Failed to parse bing title selector")?;
    let snippet_selector = Selector::parse(".b_caption p, .b_algoSlug")
        .map_err(|_| "Failed to parse bing snippet selector")?;

    Ok(scrape_results(&document, &result_selector, |element| {
        let title_el = element.select(&title_selector).next();
        let title = title_el.map(element_text).unwrap_or_default();
        let href = title_el.and_then(|e| e.value().attr("href")).unwrap_or("");
        // Prefer the decoded destination; accept a direct link if Bing ever
        // serves one, and drop anything still pointing at bing.com so a
        // tracking URL can never reach the model as a citation.
        let url = decode_bing_redirect(href)
            .or_else(|| href.starts_with("http").then(|| href.to_string()))
            .filter(|u| !u.contains("bing.com/ck/"))
            .unwrap_or_default();
        let snippet = element
            .select(&snippet_selector)
            .next()
            .map(element_text)
            .unwrap_or_default();

        (!title.is_empty() && !url.is_empty()).then_some(SearchResult {
            title,
            url,
            snippet,
        })
    }))
}

/// Decode the real destination URL from a `r.search.yahoo.com/...//RU=<enc>/RK=`
/// redirect link. The `RU=` value is percent-encoded (so it contains no literal
/// `/`), which lets us slice it out up to the next path segment.
fn decode_yahoo_redirect(href: &str) -> Option<String> {
    let pos = href.find("/RU=")?;
    let rest = &href[pos + 4..];
    let end = rest.find('/').unwrap_or(rest.len());
    let decoded = urlencoding::decode(&rest[..end]).ok()?.into_owned();
    decoded.starts_with("http").then_some(decoded)
}

pub(super) fn parse_yahoo_html(html: &str) -> Result<Vec<SearchResult>, String> {
    let document = Html::parse_document(html);
    // Organic results are `div.algo` (ads use `div.ads`, so they're excluded).
    let result_selector =
        Selector::parse("div.algo").map_err(|_| "Failed to parse yahoo result selector")?;
    // Clean title lives in the nested h3.title (not the breadcrumb div).
    let title_selector =
        Selector::parse("h3.title").map_err(|_| "Failed to parse yahoo title selector")?;
    // Every anchor in the result, because Yahoo serves two shapes and the
    // title anchor's position differs between them. Over plain HTTP the link
    // is an `r.search.yahoo.com` redirect carrying the real URL in `RU=`; in a
    // rendered browser Yahoo's own JS rewrites it to the destination directly.
    // Keying on the redirect host alone dropped every result in browser mode —
    // 419 KB of perfectly good SERP parsing to nothing.
    let link_selector =
        Selector::parse("a[href]").map_err(|_| "Failed to parse yahoo link selector")?;
    let snippet_selector =
        Selector::parse("div.compText").map_err(|_| "Failed to parse yahoo snippet selector")?;

    Ok(scrape_results(&document, &result_selector, |element| {
        let title = element
            .select(&title_selector)
            .next()
            .map(element_text)
            .unwrap_or_default();
        // First anchor that yields a real destination: a decodable redirect,
        // or a direct external link. Yahoo's own hosts are excluded from the
        // direct branch so a nav or "more results" link can't be mistaken for
        // the result — at the cost of missing a result that genuinely points
        // at yahoo.com, which is the cheaper error.
        let url = element
            .select(&link_selector)
            .filter_map(|e| e.value().attr("href"))
            .find_map(|href| {
                decode_yahoo_redirect(href).or_else(|| {
                    (href.starts_with("http") && !href.contains("yahoo.com"))
                        .then(|| href.to_string())
                })
            })
            .unwrap_or_default();
        let snippet = element
            .select(&snippet_selector)
            .next()
            .map(element_text)
            .unwrap_or_default();

        (!title.is_empty() && url.starts_with("http")).then_some(SearchResult {
            title,
            url,
            snippet,
        })
    }))
}

// Auto-rotation search across multiple engines

/// Build the engine try-order from the round-robin rotation: engines still
/// within their failure cooldown are pushed to the back as fallbacks, healthy
/// ones tried first. Stable within each partition (rotation order preserved).
fn order_engines(
    state: &ProxyState,
    rotation: &[&'static str],
    cooldown: std::time::Duration,
) -> Vec<&'static str> {
    let mut healthy: Vec<&'static str> = Vec::new();
    let mut unhealthy: Vec<&'static str> = Vec::new();
    for &engine in rotation {
        if state.is_engine_healthy(engine, cooldown) {
            healthy.push(engine);
        } else {
            unhealthy.push(engine);
        }
    }
    healthy.into_iter().chain(unhealthy).collect()
}

pub(super) async fn search_auto(
    state: &ProxyState,
    stats: &SearchStats,
    sink: &dyn StatSink,
    query: &str,
    recency: &str,
    slow_mode: bool,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<SearchResult>, String> {
    // Pick pacing constants based on slow mode. Slow mode is only enabled
    // for deep research turns when no reliable provider is configured;
    // it slows pacing down enough to avoid bot-detection trips and uses a
    // shorter cooldown so engines can recover within the same research turn.
    let (rate_interval, cooldown) = if slow_mode {
        (RATE_LIMIT_INTERVAL_SLOW, ENGINE_COOLDOWN_SLOW)
    } else {
        (RATE_LIMIT_INTERVAL, ENGINE_COOLDOWN)
    };

    // Build the try order: start at the rotation cursor (round-robin) so
    // we don't always hit the same engine first, then partition into
    // healthy/unhealthy so cooled-down engines come last as fallbacks.
    let rotation = state.rotation_order();
    // Only contact engines that aren't currently in a failure cooldown.
    // Re-hitting a just-rate-limited engine almost always 429s again AND, via
    // record_failure below, would push its cooldown back to "now" — so a burst
    // of searches could pin every engine in a permanent rate-limited state and
    // never let the cooldown elapse. Drop cooled-down engines here; if they're
    // ALL cooling down, fail fast (no HTTP, no recorded failure) so the
    // cooldowns actually expire and the caller backs off for a bit.
    let engines: Vec<&'static str> = order_engines(state, &rotation, cooldown)
        .into_iter()
        .filter(|engine| state.is_engine_healthy(engine, cooldown))
        .collect();
    info!(
        "Auto-search engines (slow_mode={}): {:?}",
        slow_mode, engines
    );
    if engines.is_empty() {
        record_global_both(stats, sink, GlobalCounter::AllEnginesFailed);
        return Err(
            "Web search is temporarily unavailable (all engines are rate-limited). \
             Try again in a couple of minutes."
                .to_string(),
        );
    }

    let mut last_error = String::new();
    let mut answered_empty = false;

    for (idx, engine) in engines.iter().enumerate() {
        // Brave's free HTML endpoint 429s far more eagerly than the others, so
        // give it extra breathing room between requests.
        //
        // Not to be confused with the *unconditional* 429 it served until
        // 2026-09-19: that one was ours, an HTTP/1.1 client talking to an
        // endpoint that only answers HTTP/2 (see the reqwest features in
        // Cargo.toml). With that fixed Brave answers — but it still counts
        // requests, and a burst of eight at 3s intervals earns a penalty that
        // outlasts 15s spacing, so this pacing stays.
        let interval = if *engine == "brave_html" {
            rate_interval.max(std::time::Duration::from_secs(5))
        } else {
            rate_interval
        };
        state.rate_limit_engine(engine, interval).await;
        info!("Auto-search trying {} (recency: {})", engine, recency);

        let position = if idx == 0 {
            AutoPosition::First
        } else {
            AutoPosition::Fallback
        };

        let start = std::time::Instant::now();
        let result = match *engine {
            "yahoo" => search_yahoo(query, recency, proxy).await,
            "bing" => search_bing(query, recency, proxy).await,
            "brave_html" => search_brave_html(query, recency, proxy).await,
            "duckduckgo" => search_duckduckgo(query, recency, proxy).await,
            _ => unreachable!(),
        };
        let elapsed = start.elapsed().as_millis() as u64;
        // Before anything counts this as a win: is it an answer to the query?
        let result = result.and_then(|r| reject_if_irrelevant(engine, query, r));

        record_engine_result(stats, sink, engine, &result, elapsed, Some(position));

        match result {
            Ok(results) if !results.is_empty() => {
                info!(
                    "Auto-search succeeded with {} ({} results)",
                    engine,
                    results.len()
                );
                // Advance the cursor so the NEXT search starts with a
                // different engine first. This is what makes it actually
                // rotate instead of always hitting the same one.
                state.advance_rotation_cursor();
                return Ok(results);
            }
            Ok(_) => {
                warn!(
                    "Auto-search: {} returned empty results, trying next",
                    engine
                );
                answered_empty = true;
            }
            Err(e) => {
                warn!("Auto-search: {} failed: {}, trying next", engine, e);
                state.record_failure(engine);
                last_error = e.into();
            }
        }
    }

    // Nothing found — still advance the cursor so the next attempt starts
    // somewhere new.
    state.advance_rotation_cursor();
    if !answered_empty {
        record_global_both(stats, sink, GlobalCounter::AllEnginesFailed);
    }
    nothing_found(
        answered_empty,
        format!("All search engines failed. Last error: {last_error}"),
    )
}

/// What a search no engine had results for comes to. One engine that answered
/// with nothing makes it an empty answer; `error` is for when none answered.
pub(super) fn nothing_found(
    answered_empty: bool,
    error: String,
) -> Result<Vec<SearchResult>, String> {
    if answered_empty {
        Ok(Vec::new())
    } else {
        Err(error)
    }
}

/// How much of a Brave error body goes into the error.
const BRAVE_ERROR_BODY_CHARS: usize = 300;

// Brave Search API
pub(super) async fn search_brave(
    query: &str,
    api_key: &str,
    recency: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<SearchResult>, SearchFailure> {
    let client = build_search_client(proxy, |b| b)?;

    // Brave freshness: pd (past day), pw (past week), pm (past month), py (past year)
    let freshness = match recency {
        "day" => "pd",
        "week" => "pw",
        "month" => "pm",
        "year" => "py",
        _ => "",
    };

    let mut params = vec![("q", query), ("count", "8")];
    if !freshness.is_empty() {
        params.push(("freshness", freshness));
    }

    let resp = client
        .get("https://api.search.brave.com/res/v1/web/search")
        .header("Accept", "application/json")
        .header("Accept-Encoding", "gzip")
        .header("X-Subscription-Token", api_key)
        .query(&params)
        .send()
        .await
        .map_err(|e| classify_reqwest_err(e, "Brave search failed"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        // The body can echo the key or the query back; neither belongs in the log.
        let body =
            crate::text_util::redact_secrets(&body, &[api_key.to_string(), query.to_string()]);
        return Err(SearchFailure::new(
            SearchFailureKind::Http,
            format!(
                "Brave search error {}: {}",
                status,
                crate::text_util::upstream_message(&body, BRAVE_ERROR_BODY_CHARS)
            ),
        ));
    }

    let data: serde_json::Value = resp.json().await.map_err(|e| {
        SearchFailure::new(
            SearchFailureKind::Parse,
            format!("Failed to parse Brave response: {}", e),
        )
    })?;

    Ok(data
        .get("web")
        .and_then(|w| w.get("results"))
        .and_then(|r| r.as_array())
        .map(|items| collect_json_results(items, "description"))
        .unwrap_or_default())
}

// SearXNG instance search

pub(super) async fn search_searxng(
    query: &str,
    instance_url: &str,
    recency: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<SearchResult>, SearchFailure> {
    let client = build_search_client(proxy, |b| b)?;

    let url = format!("{}/search", instance_url.trim_end_matches('/'));

    // SearXNG time_range: day, week, month, year
    let mut params = vec![("q", query), ("format", "json"), ("categories", "general")];
    if recency != "any" && !recency.is_empty() {
        params.push(("time_range", recency));
    }

    let resp = client
        .get(&url)
        .query(&params)
        .header("User-Agent", USER_AGENT)
        .send()
        .await
        .map_err(|e| classify_reqwest_err(e, "SearXNG search failed"))?;

    let resp = ensure_search_success(resp, "SearXNG")?;

    let data: serde_json::Value = resp.json().await.map_err(|e| {
        SearchFailure::new(
            SearchFailureKind::Parse,
            format!("Failed to parse SearXNG response: {}", e),
        )
    })?;

    Ok(data
        .get("results")
        .and_then(|r| r.as_array())
        .map(|items| collect_json_results(items, "content"))
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn empty_scrape_summary_names_the_anchor_not_the_page() {
        let html = "<html><p>my secret query</p><div class=\"b_algo\"></div></html>";
        let line = empty_scrape_summary("bing", html, &["missing", "b_algo"]);
        assert!(line.contains("anchor \"b_algo\" at byte 40"), "{line}");
        assert!(line.contains(&format!("{} bytes", html.len())));
        assert!(!line.contains("secret query"));
    }

    #[test]
    fn empty_scrape_summary_says_when_no_anchor_is_present() {
        let line = empty_scrape_summary("bing", "<p>my secret query</p>", &["b_algo"]);
        assert!(line.contains("none of the anchors [\"b_algo\"]"), "{line}");
        assert!(!line.contains("secret query"));
    }

    #[test]
    fn order_engines_all_healthy_preserves_rotation() {
        let state = ProxyState::new();
        let rotation = state.rotation_order();
        let ordered = order_engines(&state, &rotation, Duration::from_secs(60));
        assert_eq!(ordered, rotation);
    }

    #[test]
    fn order_engines_demotes_a_cooled_down_engine_to_the_back() {
        let state = ProxyState::new();
        let rotation = state.rotation_order();
        let victim = rotation[0];
        state.record_failure(victim);
        let ordered = order_engines(&state, &rotation, Duration::from_secs(60));
        assert_eq!(
            ordered.last(),
            Some(&victim),
            "failed engine should be a fallback"
        );
        assert_eq!(ordered.len(), rotation.len());
        for e in &rotation {
            assert!(ordered.contains(e), "no engine should be dropped");
        }
    }

    #[test]
    fn order_engines_recovers_once_cooldown_elapses() {
        let state = ProxyState::new();
        let rotation = state.rotation_order();
        state.record_failure(rotation[0]);
        // Zero cooldown ⇒ the just-failed engine already counts as healthy.
        let ordered = order_engines(&state, &rotation, Duration::from_secs(0));
        assert_eq!(ordered, rotation);
    }

    #[test]
    fn a_search_fails_only_when_no_engine_answered() {
        assert!(nothing_found(true, "blocked".into()).unwrap().is_empty());
        assert_eq!(
            nothing_found(false, "blocked".into()).err().as_deref(),
            Some("blocked")
        );
    }

    #[test]
    fn all_engines_cooled_down_leaves_nothing_to_try() {
        // Mirrors the filter search_auto applies: when every engine is within
        // its cooldown, the pickable set is empty, so search_auto fails fast
        // instead of re-hitting rate-limited endpoints.
        let state = ProxyState::new();
        let rotation = state.rotation_order();
        for engine in &rotation {
            state.record_failure(engine);
        }
        let pickable: Vec<&'static str> = order_engines(&state, &rotation, Duration::from_secs(60))
            .into_iter()
            .filter(|engine| state.is_engine_healthy(engine, Duration::from_secs(60)))
            .collect();
        assert!(pickable.is_empty());
    }

    #[test]
    fn ddg_form_body_carries_the_query_and_one_clean_filter() {
        // The bug this replaced posted `q=...&b=` — a stray empty parameter,
        // with the date filter riding in on the `&` baked into its match arm.
        assert_eq!(ddg_form_body("rust async", "any"), "q=rust%20async");
        assert_eq!(ddg_form_body("rust", "week"), "q=rust&df=w");
        assert_eq!(ddg_form_body("rust", "day"), "q=rust&df=d");
        assert_eq!(ddg_form_body("rust", "month"), "q=rust&df=m");
        assert_eq!(ddg_form_body("rust", "year"), "q=rust&df=y");
        // No empty parameters, whatever the recency.
        for recency in ["any", "day", "week", "month", "year", ""] {
            let body = ddg_form_body("a b", recency);
            assert!(!body.contains("b="), "stray parameter in {body}");
            assert!(!body.ends_with('='), "empty trailing value in {body}");
        }
        // Reserved characters must not escape into the body as separators.
        assert_eq!(
            ddg_form_body("\"quoted\" a&b=c", "any"),
            "q=%22quoted%22%20a%26b%3Dc"
        );
    }

    /// Yahoo answers a cold client with a 307 to `/_bv/v.gif` whose target
    /// 500s; the cookies it sets on that redirect are what unlock the SERP.
    /// Following the bounce (what the shared `scrape_engine` did) is what took
    /// the engine out on 2026-09-10, so this asserts the handshake, not just
    /// that some HTML came back.
    ///
    /// Ignored: needs the network. Run with
    /// `cargo test --manifest-path src-tauri/Cargo.toml yahoo_clears -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn yahoo_clears_its_verification_bounce() {
        let results = search_yahoo("Dave Smith comedian", "any", None)
            .await
            .expect("Yahoo should answer once the verification cookies are carried");
        println!("yahoo returned {} results", results.len());
        for r in results.iter().take(3) {
            println!("  {} | {}", r.title, r.url);
        }
        assert!(
            results.len() >= 5,
            "expected a full page, got {}",
            results.len()
        );
        assert!(
            results.iter().all(|r| r.url.starts_with("http")),
            "every result should carry a real URL"
        );
    }

    #[test]
    fn parse_ddg_empty_html() {
        let result = parse_ddg_html("<html><body>No results</body></html>");
        assert!(result.is_ok());
        assert!(result.unwrap().is_empty());
    }

    /// Mirrors DuckDuckGo's html endpoint: an ad block wraps the same
    /// `.result__body` markup in `.result--ad` and links through `y.js`.
    #[test]
    fn parse_ddg_skips_ads() {
        let html = r##"
            <html><body><div id="links" class="results">
            <div class="result results_links results_links_deep result--ad result--ad--small">
              <div class="links_main links_deep result__body">
                <h2 class="result__title"><a class="result__a" href="https://duckduckgo.com/y.js?ad_domain=example.com&ad_provider=bingv7aa&u3=x">Buy Rust Books</a></h2>
                <a class="result__snippet" href="https://duckduckgo.com/y.js?ad_domain=example.com">Sponsored.</a>
              </div>
            </div>
            <div class="result results_links results_links_deep web-result">
              <div class="links_main links_deep result__body">
                <h2 class="result__title"><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.rust-lang.org%2F&rut=abc">Rust Programming Language</a></h2>
                <a class="result__snippet" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.rust-lang.org%2F">A language empowering everyone.</a>
              </div>
            </div>
            <div class="result results_links web-result">
              <div class="result__body">
                <h2><a class="result__a" href="//duckduckgo.com/y.js?ad_domain=sneaky.example">Unmarked ad</a></h2>
              </div>
            </div>
            </div></body></html>
        "##;
        let results = parse_ddg_html(html).expect("parse ok");
        assert_eq!(results.len(), 1, "ads must not be collected: {results:?}");
        assert_eq!(results[0].url, "https://www.rust-lang.org/");
        assert!(results[0].snippet.contains("empowering"));
    }

    #[test]
    fn parse_ddg_malformed_html() {
        let result = parse_ddg_html("<not valid html at all <<<>>>");
        assert!(result.is_ok()); // Should not panic
    }

    #[test]
    fn parse_brave_html_extracts_minimal_result() {
        // Minimal markup matching the structure search.brave.com serves:
        // outer wrapper with data-type="web", a result-content div containing
        // the destination link, and a generic-snippet div with the body text.
        let html = r##"
            <html><body>
            <div class="snippet svelte-abc" data-pos="1" data-type="web">
              <div class="result-wrapper svelte-xyz">
                <div class="result-content svelte-xyz">
                  <a href="https://example.com/page" class="svelte-l1 l1">
                    <div class="title search-snippet-title svelte-l1" title="Example Page">Example Page</div>
                  </a>
                  <div class="generic-snippet svelte-gs">
                    <div class="content svelte-gs">An example snippet body.</div>
                  </div>
                </div>
              </div>
            </div>
            </body></html>
        "##;
        let results = parse_brave_html(html).expect("parse ok");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Example Page");
        assert_eq!(results[0].url, "https://example.com/page");
        assert_eq!(results[0].snippet, "An example snippet body.");
    }

    #[test]
    fn parse_brave_html_handles_empty_input() {
        let results = parse_brave_html("<html><body>nothing here</body></html>").expect("parse ok");
        assert!(results.is_empty());
    }

    /// The exact pages that took Mojeek and Startpage out, captured by
    /// replaying the request this code sends. Both answer **HTTP 200**, which
    /// is why they read as "no results" rather than as a block — Mojeek did so
    /// for 55 days while staying first choice in the rotation, because an
    /// engine that returns an empty Ok never enters a cooldown.
    #[test]
    fn generic_challenge_detection_catches_real_bot_walls() {
        // Mojeek, August 2026.
        assert!(looks_like_bot_challenge(
            "<html><body>Captcha … JavaScript is required to complete this challenge. \
             Please enable it and reload the page.</body></html>"
        ));
        // Startpage's Anubis proof-of-work interstitial, August 2026.
        assert!(looks_like_bot_challenge(
            "<html><body>Verifying your request... Loading...<script src=\"/anubis/\"></script></body></html>"
        ));
        // Shapes the others have used.
        for page in [
            "<html>Checking your browser before accessing</html>",
            "<html>Our systems have detected unusual traffic</html>",
            "<html><div id=\"cf-challenge\"></div></html>",
            "<html>Please solve the CAPTCHA to continue</html>",
        ] {
            assert!(looks_like_bot_challenge(page), "missed: {}", page);
        }
    }

    /// The guard that makes the generic matcher safe: it is only consulted
    /// when a parse found nothing, so a real SERP — even one *about* captchas
    /// — never reaches it. This asserts the ordinary page shape stays clean.
    #[test]
    fn generic_challenge_detection_ignores_an_ordinary_serp() {
        assert!(!looks_like_bot_challenge(
            "<html><body><div data-type=\"web\"><a href=\"https://example.com\">A result</a>\
             <div class=\"generic-snippet\">Some ordinary snippet text.</div></div></body></html>"
        ));
    }

    /// Brave's real interstitial is ~85 KB — far past any plausible size
    /// guard — so an unambiguous phrase has to match regardless of size.
    /// Missing it meant no cooldown and a 15s render timeout burned on every
    /// attempt, the same pathology that let Mojeek waste 150 first-choice
    /// attempts.
    #[test]
    fn a_large_challenge_page_is_still_a_challenge() {
        let brave_sized = format!(
            "<html><body>Brave Search. Verifying you're not a bot. Quick check before you \
             continue searching.{}</body></html>",
            "x".repeat(85_000)
        );
        assert!(looks_like_bot_challenge(&brave_sized));
    }

    /// The words that also live in healthy markup: measured on 2026-08-17,
    /// Brave's SERP contains "captcha" and Bing's contains "turnstile". Those
    /// must not convict a full-size page, or a genuine zero-result query — or a
    /// parser broken by a markup change — reads as a bot wall, cooling the
    /// engine down and hiding the real cause behind a wrong diagnosis.
    #[test]
    fn a_full_size_serp_is_never_a_challenge_however_it_reads() {
        for needle in ["captcha", "turnstile", "enable javascript"] {
            let page = format!(
                "<html><body>{}<div class=\"result\">real result</div>{}</body></html>",
                needle,
                "x".repeat(MAX_CHALLENGE_PAGE_BYTES)
            );
            assert!(
                !looks_like_bot_challenge(&page),
                "full-size page containing {:?} must not read as a challenge",
                needle
            );
        }
    }

    /// The two real interstitials sit far below the guard (5.5 KB and 10.3 KB
    /// as served), and the smallest real SERP measured — DuckDuckGo's HTML
    /// endpoint — is ~33 KB, so the threshold separates the populations rather
    /// than splitting one of them.
    #[test]
    fn challenge_size_guard_has_headroom_over_real_interstitials() {
        let mojeek_sized = format!(
            "<html><body>JavaScript is required to complete this challenge{}</body></html>",
            "x".repeat(5_500)
        );
        assert!(looks_like_bot_challenge(&mojeek_sized));
        let startpage_sized = format!(
            "<html><body>Verifying your request... anubis{}</body></html>",
            "x".repeat(10_332)
        );
        assert!(looks_like_bot_challenge(&startpage_sized));
    }

    #[test]
    fn parse_yahoo_extracts_clean_title_url_and_snippet() {
        // Mirrors Yahoo's real markup: a `div.algo` container, a redirect link
        // carrying the real URL in `RU=`, a breadcrumb div (favicon + site name)
        // that must NOT be mistaken for the title, the clean title in `h3.title`,
        // and the snippet in `div.compText`.
        let html = r##"
            <li class="first"><div class="dd fst algo algo-sr relsrch Sr">
              <div class="compTitle">
                <a class="d-ib" data-matarget="algo" target="_blank"
                   href="https://r.search.yahoo.com/_ylt=Aaa;_ylu=Bbb/RV=2/RE=1/RO=10/RU=https%3a%2f%2fgo.dev%2fdoc%2ftutorial%2fgenerics/RK=2/RS=ccc-">
                  <div class="d-ib p-abs t-0 l-0">
                    <span class="d-ib va-mid"><span class="fc-141414 d-b">The Go Programming Language</span>https://go.dev &rsaquo; doc</span>
                  </div>
                  <h3 class="title"><span class="d-b">Tutorial: Getting started with generics</span></h3>
                </a>
              </div>
              <div class="compText aAbs"><p class="fc-dustygray">This <b>tutorial</b> introduces generics in Go.</p></div>
            </div></li>
        "##;
        let results = parse_yahoo_html(html).expect("parse ok");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Tutorial: Getting started with generics");
        assert_eq!(results[0].url, "https://go.dev/doc/tutorial/generics");
        assert!(results[0].snippet.contains("introduces generics"));
        // The breadcrumb/site-name must not leak into the title.
        assert!(!results[0].title.contains("go.dev"));
    }

    /// The shape Yahoo serves to a real browser: its own JS rewrites the
    /// `r.search.yahoo.com` redirects into direct destinations. Keying only on
    /// the redirect host meant browser mode parsed a full 419 KB SERP into
    /// zero results and then burned its whole 15s timeout waiting for more.
    #[test]
    fn parse_yahoo_reads_the_rendered_shape_with_direct_links() {
        let html = r##"
            <li class="first"><div class="dd fst algo algo-sr relsrch Sr">
              <div class="compTitle">
                <a class="d-ib" href="https://tokio.rs/tokio/tutorial/async">
                  <h3 class="title"><span class="d-b">Async in depth | Tokio</span></h3>
                </a>
              </div>
              <div class="compText aAbs"><p>Tokio is an asynchronous runtime.</p></div>
            </div></li>
        "##;
        let results = parse_yahoo_html(html).expect("parse ok");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].url, "https://tokio.rs/tokio/tutorial/async");
        assert_eq!(results[0].title, "Async in depth | Tokio");
    }

    /// Yahoo's own navigation must not be mistaken for the result when no
    /// destination link is present.
    #[test]
    fn parse_yahoo_ignores_yahoo_internal_links() {
        let html = r##"
            <div class="algo">
              <a href="https://search.yahoo.com/search?p=more">More results</a>
              <h3 class="title">A title with no destination</h3>
            </div>
        "##;
        assert!(parse_yahoo_html(html).expect("parse ok").is_empty());
    }

    #[test]
    fn parse_yahoo_handles_empty_input() {
        let results = parse_yahoo_html("<html><body>nothing</body></html>").expect("parse ok");
        assert!(results.is_empty());
    }

    /// Mirrors Bing's live markup: organic results in `li.b_algo`, the title
    /// anchor pointing at a `ck/a` tracking URL with the real destination
    /// base64url-encoded (unpadded) after `u=a1`, and the snippet in
    /// `.b_caption p`. The second item is an ad wrapper, which must be ignored.
    #[test]
    fn parse_bing_decodes_tracking_links_and_skips_ads() {
        // base64url of "https://tokio.rs/", unpadded exactly as Bing sends it.
        let html = r##"
            <html><body><ol id="b_results">
            <li class="b_algo">
              <h2><a href="https://www.bing.com/ck/a?!&p=abc&u=a1aHR0cHM6Ly90b2tpby5ycy8&ntb=1">Tokio — An asynchronous Rust runtime</a></h2>
              <div class="b_caption"><p>Tokio is an asynchronous runtime for the Rust programming language.</p></div>
            </li>
            <li class="b_ad"><h2><a href="https://example.com/ad">An advert</a></h2></li>
            </ol></body></html>
        "##;
        let results = parse_bing_html(html).expect("parse ok");
        assert_eq!(results.len(), 1, "ads must not be collected");
        assert_eq!(results[0].url, "https://tokio.rs/");
        assert!(results[0].title.starts_with("Tokio"));
        assert!(results[0].snippet.contains("asynchronous runtime"));
    }

    /// A result whose link can't be decoded is dropped rather than reported
    /// with a bing.com tracking URL — those reach the model as citations.
    #[test]
    fn parse_bing_drops_results_it_cannot_resolve() {
        let html = r##"
            <html><body><ol id="b_results">
            <li class="b_algo"><h2><a href="https://www.bing.com/ck/a?!&p=abc&ntb=1">No destination</a></h2></li>
            </ol></body></html>
        "##;
        assert!(parse_bing_html(html).expect("parse ok").is_empty());
    }

    #[test]
    fn bing_redirect_decode() {
        // Unpadded base64url, as served.
        assert_eq!(
            decode_bing_redirect("https://www.bing.com/ck/a?!&p=x&u=a1aHR0cHM6Ly9lbi53aWtpcGVkaWEub3JnL3dpa2kvVG9reW8&ntb=1")
                .as_deref(),
            Some("https://en.wikipedia.org/wiki/Tokyo")
        );
        // Not a redirect link at all.
        assert_eq!(decode_bing_redirect("https://example.com/page"), None);
        // Payload that decodes to something that isn't a URL.
        assert_eq!(
            decode_bing_redirect("https://www.bing.com/ck/a?u=a1bm90YXVybA"),
            None
        );
    }

    #[test]
    fn parse_bing_handles_empty_input() {
        assert!(parse_bing_html("<html><body>nothing here</body></html>")
            .expect("parse ok")
            .is_empty());
    }

    #[test]
    fn yahoo_redirect_decode() {
        assert_eq!(
            decode_yahoo_redirect(
                "https://r.search.yahoo.com/_ylt=x/RV=2/RU=https%3a%2f%2fexample.com%2fpage/RK=2/RS=y"
            ),
            Some("https://example.com/page".to_string())
        );
        assert_eq!(
            decode_yahoo_redirect("https://r.search.yahoo.com/no-ru-here"),
            None
        );
    }
}
