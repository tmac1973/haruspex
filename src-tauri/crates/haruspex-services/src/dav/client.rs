//! The WebDAV request layer: PROPFIND, REPORT, and enough XML to read a
//! multistatus response.
//!
//! Shared by CalDAV here and CardDAV in Phase 11 — the verbs and the response
//! shape are identical, only the properties and the report body differ.
//!
//! # Why quick-xml and not the scraper already in the tree
//!
//! `scraper` is an HTML parser. DAV is XML with meaningful namespaces, where
//! `<C:calendar-home-set>` and `<D:href>` mean different things depending on
//! what `C:` and `D:` were bound to. An HTML parser reads that as tag soup and
//! would answer confidently and wrongly.
//!
//! Namespaces are handled by matching on the **local name** rather than the
//! prefix. Servers bind `DAV:` to `d:`, `D:`, or a default namespace, and
//! Nextcloud, Fastmail and iCloud all make different choices; keying on the
//! prefix works against one server and fails against the next.

use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::redirect::Policy;
use reqwest::Url;
use std::sync::Mutex;

use super::account::DavAccount;
use super::REQUEST_TIMEOUT;
use crate::proxy::{apply_proxy, ProxyConfig};
use crate::sync_util::LockExt;

/// One `<response>` from a multistatus document: the href it describes and the
/// properties that came back for it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DavResponse {
    pub href: String,
    /// Property local-name → text content. Flattened deliberately: DAV
    /// properties nest arbitrarily, and every property this integration reads
    /// is either text or a single nested href.
    pub props: std::collections::BTreeMap<String, String>,
    /// `resourcetype` children, by local name — `collection`, `calendar`,
    /// `addressbook`. How you tell a calendar from the folder holding it.
    pub resource_types: Vec<String>,
    /// `supported-calendar-component-set` children — `VEVENT`, `VTODO`.
    pub components: Vec<String>,
}

/// Sends requests with the account's password, and only to servers it may go
/// to: the ones the user typed (the address, Calendar URL, Contacts URL), and
/// the ones a trusted server named over HTTPS while saying where the
/// collections are ([`DavClient::trust_named`]). Anything else is refused
/// before it is sent, since a listing is only text and can name any host.
pub struct DavClient {
    http: reqwest::Client,
    auth: String,
    /// Where the password may go, by host. An `https` entry never allows
    /// `http`.
    trusted: Mutex<Vec<Url>>,
}

/// The most redirects one request follows.
const MAX_REDIRECTS: usize = 5;

impl DavClient {
    pub fn new(account: &DavAccount, proxy: Option<&ProxyConfig>) -> Result<Self, String> {
        let http = apply_proxy(
            reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                // Discovery is a chain of redirects by design: /.well-known/caldav
                // is specified to redirect, often more than once. Never from
                // HTTPS to HTTP, where anyone on the way could pick the next hop.
                .redirect(Policy::custom(|attempt| {
                    let downgrade = attempt.url().scheme() != "https"
                        && attempt
                            .previous()
                            .last()
                            .is_some_and(|from| from.scheme() == "https");
                    if downgrade {
                        attempt.stop()
                    } else {
                        Policy::limited(MAX_REDIRECTS).redirect(attempt)
                    }
                })),
            proxy,
        )?
        .build()
        .map_err(|e| format!("could not create an HTTP client: {e}"))?;
        Ok(Self {
            http,
            auth: account.auth_header(),
            trusted: Mutex::new(super::discovery::typed_urls(account)),
        })
    }

    /// `answered_by` said a collection, or the way to one, is at `named`.
    /// Trusted when both are HTTPS: the answer came from a server that is
    /// already trusted, and nobody on the way could have written it.
    pub fn trust_named(&self, answered_by: &str, named: &str) {
        let (Ok(by), Ok(named)) = (Url::parse(answered_by), Url::parse(named)) else {
            return;
        };
        if by.scheme() == "https" && named.scheme() == "https" && self.may_send(&by).is_ok() {
            self.trusted.lock_or_recover().push(named);
        }
    }

