//! The two ways Confluence splits a listing into pages, with one collector each: by cursor on
//! Cloud's v2 endpoints, by offset on the v1 endpoints of both flavors.

use crate::error::{ApiError, ApiResult};
use crate::http::Http;
use crate::wire::resolve_under_base;
use serde::de::DeserializeOwned;
use serde::Deserialize;

// A listing cut short is an error, never a shorter list (ADR-0021#d38)
const MAX_REQUESTS: usize = 10_000;

/// The `_links` of an answer.
#[derive(Debug, Default, Deserialize)]
pub struct Links {
    /// Where the next page of a listing is, or `None` on the last one.
    #[serde(default)]
    pub next: Option<String>,
    /// The site address that relative links start from, when the server sends one.
    #[serde(default)]
    pub base: Option<String>,
}

/// One page of a cursor listing: `{ "results": [...], "_links": { "next": "…" } }`.
#[derive(Debug, Deserialize)]
pub struct CursorPage<T> {
    /// The items on this page.
    #[serde(default = "Vec::new")]
    pub results: Vec<T>,
    /// Where the next page is.
    #[serde(rename = "_links", default)]
    pub links: Links,
}

impl<T> Default for CursorPage<T> {
    fn default() -> Self {
        Self {
            results: Vec::new(),
            links: Links::default(),
        }
    }
}

/// One page of an offset listing: `{ "results": [...], "start": 0, "limit": 25, "_links": {...} }`.
#[derive(Debug, Deserialize)]
pub struct OffsetPage<T> {
    /// The items on this page.
    #[serde(default = "Vec::new")]
    pub results: Vec<T>,
    /// Whether there is a next page.
    #[serde(rename = "_links", default)]
    pub links: Links,
}

/// Every item of a cursor listing, as Cloud's v2 endpoints give one. `query` goes with the first
/// request only, since each `next` link repeats it. `limit` caps the items returned.
///
/// # Errors
///
/// Any failure of a request, and [`ApiError::Server`] when the listing does not end or repeats a
/// page, so that part of a list is never taken for all of it.
pub async fn collect_cursor<T: DeserializeOwned>(
    http: &Http,
    path: &str,
    query: &[(&str, String)],
    limit: Option<usize>,
) -> ApiResult<Vec<T>> {
    collect_cursor_within(http, path, query, limit, MAX_REQUESTS).await
}

async fn collect_cursor_within<T: DeserializeOwned>(
    http: &Http,
    path: &str,
    query: &[(&str, String)],
    limit: Option<usize>,
    max_requests: usize,
) -> ApiResult<Vec<T>> {
    let mut out: Vec<T> = Vec::new();
    let mut page: CursorPage<T> = http.get_json(path, query).await?;
    let mut followed: std::collections::HashSet<String> = std::collections::HashSet::new();
    for _ in 0..max_requests {
        out.append(&mut page.results);
        if limit.is_some_and(|l| out.len() >= l) {
            if let Some(l) = limit {
                out.truncate(l);
            }
            return Ok(out);
        }
        let Some(next) = page.links.next.take() else {
            return Ok(out);
        };
        let mut url = resolve_under_base(http.base_url(), &next)?;
        // A next link on another host is followed on the base's (ADR-0021#d34)
        if !http.same_origin(&url) {
            tracing::debug!(target: "confed::http", next = %url, "next page link on another host; following it on the base");
            let tail = match url.query() {
                Some(q) => format!("{}?{q}", url.path()),
                None => url.path().to_string(),
            };
            url = resolve_under_base(http.base_url(), &tail)?;
        }
        if !followed.insert(url.to_string()) {
            return Err(ApiError::Server {
                status: 200,
                body: format!("{path}: the server handed out the same next page twice ({url})"),
            });
        }
        page = http.get_json(url.as_str(), &[]).await?;
    }
    Err(cut_short(path, max_requests))
}

fn cut_short(path: &str, max_requests: usize) -> ApiError {
    ApiError::Server {
        status: 200,
        body: format!("{path}: still more after {max_requests} requests; the list is not complete"),
    }
}

