//! The JSON that Confluence sends, and what both flavors need to read it. For the client crates,
//! which turn these formats into [`crate::types`].

/// The REST v1 formats, and the v1 calls both flavors make.
pub mod v1;

use crate::error::ApiResult;
use crate::types::SpaceRefusal;
use serde::Deserialize;
use std::fmt;
use url::Url;

/// An id that arrives as a JSON string on some endpoints and as a number on others.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Id {
    /// Sent as a string.
    Str(String),
    /// Sent as a number.
    Num(i64),
}

impl Id {
    /// The id as text, however it was sent.
    #[must_use]
    pub fn as_string(&self) -> String {
        match self {
            Id::Str(s) => s.clone(),
            Id::Num(n) => n.to_string(),
        }
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Id::Str(s) => f.write_str(s),
            Id::Num(n) => write!(f, "{n}"),
        }
    }
}

/// The full address of a link from a server's answer, which can be absolute, or relative to the
/// site with or without the context path (`/wiki`, `/confluence`).
///
/// # Errors
///
/// [`ApiError::Url`](crate::ApiError::Url) when the link is not a valid address.
pub fn resolve_under_base(base: &Url, link: &str) -> ApiResult<Url> {
    if link.starts_with("http://") || link.starts_with("https://") {
        return Ok(Url::parse(link)?);
    }
    let joined = base.join(link)?;
    let prefix = base.path().trim_end_matches('/');
    if prefix.is_empty() || joined.path().starts_with(prefix) {
        return Ok(joined);
    }
    // Attachment and search links can lack the context path (SPEC-0002#s7)
    Ok(base.join(link.trim_start_matches('/'))?)
}

/// The text of a search hit without the marks CQL search puts around matched terms.
#[must_use]
pub fn strip_highlight_markers(s: &str) -> String {
    s.replace("@@@hl@@@", "").replace("@@@endhl@@@", "")
}

/// The space key in a search hit's container address: `/spaces/DOCS` on Cloud, `/display/DOCS` on
/// Data Center.
#[must_use]
pub fn display_url_space(url: &str) -> Option<String> {
    let mut segments = url.split('/').filter(|s| !s.is_empty());
    let first = segments.next()?;
    if !matches!(first, "spaces" | "display") {
        return None;
    }
    segments
        .next()
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

/// What a refusal to create a space says, in the server's words.
pub fn server_message(body: &str) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return body.trim().chars().take(400).collect();
    };
    let listed: Vec<String> = value["data"]["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(value["errors"].as_array().into_iter().flatten())
        .filter_map(|e| {
            e["message"]["translation"]
                .as_str()
                .or_else(|| e["message"].as_str())
                .or_else(|| e["title"].as_str())
                .or_else(|| e["detail"].as_str())
        })
        .map(str::to_string)
        .collect();
    if !listed.is_empty() {
        return listed.join("; ");
    }
    value["message"]
        .as_str()
        .map_or_else(|| body.trim().chars().take(400).collect(), str::to_string)
}