    /// Whether the password may go to `url`, or why not.
    fn may_send(&self, url: &Url) -> Result<(), String> {
        let trusted = self.trusted.lock_or_recover();
        let mut same_host = trusted
            .iter()
            .filter(|t| t.host_str() == url.host_str())
            .peekable();
        let host = url.host_str().unwrap_or("this address");
        if same_host.peek().is_none() {
            return Err(format!(
                "{host} is not the server you entered, so your password was not sent there. \
                 If it is the right one, enter its address under 'Calendar URL' or 'Contacts URL'."
            ));
        }
        if url.scheme() != "https" && !same_host.any(|t| t.scheme() == url.scheme()) {
            return Err(format!(
                "{host} gave an address without HTTPS, so your password was not sent there."
            ));
        }
        Ok(())
    }

    /// Send one request; the URL that answered it, after any redirects, and
    /// what it said.
    async fn send(
        &self,
        method: &'static [u8],
        url: &str,
        depth: &str,
        body: &str,
    ) -> Result<(String, String), String> {
        let target =
            Url::parse(url).map_err(|_| format!("{} is not a web address", sanitize_url(url)))?;
        self.may_send(&target)?;
        let response = self
            .http
            .request(
                reqwest::Method::from_bytes(method).expect("a valid method"),
                target,
            )
            .header("Authorization", &self.auth)
            .header("Depth", depth)
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(body.to_string())
            .send()
            .await
            .map_err(|e| describe_transport_error(url, e))?;
        let status = response.status();
        let answered_by = response.url().to_string();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(describe_status(url, status.as_u16(), &text));
        }
        // An answer cut short is a failure, not an empty calendar.
        let text = response
            .text()
            .await
            .map_err(|e| describe_transport_error(url, e))?;
        // Following a redirect drops the password when the host changes, but
        // what the new host lists is asked for with it.
        self.trust_named(url, &answered_by);
        Ok((answered_by, text))
    }

    /// A PROPFIND for the named properties.
    ///
    /// `depth` is `"0"` for the resource itself and `"1"` for its children —
    /// the only two values any of this needs, and the two every server
    /// supports. Infinite depth is widely refused and never required here.
    pub async fn propfind(
        &self,
        url: &str,
        depth: &str,
        body: &str,
    ) -> Result<Vec<DavResponse>, String> {
        let (_, text) = self.send(b"PROPFIND", url, depth, body).await?;
        Ok(parse_multistatus(&text))
    }

    /// The URL that answered a PROPFIND, and its raw body.
    ///
    /// For discovery, where the paths in an answer belong to the server that
    /// gave it, and `supported-calendar-component-set` needs the document
    /// parsed twice: that property carries its values as attributes on empty
    /// elements, which the flattened response shape drops. Reading one
    /// document twice is cheaper than asking the server twice.
    pub async fn propfind_raw(
        &self,
        url: &str,
        depth: &str,
        body: &str,
    ) -> Result<(String, String), String> {
        self.send(b"PROPFIND", url, depth, body).await
    }

    /// A calendar-query or addressbook-query REPORT.
    pub async fn report(
        &self,
        url: &str,
        depth: &str,
        body: &str,
    ) -> Result<Vec<DavResponse>, String> {
        let (_, text) = self.send(b"REPORT", url, depth, body).await?;
        Ok(parse_multistatus(&text))
    }

    /// Follow `/.well-known/...`, which is specified to redirect.
    ///
    /// Returns the URL that answered, whether that was the original or one it
    /// was redirected to.
    pub async fn resolve_well_known(&self, url: &str) -> Option<String> {
        self.send(b"PROPFIND", url, "0", PRINCIPAL_BODY)
            .await
            .ok()
            .map(|(answered_by, _)| answered_by)
    }
}

/// `url` with any userinfo, query string, or fragment stripped so error
/// messages never echo embedded credentials or query tokens.
fn sanitize_url(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(mut u) => {
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.set_query(None);
            u.set_fragment(None);
            u.to_string()
        }
        Err(_) => crate::text_util::redact_secrets(&crate::text_util::strip_url_queries(url), &[]),
    }
}

