use confed_api::{ApiResult, Auth, Http, RetryPolicy, Timeouts};
use std::time::Duration;
use wiremock::MockServer;

pub(crate) fn client(server: &MockServer) -> ApiResult<Http> {
    Ok(Http::new(&server.uri(), Auth::None, 4)?.with_policy(RetryPolicy::immediate()))
}

pub(crate) async fn requests_to(server: &MockServer, route: &str) -> Option<usize> {
    let received = server.received_requests().await?;
    Some(received.iter().filter(|r| r.url.path() == route).count())
}

pub(crate) fn short_timeouts() -> Timeouts {
    Timeouts {
        request: Duration::from_millis(300),
        stall: Duration::from_secs(5),
        after_upload: Duration::from_secs(5),
    }
}
