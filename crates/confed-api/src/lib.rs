//! The Confluence client contract confed is built on.
//!
//! `confed-cloud` implements [`ConfluenceClient`] over REST v2 and `confed-dc` over REST v1. This
//! crate holds what they share: the types, the errors, the [`Http`] transport, the REST v1 wire
//! formats, and, behind the `mock` feature, a stateful in-memory server for tests. Differences
//! between the flavors are reported through [`Capabilities`].

pub mod admin;
pub mod client;
pub mod error;
pub mod http;
/// A stateful in-memory Confluence for tests. Not part of the published API: only the `mock`
/// feature compiles it.
#[cfg(any(test, feature = "mock"))]
pub mod mock;
pub mod paginate;
pub mod secret;
pub mod types;
pub mod wire;

pub use admin::AdminClient;
pub use client::ConfluenceClient;
pub use error::{ApiError, ApiResult};
pub use http::{partial_path, Auth, Http, RetryPolicy, Timeouts, WebAnswer, PARTIAL_SUFFIX};
#[cfg(any(test, feature = "mock"))]
pub use mock::MockClient;
pub use secret::Secret;
pub use types::*;

/// The flavor a base URL implies, or `None` when the address does not say. Confirm it with
/// [`detect_flavor`] unless the user named the flavor.
#[must_use]
pub fn guess_flavor(base_url: &str) -> Option<Flavor> {
    let host = url::Url::parse(base_url)
        .ok()?
        .host_str()?
        .to_ascii_lowercase();
    if host.ends_with(".atlassian.net") || host.ends_with(".jira.com") {
        Some(Flavor::Cloud)
    } else {
        None
    }
}

/// Asks the server which API it speaks. A refused credential still tells: the endpoint that refused
/// it exists.
///
/// # Errors
///
/// [`ApiError::Url`] when `base_url` cannot be used, and [`ApiError::Network`] when neither API
/// answers.
pub async fn detect_flavor(base_url: &str, auth: Auth) -> ApiResult<Flavor> {
    if let Some(flavor) = guess_flavor(base_url) {
        return Ok(flavor);
    }
    let http = Http::new(base_url, auth, 2)?;
    for (path, flavor) in [
        ("wiki/api/v2/spaces?limit=1", Flavor::Cloud),
        ("api/v2/spaces?limit=1", Flavor::Cloud),
        ("rest/api/space?limit=1", Flavor::DataCenter),
    ] {
        match http.get_json::<serde_json::Value>(path, &[]).await {
            Ok(_) | Err(ApiError::Auth(_) | ApiError::Forbidden(_)) => return Ok(flavor),
            Err(_) => {}
        }
    }
    Err(ApiError::network(format!(
        "could not determine whether {base_url} is Confluence Cloud or Data Center; pass --flavor"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_hosts_are_recognized_without_a_probe() {
        assert_eq!(
            guess_flavor("https://acme.atlassian.net/wiki"),
            Some(Flavor::Cloud)
        );
        assert_eq!(guess_flavor("https://wiki.corp.example.com"), None);
        assert_eq!(guess_flavor("not a url"), None);
    }
}