/// A failure that never reached the server, worded for someone who has just
/// typed a server address into a settings form.
fn describe_transport_error(url: &str, e: reqwest::Error) -> String {
    let safe_url = sanitize_url(url);
    if e.is_timeout() {
        format!("{safe_url} did not respond in time")
    } else if e.is_connect() {
        format!(
            "could not connect to {safe_url}: check the address and that the server is reachable"
        )
    } else {
        let err = crate::text_util::redact_secrets(&e.without_url().to_string(), &[]);
        format!("request to {safe_url} failed: {err}")
    }
}

/// A failure the server chose, named rather than dumped.
///
/// 401 is by far the most common and has one cause worth stating; the rest
/// carry the body, truncated and redacted, because a DAV error body is
/// occasionally the only thing that explains a misconfiguration.
fn describe_status(url: &str, status: u16, body: &str) -> String {
    let safe_url = sanitize_url(url);
    let known = crate::secrets::known_values();
    let detail = crate::text_util::redact_secrets(
        &crate::text_util::upstream_message(&strip_markup(body), 300),
        &known,
    );
    match status {
        // A 403 with something to say is usually not about the password —
        // Google's "this API is not enabled for the project" is one — so its
        // own words beat a guess.
        403 if !detail.is_empty() => format!("{safe_url} refused access (HTTP 403): {detail}"),
        401 | 403 => format!(
            "{safe_url} rejected the username or password. \
             Most servers need an app password rather than your account password."
        ),
        404 => format!("{safe_url} was not found on this server"),
        _ => {
            let detail = crate::text_util::redact_secrets(
                &crate::text_util::upstream_message(body, 300),
                &known,
            );
            if detail.is_empty() {
                format!("{safe_url} returned HTTP {status}")
            } else {
                format!("{safe_url} returned HTTP {status}: {detail}")
            }
        }
    }
}

/// An error body as one readable line: tags dropped, whitespace collapsed.
/// An empty DAV `<error/>` element reads as nothing.
fn strip_markup(body: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for c in body.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// PROPFIND body asking who the authenticated user is.
pub const PRINCIPAL_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-principal/></d:prop></d:propfind>"#;

/// Parse a `multistatus` document into one entry per `<response>`.
///
/// Deliberately tolerant. A server that returns a 404 propstat alongside a 200
/// one, or that nests properties deeper than expected, should still yield what
/// it did answer — a strict parser here turns one unexpected property into a
/// calendar that cannot be listed.
pub fn parse_multistatus(xml: &str) -> Vec<DavResponse> {
    let mut reader = Reader::from_str(xml);
    // Text is NOT trimmed by the reader. `calendar-data` and `address-data`
    // carry a whole iCalendar or vCard document as character data, and an
    // escaped `&` in it — "Bob & Alice sync", "Smith & Jones" — splits that
    // document into several text events with an entity between them. Trimming
    // each piece would eat the spaces around the ampersand; values are trimmed
    // once, whole, when the response closes.
    reader.config_mut().trim_text(false);

    let mut responses: Vec<DavResponse> = Vec::new();
    let mut current: Option<DavResponse> = None;
    // The element stack, by local name, so a value can be attributed to the
    // property that contains it however deeply it nests.
    let mut stack: Vec<String> = Vec::new();
    let mut in_resource_type = false;
    let mut in_href_prop: Option<String> = None;
    // Whether the response's own href has been read. A response has exactly
    // one, and properties further down contain hrefs of their own.
    let mut href_done = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = local_name(e.name().into_inner());
                match name.as_str() {
                    "response" => {
                        current = Some(DavResponse::default());
                        href_done = false;
                    }
                    "resourcetype" => in_resource_type = true,
                    // These properties carry their value as a nested <href>
                    // rather than as text.
                    "current-user-principal" | "calendar-home-set" | "addressbook-home-set" => {
                        in_href_prop = Some(name.clone())
                    }
                    _ => {}
                }
                stack.push(name);
            }
            Ok(Event::Empty(e)) => {
                let name = local_name(e.name().into_inner());
                if in_resource_type {
                    if let Some(r) = current.as_mut() {
                        r.resource_types.push(name);
                    }
                }
            }
            Ok(Event::Text(e)) => {
                let text = e.xml10_content().into_owned();
                append_text(&mut current, &stack, &in_href_prop, href_done, &text);
            }
            // Some servers wrap calendar data in CDATA instead of escaping it.
            Ok(Event::CData(e)) => {
                let text = e.xml10_content().into_owned();
                append_text(&mut current, &stack, &in_href_prop, href_done, &text);
            }
            // `&amp;` and friends arrive as their own event, splitting the text
            // around them. Without this arm the value stops at the first
            // ampersand — which, for a calendar or an address book, means
            // losing everything after the first entry with an "&" in it.
            Ok(Event::GeneralRef(e)) => {
                let resolved = match e.resolve_char_ref() {
                    Ok(Some(c)) => c.to_string(),
                    // A named entity: the five XML predefined ones are all that
                    // may legally appear without a DTD.
                    _ => match quick_xml::escape::resolve_predefined_entity(&e.into_inner()) {
                        Some(text) => text.to_string(),
                        None => continue,
                    },
                };
                append_text(&mut current, &stack, &in_href_prop, href_done, &resolved);
            }
            Ok(Event::End(e)) => {
                let name = local_name(e.name().into_inner());
                if name == "resourcetype" {
                    in_resource_type = false;
                }
                if in_href_prop.as_deref() == Some(name.as_str()) {
                    in_href_prop = None;
                }
                if name == "href" && in_href_prop.is_none() && !href_done {
                    href_done = true;
                }
                if name == "response" {
                    if let Some(mut r) = current.take() {
                        // Trimmed once, whole, now that no more of it can
                        // arrive. Empty properties — a 404 propstat's — are
                        // dropped so they do not shadow a real value.
                        r.href = r.href.trim().to_string();
                        r.props.retain(|_, v| {
                            *v = v.trim().to_string();
                            !v.is_empty()
                        });
                        responses.push(r);
                    }
                }
                stack.pop();
            }
            Ok(Event::Eof) => break,
            // A malformed document yields what was read before the break
            // rather than nothing: a server that appends junk should not cost
            // the user their calendar list.
            Err(_) => break,
            _ => {}
        }
    }
    responses
}

