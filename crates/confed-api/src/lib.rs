//! The Confluence client contract confed is built on.
//!
//! [`ConfluenceClient`] is the contract. `confed-cloud` implements it over REST v2
//! and `confed-dc` over REST v1; this crate holds what they share — the types,
//! errors and [`Http`] transport, the REST v1 wire formats (Cloud uses some of
//! them too), and [`MockClient`], a stateful in-memory server for tests.
//! Capability differences are reported through [`types::Capabilities`] rather
//! than by branching on the flavor.

pub mod admin;
pub mod client;
pub mod error;
pub mod http;
/// A stateful in-memory Confluence for tests, behind the `mock` feature: it is
/// not part of the published API, and release builds do not compile it.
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

/// Guess the flavor from the base URL. Callers should still confirm with a probe
/// (see [`detect_flavor`]) unless the user passed `--flavor`.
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

/// Probe the server to decide which API flavor it speaks.
///
/// Tries the URL heuristic first, then a cheap unauthenticated-ish probe of each
/// API root. Auth failures still identify the flavor: a 401 from `/rest/api/space`
/// means the endpoint exists.
///
/// # Errors
///
/// Returns an error when the server cannot be reached, or neither flavor's API answers
/// there.
pub async fn detect_flavor(base_url: &str, auth: Auth) -> ApiResult<Flavor> {
    if let Some(flavor) = guess_flavor(base_url) {
        return Ok(flavor);
    }
    let http = Http::new(base_url, auth, 2)?;
    // Cloud answers under /wiki, Data Center at the context root (SPEC-0001#s9)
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
