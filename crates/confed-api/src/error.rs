//! Why a call to a Confluence server failed, and how an answer is classified.

use thiserror::Error;

/// What every call to a Confluence server returns.
pub type ApiResult<T> = std::result::Result<T, ApiError>;

/// Why a call to a Confluence server failed. Commands turn each kind into an exit code.
#[derive(Debug, Error)]
pub enum ApiError {
    /// The server refused the credential itself.
    #[error("authentication failed: {0}")]
    Auth(String),

    /// The credential is good, but may not do this: a restricted page, or a missing space
    /// permission.
    #[error("permission denied: {0}")]
    Forbidden(String),

    /// No usable answer came: a connection or TLS failure, a timeout, a gateway that could not
    /// reach Confluence.
    #[error("network error{}", after_colon(message))]
    Network {
        /// What failed, or empty when `source` says it all.
        message: String,
        /// The underlying error.
        #[source]
        source: Option<Box<dyn std::error::Error + Send + Sync>>,
    },

    /// There is no such page, space, attachment, comment or person.
    #[error("not found: {0}")]
    NotFound(String),

    /// Somebody else changed the page first; a pull and a retry fix it.
    #[error("version conflict: {0}")]
    Conflict(String),

    /// The connected server has no API for this operation.
    #[error("unsupported on {flavor}: {operation}")]
    Unsupported {
        /// The flavor's name, as [`Flavor::as_str`](crate::types::Flavor::as_str) gives it.
        flavor: &'static str,
        /// What was asked for, such as "create a space".
        operation: String,
    },

    /// The server still answered 429 after the retries.
    #[error("rate limited: {0}")]
    RateLimited(String),

    /// The server understood the request and refused it as stated, such as an inline comment on
    /// text that does not match the page.
    #[error("{0}")]
    Rejected(String),

    /// The server refused to create a space, for a reason confed can name.
    #[error("{message}")]
    SpaceRefused {
        /// The reason, for a caller that acts on it.
        reason: crate::types::SpaceRefusal,
        /// The reason in words, naming the space key.
        message: String,
    },

    /// Any other failure status, or an answer that cannot be complete.
    #[error("server returned {status}: {body}")]
    Server {
        /// The HTTP status, which is 200 for an answer that cannot be complete.
        status: u16,
        /// The request and the start of what the server said.
        body: String,
    },

    /// The answer is not what the endpoint promises.
    #[error("could not parse response from {context}")]
    Decode {
        /// The request whose answer it was.
        context: String,
        /// Where the JSON does not fit.
        #[source]
        source: serde_json::Error,
    },

    /// The address is malformed, or not one confed sends its credential to.
    #[error("invalid URL: {0}")]
    Url(String),

    /// A local file could not be read or written during a transfer.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl ApiError {
    /// The error for a failure status, judged from the status and the body the server sent.
    /// `context` names the request in the message.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "every caller has the body and no use for it afterwards"
    )]
    #[must_use]
    pub fn from_status(status: u16, body: String, context: &str) -> Self {
        match status {
            401 => ApiError::Auth(format!("{context}: HTTP {status}: {}", truncate(&body))),
            // Cloud says so of a revoked token, not of a permission (SPEC-0002#s2)
            403 if body.contains("caller cannot access Confluence")
                || body.contains("not permitted to use Confluence") =>
            {
                ApiError::Auth(format!("{context}: HTTP {status}: {}", truncate(&body)))
            }
            403 => ApiError::Forbidden(format!("{context}: HTTP {status}: {}", truncate(&body))),
            404 => ApiError::NotFound(format!("{context}: {}", truncate(&body))),
            // A write to deleted content can be a 400, not a 404 (SPEC-0003#s2)
            400 if body.contains("content.doesnt.exist") => {
                ApiError::NotFound(format!("{context}: {}", truncate(&body)))
            }
            // Cloud's answer to an account id nobody has (SPEC-0002#s3)
            400 if body.contains("User not found") || body.contains("No user found") => {
                ApiError::NotFound(format!("{context}: {}", truncate(&body)))
            }
            409 | 400 if is_stale_version(status, &body) => {
                ApiError::Conflict(format!("{context}: {}", truncate(&body)))
            }
            // A gateway's answer is not Confluence's (ADR-0021#d26)
            502..=504 => ApiError::network(format!(
                "{context}: HTTP {status} from a gateway in front of Confluence"
            )),
            429 => ApiError::RateLimited(format!("{context}: {}", truncate(&body))),
            _ => ApiError::Server {
                status,
                body: format!("{context}: {}", truncate(&body)),
            },
        }
    }

    /// A network failure with no underlying error to keep.
    pub fn network(message: impl Into<String>) -> Self {
        ApiError::Network {
            message: message.into(),
            source: None,
        }
    }

    /// An operation that `flavor` has no API for.
    pub fn unsupported(flavor: crate::types::Flavor, operation: impl Into<String>) -> Self {
        ApiError::Unsupported {
            flavor: flavor.as_str(),
            operation: operation.into(),
        }
    }

    /// The message followed by its causes, as the user is shown it.
    #[must_use]
    pub fn full_message(&self) -> String {
        with_causes(self)
    }

    /// Whether trying again later may help.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        matches!(self, ApiError::Network { .. } | ApiError::RateLimited(_))
    }
}