/// Every item of an offset listing, as the v1 endpoints give one, asking for `page_size` at a time.
/// `limit` caps the items returned.
///
/// # Errors
///
/// Any failure of a request, and [`ApiError::Server`] when the listing does not end, so that part
/// of a list is never taken for all of it.
pub async fn collect_offset<T: DeserializeOwned>(
    http: &Http,
    path: &str,
    query: &[(&str, String)],
    page_size: usize,
    limit: Option<usize>,
) -> ApiResult<Vec<T>> {
    collect_offset_within(http, path, query, page_size, limit, MAX_REQUESTS).await
}

async fn collect_offset_within<T: DeserializeOwned>(
    http: &Http,
    path: &str,
    query: &[(&str, String)],
    page_size: usize,
    limit: Option<usize>,
    max_requests: usize,
) -> ApiResult<Vec<T>> {
    let page_size = page_size.max(1);
    let mut out: Vec<T> = Vec::new();
    let mut start = 0usize;
    let mut complete = false;
    for _ in 0..max_requests {
        let want = limit.map_or(page_size, |l| (l - out.len()).min(page_size));
        let mut q: Vec<(&str, String)> = query.to_vec();
        q.push(("start", start.to_string()));
        q.push(("limit", want.to_string()));

        let mut page: OffsetPage<T> = http.get_json(path, &q).await?;
        let got = page.results.len();
        out.append(&mut page.results);
        start += got;

        if limit.is_some_and(|l| out.len() >= l) {
            complete = true;
            break;
        }
        // A short page without a next link ends a v1 listing (SPEC-0003#s5)
        if got == 0 || (got < want && page.links.next.is_none()) {
            complete = true;
            break;
        }
    }
    if !complete {
        return Err(cut_short(path, max_requests));
    }
    if let Some(l) = limit {
        out.truncate(l);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::http::Auth;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    #[tokio::test]
    async fn a_listing_that_never_ends_is_an_error_not_a_list() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(|req: &Request| {
                let n: u64 = req
                    .url
                    .query_pairs()
                    .find(|(k, _)| k == "cursor")
                    .and_then(|(_, v)| v.parse().ok())
                    .unwrap_or(0);
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "results": [n],
                    "_links": { "next": format!("/pages?cursor={}", n + 1) }
                }))
            })
            .mount(&server)
            .await;
        let http = Http::new(&server.uri(), Auth::None, 1).unwrap();
        let err = collect_cursor_within::<u64>(&http, "pages", &[], None, 5)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not complete"), "{err}");
    }

    #[tokio::test]
    async fn a_repeated_cursor_is_named_for_what_it_is() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "results": [1], "_links": { "next": "/pages?cursor=same" }
            })))
            .mount(&server)
            .await;
        let http = Http::new(&server.uri(), Auth::None, 1).unwrap();
        let err = collect_cursor::<u64>(&http, "pages", &[], None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("same next page twice"), "{err}");
    }

    #[tokio::test]
    async fn an_offset_listing_that_never_ends_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "results": [1, 2], "_links": { "next": "/more" }
            })))
            .mount(&server)
            .await;
        let http = Http::new(&server.uri(), Auth::None, 1).unwrap();
        let err = collect_offset_within::<u64>(&http, "items", &[], 2, None, 4)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not complete"), "{err}");
    }

    #[test]
    fn a_missing_results_array_decodes_as_empty() {
        let p: CursorPage<String> = serde_json::from_str("{}").unwrap();
        assert_eq!(p.results, [""; 0]);
        assert!(p.links.next.is_none());

        let p: OffsetPage<String> = serde_json::from_str("{\"size\":0}").unwrap();
        assert_eq!(p.results, [""; 0]);
    }

    #[test]
    fn cursor_links_are_read_from_underscore_links() {
        let p: CursorPage<serde_json::Value> = serde_json::from_str(
            r#"{"results":[1,2],"_links":{"next":"/wiki/api/v2/pages?cursor=x","base":"b"}}"#,
        )
        .unwrap();
        assert_eq!(p.results.len(), 2);
        assert_eq!(p.links.next.as_deref(), Some("/wiki/api/v2/pages?cursor=x"));
    }
}