/// Add a run of character data to whatever element is currently open.
///
/// Called for both text and resolved entity references, so a value split by an
/// `&amp;` is reassembled rather than truncated.
fn append_text(
    current: &mut Option<DavResponse>,
    stack: &[String],
    in_href_prop: &Option<String>,
    href_done: bool,
    text: &str,
) {
    let Some(name) = stack.last() else { return };
    let Some(r) = current.as_mut() else { return };
    match name.as_str() {
        // An <href> means different things depending on where it sits: the
        // response's own path, or the value of a property like
        // calendar-home-set.
        "href" => match in_href_prop {
            Some(prop) => r.props.entry(prop.clone()).or_default().push_str(text),
            None if !href_done => r.href.push_str(text),
            None => {}
        },
        "comp" => {}
        _ => r.props.entry(name.clone()).or_default().push_str(text),
    }
}

/// Component names from `supported-calendar-component-set`, which carries them
/// as attributes on empty `<comp>` elements rather than as text.
pub fn parse_supported_components(xml: &str) -> Vec<Vec<String>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut all = Vec::new();
    let mut current: Vec<String> = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if local_name(e.name().into_inner()) == "response" => {
                current = Vec::new();
            }
            Ok(Event::Empty(e)) | Ok(Event::Start(e))
                if local_name(e.name().into_inner()) == "comp" =>
            {
                if let Some(name) = e
                    .attributes()
                    .flatten()
                    .find(|a| local_name(a.key.into_inner()) == "name")
                {
                    current.push(name.value.to_string());
                }
            }
            Ok(Event::End(e)) if local_name(e.name().into_inner()) == "response" => {
                all.push(std::mem::take(&mut current));
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    all
}