/// Why a server refused to create a space, or `None` for a reason confed has no name for, which the
/// caller reports as the server put it.
#[must_use]
pub fn space_refusal(status: u16, body: &str) -> Option<SpaceRefusal> {
    let said = server_message(body).to_ascii_lowercase();
    let unauthorized = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["data"]["authorized"].as_bool())
        == Some(false);
    match status {
        403 => Some(SpaceRefusal::NoPermission),
        409 => Some(SpaceRefusal::KeyTaken),
        400 if unauthorized || said.contains("permission") => Some(SpaceRefusal::NoPermission),
        400 if ["already exist", "exists", "taken", "in use", "not unique"]
            .iter()
            .any(|w| said.contains(w)) =>
        {
            Some(SpaceRefusal::KeyTaken)
        }
        400 if said.contains("key") => Some(SpaceRefusal::InvalidKey),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn absolute_links_pass_through() {
        let u = resolve_under_base(
            &base("https://acme.atlassian.net/wiki/"),
            "https://cdn.test/x",
        )
        .unwrap();
        assert_eq!(u.as_str(), "https://cdn.test/x");
    }

    #[test]
    fn cursor_links_that_carry_the_context_path_resolve_against_the_origin() {
        let u = resolve_under_base(
            &base("https://acme.atlassian.net/wiki/"),
            "/wiki/api/v2/pages?cursor=abc",
        )
        .unwrap();
        assert_eq!(
            u.as_str(),
            "https://acme.atlassian.net/wiki/api/v2/pages?cursor=abc"
        );
    }

    #[test]
    fn links_missing_the_context_path_are_re_anchored() {
        let u = resolve_under_base(
            &base("https://acme.atlassian.net/wiki/"),
            "/download/attachments/1/f.png?version=2",
        )
        .unwrap();
        assert_eq!(
            u.as_str(),
            "https://acme.atlassian.net/wiki/download/attachments/1/f.png?version=2"
        );

        let dc = resolve_under_base(
            &base("https://wiki.corp/confluence/"),
            "/download/attachments/1/f.png",
        )
        .unwrap();
        assert_eq!(
            dc.as_str(),
            "https://wiki.corp/confluence/download/attachments/1/f.png"
        );
    }

    #[test]
    fn a_root_context_never_re_anchors() {
        let u = resolve_under_base(&base("https://wiki.corp/"), "/download/x.png").unwrap();
        assert_eq!(u.as_str(), "https://wiki.corp/download/x.png");
    }

    #[test]
    fn relative_links_resolve_under_the_base() {
        let u = resolve_under_base(
            &base("https://wiki.corp/confluence/"),
            "rest/api/space?start=25",
        )
        .unwrap();
        assert_eq!(
            u.as_str(),
            "https://wiki.corp/confluence/rest/api/space?start=25"
        );
    }

    #[test]
    fn ids_coerce_from_either_json_type() {
        let s: Id = serde_json::from_str("\"131009\"").unwrap();
        let n: Id = serde_json::from_str("131009").unwrap();
        assert_eq!(s.as_string(), "131009");
        assert_eq!(n.as_string(), "131009");
    }

    #[test]
    fn highlight_markers_are_stripped() {
        assert_eq!(
            strip_highlight_markers("the @@@hl@@@onboarding@@@endhl@@@ guide"),
            "the onboarding guide"
        );
    }

    #[test]
    fn space_keys_come_from_container_urls_of_either_flavor() {
        assert_eq!(display_url_space("/spaces/DOCS"), Some("DOCS".into()));
        assert_eq!(display_url_space("/display/OPS"), Some("OPS".into()));
        assert_eq!(display_url_space("/pages/1"), None);
        assert_eq!(display_url_space(""), None);
    }

    #[test]
    fn refusals_are_read_from_status_and_message() {
        let dc = |m: &str| {
            format!(
                r#"{{"statusCode":400,"data":{{"authorized":true,"valid":false,
                "errors":[{{"message":{{"translation":"{m}","args":[]}}}}]}},
                "message":"com.atlassian.confluence.api.service.exceptions.BadRequestException"}}"#
            )
        };
        assert_eq!(
            space_refusal(400, &dc("A space with key DOCS already exists")),
            Some(SpaceRefusal::KeyTaken)
        );
        assert_eq!(
            space_refusal(400, &dc("Invalid space key")),
            Some(SpaceRefusal::InvalidKey)
        );
        assert_eq!(space_refusal(403, "{}"), Some(SpaceRefusal::NoPermission));
        assert_eq!(space_refusal(409, "{}"), Some(SpaceRefusal::KeyTaken));
        assert_eq!(space_refusal(400, &dc("Space name is too long")), None);
        assert_eq!(
            server_message(&dc("Invalid space key")),
            "Invalid space key"
        );
        let unauthorized =
            r#"{"statusCode":400,"data":{"authorized":false,"valid":false,"errors":[]}}"#;
        assert_eq!(
            space_refusal(400, unauthorized),
            Some(SpaceRefusal::NoPermission)
        );
    }
}