impl From<reqwest::Error> for ApiError {
    fn from(e: reqwest::Error) -> Self {
        let message = if e.is_timeout() {
            "request timed out"
        } else if e.is_connect() {
            "could not connect"
        } else {
            ""
        };
        ApiError::Network {
            message: message.to_string(),
            source: Some(Box::new(e)),
        }
    }
}

/// Whether a refused write says that the version it was based on is stale, the one refusal that a
/// pull and a retry fix.
#[must_use]
pub fn is_stale_version(status: u16, body: &str) -> bool {
    match status {
        409 => true,
        400 => error_messages(body).iter().any(|m| names_stale_version(m)),
        _ => false,
    }
}

// Judged by the server's messages, not by any mention of a version (ADR-0021#d27)
fn names_stale_version(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("version must be incremented")
        || m.contains("current version")
        || (m.contains("version") && (m.contains("stale") || m.contains("conflict")))
}

// Each flavor puts its messages in other fields (SPEC-0002#s4)
fn error_messages(body: &str) -> Vec<String> {
    fn walk(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    match (key.as_str(), value) {
                        (
                            "message" | "title" | "detail" | "translation",
                            serde_json::Value::String(s),
                        ) => out.push(s.clone()),
                        _ => walk(value, out),
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(value) => {
            let mut out = Vec::new();
            walk(&value, &mut out);
            out
        }
        Err(_) => vec![body.to_string()],
    }
}

/// An error's message, followed by each cause beneath it that adds something.
pub fn with_causes(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        let message = c.to_string();
        if !message.is_empty() && !out.contains(&message) {
            out.push_str(": ");
            out.push_str(&message);
        }
        cause = c.source();
    }
    out
}

/// Whether the message of a network failure says that the server's certificate was refused.
#[must_use]
pub fn is_certificate_error(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("certificate") || m.contains("unknownissuer") || m.contains("unknown issuer")
}

impl From<url::ParseError> for ApiError {
    fn from(e: url::ParseError) -> Self {
        ApiError::Url(e.to_string())
    }
}

fn after_colon(message: &str) -> String {
    if message.is_empty() {
        return String::new();
    }
    format!(": {message}")
}

fn truncate(body: &str) -> String {
    const MAX: usize = 400;
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "(the server sent no body)".to_string();
    }
    if is_web_page(trimmed) {
        return describe_web_page(trimmed);
    }
    if trimmed.len() <= MAX {
        return trimmed.to_string();
    }
    let start = (0..=MAX).rev().find_map(|end| trimmed.get(..end));
    format!("{}…", start.unwrap_or_default())
}

fn is_web_page(body: &str) -> bool {
    let starts_with = |tag: &str| {
        body.get(..tag.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(tag))
    };
    starts_with("<!doctype html") || starts_with("<html")
}

fn describe_web_page(page: &str) -> String {
    match page_title(page) {
        Some(title) => format!(
            "a web page (\"{title}\"), not a Confluence answer: check the base URL — on \
             Cloud it ends in /wiki"
        ),
        None => "a web page, not a Confluence answer: check the base URL — on Cloud it \
                 ends in /wiki"
            .to_string(),
    }
}