/// The part of a qualified name after the prefix.
///
/// Servers bind `DAV:` to `d:`, `D:` or a default namespace, and match on the
/// prefix works against one server and fails against the next.
fn local_name(raw: impl AsRef<[u8]>) -> String {
    let name = String::from_utf8_lossy(raw.as_ref()).into_owned();
    name.rsplit(':')
        .next()
        .unwrap_or(&name)
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_escaped_ampersand_does_not_truncate_the_data_it_sits_in() {
        // The bug this guards: quick-xml reports `&amp;` as its own event,
        // splitting the character data around it. Keeping only the first piece
        // silently loses every contact after the first "Smith & Jones" — and
        // every event after the first "Bob & Alice sync".
        let xml = concat!(
            r#"<multistatus xmlns="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav">"#,
            "<response><href>/a.vcf</href><propstat><prop><c:address-data>",
            "BEGIN:VCARD\nFN:Smith &amp; Jones\nORG:A &amp; B Ltd\nEND:VCARD\n",
            "</c:address-data></prop></propstat></response></multistatus>"
        );
        let responses = parse_multistatus(xml);
        let data = responses[0]
            .props
            .get("address-data")
            .expect("address-data");
        assert!(data.contains("FN:Smith & Jones"), "got {data:?}");
        assert!(data.contains("ORG:A & B Ltd"), "got {data:?}");
        assert!(data.ends_with("END:VCARD"), "got {data:?}");
    }

    #[test]
    fn data_in_a_cdata_section_is_read_as_written() {
        let xml = concat!(
            r#"<multistatus xmlns="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">"#,
            "<response><href>/a.ics</href><propstat><prop><c:calendar-data>\n",
            "<![CDATA[BEGIN:VCALENDAR\nX:Smith & <Jones> &amp;\nEND:VCALENDAR]]>\n",
            "</c:calendar-data></prop></propstat></response></multistatus>"
        );
        assert_eq!(
            parse_multistatus(xml)[0]
                .props
                .get("calendar-data")
                .unwrap(),
            "BEGIN:VCALENDAR\nX:Smith & <Jones> &amp;\nEND:VCALENDAR"
        );
    }

    /// A client for an account whose address and Calendar URL are these.
    fn client(address: &str, calendar_url: Option<&str>) -> DavClient {
        let account = serde_json::from_value(serde_json::json!({
            "id": "a", "label": "Work", "enabled": true, "address": address,
            "username": "u", "password": "test", "calendarUrl": calendar_url
        }))
        .unwrap();
        DavClient::new(&account, None).unwrap()
    }

    fn may_send(client: &DavClient, url: &str) -> bool {
        client.may_send(&Url::parse(url).unwrap()).is_ok()
    }

    #[test]
    fn the_password_goes_to_the_servers_the_user_typed() {
        let c = client("me@example.com", Some("http://nas.lan:5000/cal/"));
        assert!(may_send(&c, "https://example.com/dav/"));
        assert!(may_send(&c, "https://example.com:8443/dav/"));
        assert!(may_send(&c, "http://nas.lan:5000/cal/work/"));
        assert!(may_send(&c, "https://nas.lan/cal/work/"));
        // Not in the clear when the user's address was HTTPS, nor anywhere else.
        assert!(!may_send(&c, "http://example.com/dav/"));
        assert!(!may_send(&c, "https://dav.example.com/"));
        assert!(!may_send(&c, "https://example.com.other.test/"));
    }

    #[test]
    fn a_server_named_over_https_is_trusted_and_can_name_the_next() {
        let c = client("me@example.com", None);
        c.trust_named("https://example.com/", "https://p1.provider.test/home/");
        assert!(may_send(&c, "https://p1.provider.test/home/work/"));
        assert!(!may_send(&c, "http://p1.provider.test/home/work/"));
        c.trust_named(
            "https://p1.provider.test/home/",
            "https://p2.provider.test/",
        );
        assert!(may_send(&c, "https://p2.provider.test/"));
    }

    #[test]
    fn a_server_named_without_https_or_by_a_stranger_is_not_trusted() {
        let c = client("http://nas.lan", Some("https://cal.example.com/"));
        c.trust_named("http://nas.lan/", "https://other.test/");
        c.trust_named("https://cal.example.com/", "http://plain.test/");
        c.trust_named("https://stranger.test/", "https://friend.test/");
        for url in [
            "https://other.test/",
            "http://plain.test/",
            "https://stranger.test/",
            "https://friend.test/",
        ] {
            assert!(!may_send(&c, url), "{url}");
        }
    }

    #[tokio::test]
    async fn a_refusal_says_where_and_what_to_do() {
        let error = client("me@example.com", None)
            .report("https://other.test/cal/?token=abc", "1", "")
            .await
            .unwrap_err();
        assert!(error.starts_with("other.test is not the server"), "{error}");
        assert!(error.contains("Calendar URL"), "{error}");
        assert!(!error.contains("abc"), "{error}");
    }

    #[test]
    fn the_spaces_around_an_entity_survive() {
        // The reason the reader no longer trims each text event: trimming the
        // pieces either side of the entity would join them as "Smith&Jones".
        let xml = concat!(
            r#"<multistatus xmlns="DAV:"><response><href>/c/</href>"#,
            "<propstat><prop><displayname>Smith &amp; Jones</displayname>",
            "</prop></propstat></response></multistatus>"
        );
        assert_eq!(
            parse_multistatus(xml)[0].props.get("displayname").unwrap(),
            "Smith & Jones"
        );
    }

    #[test]
    fn a_numeric_character_reference_is_resolved_too() {
        // Servers escape newlines inside calendar data as &#13;.
        let xml = concat!(
            r#"<multistatus xmlns="DAV:"><response><href>/c/</href>"#,
            "<propstat><prop><displayname>a&#38;b</displayname>",
            "</prop></propstat></response></multistatus>"
        );
        assert_eq!(
            parse_multistatus(xml)[0].props.get("displayname").unwrap(),
            "a&b"
        );
    }

    #[test]
    fn an_empty_property_does_not_shadow_the_real_one() {
        // Servers answer a multiget with a 200 propstat and a 404 propstat, and
        // the empty element in the second must not blank the first.
        let xml = concat!(
            r#"<multistatus xmlns="DAV:"><response><href>/c/</href>"#,
            "<propstat><prop><displayname>Home</displayname></prop>",
            "<status>HTTP/1.1 200 OK</status></propstat>",
            "<propstat><prop><getctag/></prop>",
            "<status>HTTP/1.1 404 Not Found</status></propstat>",
            "</response></multistatus>"
        );
        let response = &parse_multistatus(xml)[0];
        assert_eq!(response.props.get("displayname").unwrap(), "Home");
        assert!(!response.props.contains_key("getctag"));
    }

    #[test]
    fn the_responses_own_href_is_not_overwritten_by_one_inside_a_property() {
        let xml = concat!(
            r#"<multistatus xmlns="DAV:"><response><href>/principals/tim/</href>"#,
            "<propstat><prop><current-user-principal><href>/principals/other/</href>",
            "</current-user-principal></prop></propstat></response></multistatus>"
        );
        let response = &parse_multistatus(xml)[0];
        assert_eq!(response.href, "/principals/tim/");
        assert_eq!(
            response.props.get("current-user-principal").unwrap(),
            "/principals/other/"
        );
    }

    /// A Nextcloud-shaped principal response: lowercase `d:` prefix.
    const NEXTCLOUD_PRINCIPAL: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response>
    <d:href>/remote.php/dav/</d:href>
    <d:propstat>
      <d:prop><d:current-user-principal><d:href>/remote.php/dav/principals/users/tim/</d:href></d:current-user-principal></d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#;

    /// Fastmail-shaped: uppercase `D:` prefix, different namespace prefixes.
    const FASTMAIL_HOME_SET: &str = r#"<?xml version="1.0"?>
<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:response>
    <D:href>/dav/principals/user/me@fastmail.com/</D:href>
    <D:propstat>
      <D:prop><C:calendar-home-set><D:href>/dav/calendars/user/me@fastmail.com/</D:href></C:calendar-home-set></D:prop>
      <D:status>HTTP/1.1 200 OK</D:status>
    </D:propstat>
  </D:response>
</D:multistatus>"#;

    /// iCloud-shaped: a default DAV namespace with no prefix at all.
    const ICLOUD_COLLECTIONS: &str = r#"<?xml version="1.0"?>
<multistatus xmlns="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav" xmlns:ic="http://apple.com/ns/ical/">
  <response>
    <href>/123/calendars/home/</href>
    <propstat>
      <prop>
        <displayname>Home</displayname>
        <resourcetype><collection/><cal:calendar/></resourcetype>
        <ic:calendar-color>#FF2968</ic:calendar-color>
        <getctag>HwoQEgwAAAh4AAAAAA==</getctag>
      </prop>
      <status>HTTP/1.1 200 OK</status>
    </propstat>
  </response>
  <response>
    <href>/123/calendars/</href>
    <propstat>
      <prop>
        <displayname>Calendars</displayname>
        <resourcetype><collection/></resourcetype>
      </prop>
      <status>HTTP/1.1 200 OK</status>
    </propstat>
  </response>
</multistatus>"#;

    #[test]
    fn a_lowercase_dav_prefix_parses() {
        let responses = parse_multistatus(NEXTCLOUD_PRINCIPAL);
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0].href, "/remote.php/dav/");
        assert_eq!(
            responses[0]
                .props
                .get("current-user-principal")
                .map(String::as_str),
            Some("/remote.php/dav/principals/users/tim/")
        );
    }

    #[test]
    fn an_uppercase_prefix_parses_the_same_way() {
        // Servers bind DAV: to whatever they like. Keying on the prefix works
        // against one server and fails against the next.
        let responses = parse_multistatus(FASTMAIL_HOME_SET);
        assert_eq!(
            responses[0]
                .props
                .get("calendar-home-set")
                .map(String::as_str),
            Some("/dav/calendars/user/me@fastmail.com/")
        );
    }

    #[test]
    fn a_default_namespace_with_no_prefix_parses_too() {
        let responses = parse_multistatus(ICLOUD_COLLECTIONS);
        assert_eq!(responses.len(), 2);
        assert_eq!(
            responses[0].props.get("displayname").map(String::as_str),
            Some("Home")
        );
    }

    #[test]
    fn a_calendar_is_distinguishable_from_the_folder_holding_it() {
        // Both are collections. Only one is a calendar, and listing the folder
        // as a calendar produces an empty calendar the user cannot explain.
        let responses = parse_multistatus(ICLOUD_COLLECTIONS);
        assert!(responses[0]
            .resource_types
            .contains(&"calendar".to_string()));
        assert!(responses[0]
            .resource_types
            .contains(&"collection".to_string()));
        assert!(!responses[1]
            .resource_types
            .contains(&"calendar".to_string()));
    }

    #[test]
    fn the_responses_own_href_is_not_confused_with_a_property_href() {
        // Both are <href>. Which one it is depends on what contains it.
        let responses = parse_multistatus(FASTMAIL_HOME_SET);
        assert_eq!(responses[0].href, "/dav/principals/user/me@fastmail.com/");
        assert_ne!(
            responses[0]
                .props
                .get("calendar-home-set")
                .map(String::as_str),
            Some(responses[0].href.as_str())
        );
    }

    #[test]
    fn extra_properties_are_carried_rather_than_dropped() {
        let responses = parse_multistatus(ICLOUD_COLLECTIONS);
        assert_eq!(
            responses[0].props.get("calendar-color").map(String::as_str),
            Some("#FF2968")
        );
        assert!(responses[0].props.contains_key("getctag"));
    }

    #[test]
    fn supported_components_come_from_attributes_not_text() {
        let xml = r#"<multistatus xmlns="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
          <response><href>/c/</href><propstat><prop>
            <c:supported-calendar-component-set><c:comp name="VEVENT"/><c:comp name="VTODO"/></c:supported-calendar-component-set>
          </prop></propstat></response>
        </multistatus>"#;
        assert_eq!(
            parse_supported_components(xml),
            vec![vec!["VEVENT".to_string(), "VTODO".to_string()]]
        );
    }

    #[test]
    fn a_truncated_document_yields_what_was_read_rather_than_nothing() {
        // A server that appends junk, or a connection cut mid-stream, should
        // not cost the user their whole calendar list.
        let truncated = &ICLOUD_COLLECTIONS[..ICLOUD_COLLECTIONS.len() / 2];
        let _ = parse_multistatus(truncated);
        let with_junk = format!("{ICLOUD_COLLECTIONS}<<<not xml");
        assert_eq!(parse_multistatus(&with_junk).len(), 2);
    }

    #[test]
    fn an_empty_or_unrelated_document_yields_nothing() {
        assert!(parse_multistatus("").is_empty());
        assert!(parse_multistatus("<html><body>hello</body></html>").is_empty());
    }

    /// An unreachable server answers, rather than hanging the tool call that
    /// is waiting on it.
    ///
    /// Port 1 on loopback: nothing listens there, the connection is refused
    /// immediately, and no packet leaves the machine.
    #[tokio::test]
    async fn an_unreachable_server_fails_readably_instead_of_hanging() {
        let account = DavAccount {
            id: "x".into(),
            kind: None,
            label: "Unreachable".into(),
            enabled: true,
            address: "http://127.0.0.1:1".into(),
            username: "u".into(),
            password: "p".into(),
            password_ref: None,
            calendar_url: None,
            contacts_url: None,
            has_calendars: None,
            has_contacts: None,
            secret_owner: None,
        };
        let client = DavClient::new(&account, None).expect("a client");

        let error = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            client.propfind("http://127.0.0.1:1/", "0", PRINCIPAL_BODY),
        )
        .await
        .expect("the request returns rather than hanging")
        .expect_err("nothing is listening");

        // Worded for someone who has just typed an address into a settings
        // form, not for someone reading a stack trace.
        assert!(
            error.contains("127.0.0.1:1"),
            "names what it tried: {error}"
        );
        assert!(
            error.contains("could not connect") || error.contains("did not respond"),
            "got {error}"
        );
    }

    #[test]
    fn an_auth_failure_names_the_app_password_because_that_is_usually_it() {
        let message = describe_status("https://dav.example.com/", 401, "");
        assert!(message.contains("app password"), "got {message}");
        assert!(describe_status("https://x/", 403, "").contains("app password"));
        // An empty DAV error element is still nothing to say.
        assert!(describe_status(
            "https://x/",
            403,
            "<?xml version=\"1.0\"?><D:error xmlns:D=\"DAV:\"/>"
        )
        .contains("app password"));
    }

    #[test]
    fn a_403_that_explains_itself_is_not_blamed_on_the_password() {
        let google = r#"<?xml version="1.0" encoding="UTF-8"?>
<errors xmlns="http://schemas.google.com/g/2005">
 <error><domain>GData</domain><code>accessNotConfigured</code>
  <internalReason>CalDAV API has not been used in project 1 before or it is disabled.</internalReason>
 </error></errors>"#;
        let message = describe_status(
            "https://apidata.googleusercontent.com/caldav/v2/",
            403,
            google,
        );
        assert!(
            message.contains("CalDAV API has not been used"),
            "{message}"
        );
        assert!(!message.contains("app password"), "{message}");
        assert!(!message.contains('<'), "{message}");
    }

    #[test]
    fn other_statuses_carry_the_servers_own_explanation_truncated() {
        let long = "x".repeat(1000);
        let message = describe_status("https://x/", 500, &long);
        assert!(message.contains("HTTP 500"));
        assert!(message.len() < 400, "the body is truncated, not dumped");

        assert_eq!(
            describe_status("https://x/y", 404, ""),
            "https://x/y was not found on this server"
        );
        let scrubbed = describe_status(
            "https://alice:hunter2@dav.example.com/cal?token=abc123",
            500,
            "Authorization: Bearer tok_secret_value_123",
        );
        assert!(!scrubbed.contains("hunter2"), "{scrubbed}");
        assert!(!scrubbed.contains("abc123"), "{scrubbed}");
        assert!(!scrubbed.contains("tok_secret_value_123"), "{scrubbed}");
        assert!(
            scrubbed.contains("https://dav.example.com/cal"),
            "{scrubbed}"
        );
    }
}