fn page_title(page: &str) -> Option<String> {
    let lower = page.to_ascii_lowercase();
    let tag = lower.find("<title")?;
    let start = tag + lower.get(tag..)?.find('>')? + 1;
    let end = start + lower.get(start..)?.find("</title>")?;
    let words: Vec<&str> = page.get(start..end)?.split_whitespace().collect();
    (!words.is_empty()).then(|| words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_web_page_is_named_by_its_title() {
        let page = "<!DOCTYPE html><html><head><title>Page not\n found | Atlassian</title>\
                    <script>var x = 1;</script></head><body>…</body></html>";
        let err = ApiError::from_status(404, page.into(), "GET rest/api/user/current");
        let said = err.to_string();
        assert!(said.contains("\"Page not found | Atlassian\""), "{said}");
        assert!(
            said.contains("/wiki") && !said.contains("<script>"),
            "{said}"
        );
    }

    #[test]
    fn an_unknown_cloud_user_is_not_found() {
        for body in [
            r#"{"statusCode":400,"message":"User not found in Confluence database"}"#,
            r#"{"errors":[{"title":"No user found with accountId(s): 557058:x"}]}"#,
        ] {
            let err = ApiError::from_status(400, body.into(), "POST group member");
            assert!(matches!(err, ApiError::NotFound(_)), "{err:?}");
        }
        let err = ApiError::from_status(400, "Bad request".into(), "POST x");
        assert!(
            matches!(err, ApiError::Server { status: 400, .. }),
            "{err:?}"
        );
    }

    #[test]
    fn a_status_decides_the_kind_of_error() {
        assert!(matches!(
            ApiError::from_status(401, "no".into(), "whoami"),
            ApiError::Auth(_)
        ));
        assert!(matches!(
            ApiError::from_status(404, "no".into(), "page"),
            ApiError::NotFound(_)
        ));
        assert!(matches!(
            ApiError::from_status(409, "no".into(), "page"),
            ApiError::Conflict(_)
        ));
        assert!(matches!(
            ApiError::from_status(429, "slow".into(), "page"),
            ApiError::RateLimited(_)
        ));
        assert!(matches!(
            ApiError::from_status(500, "boom".into(), "page"),
            ApiError::Server { status: 500, .. }
        ));
    }

    #[derive(Debug)]
    struct Layer(&'static str, Option<Box<Layer>>);

    impl std::fmt::Display for Layer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }

    impl std::error::Error for Layer {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.1.as_deref().map(|l| l as _)
        }
    }

    #[test]
    fn a_network_error_keeps_its_causes() {
        let e = Layer(
            "error sending request",
            Some(Box::new(Layer(
                "client error (Connect)",
                Some(Box::new(Layer(
                    "invalid peer certificate: UnknownIssuer",
                    None,
                ))),
            ))),
        );
        let message = with_causes(&e);
        assert_eq!(
            message,
            "error sending request: client error (Connect): invalid peer certificate: UnknownIssuer"
        );
        assert!(is_certificate_error(&message));
        assert!(!is_certificate_error(
            "could not connect: connection refused"
        ));
    }

    #[test]
    fn a_stale_version_400_is_classified_as_a_conflict() {
        let stale = r#"{"statusCode":400,"message":"Version must be incremented when updating a page. Current Version is: 5. Version in request: 5"}"#;
        let err = ApiError::from_status(400, stale.into(), "PUT rest/api/content/1001");
        assert!(matches!(err, ApiError::Conflict(_)), "{err:?}");
        let long = format!(
            r#"{{"statusCode":400,"data":{{"padding":"{}"}},"message":"Version must be incremented"}}"#,
            "x".repeat(2000)
        );
        let err = ApiError::from_status(400, long, "PUT rest/api/content/1001");
        assert!(matches!(err, ApiError::Conflict(_)), "{err:?}");
        let other = r#"{"statusCode":400,"message":"Unsupported macro version for macro 'code'"}"#;
        let err = ApiError::from_status(400, other.into(), "PUT rest/api/content/1001");
        assert!(
            matches!(err, ApiError::Server { status: 400, .. }),
            "{err:?}"
        );
        let err = ApiError::from_status(409, "anything".into(), "PUT rest/api/content/1001");
        assert!(matches!(err, ApiError::Conflict(_)), "{err:?}");
    }

    #[test]
    fn only_a_stale_version_is_a_conflict() {
        assert!(is_stale_version(409, "anything"));
        assert!(is_stale_version(
            400,
            r#"{"statusCode":400,"message":"Version must be incremented when updating a page. Current Version is: 5. Version in request: 5"}"#
        ));
        assert!(is_stale_version(
            400,
            r#"{"errors":[{"status":400,"code":"INVALID_REQUEST_PARAMETER","title":"Version number must be greater than the current version"}]}"#
        ));
        assert!(!is_stale_version(
            400,
            r#"{"statusCode":400,"message":"Unsupported macro version for macro 'code'"}"#
        ));
        assert!(!is_stale_version(
            400,
            r#"{"message":"API version 1 is not supported here"}"#
        ));
        assert!(!is_stale_version(
            500,
            r#"{"message":"Version must be incremented"}"#
        ));
    }

    #[test]
    fn long_bodies_are_truncated_on_char_boundaries() {
        let body = "é".repeat(500);
        let e = ApiError::from_status(500, body, "ctx");
        assert!(e.to_string().len() < 600);
    }
}
