use crate::site::client;
use confed_api::{ApiError, Auth, BodyFormat, ConfluenceClient, PageId, SpaceId};
use confed_cloud::CloudClient;
use serde_json::json;
use wiremock::matchers::{header_exists, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn a_cloud_client_spaces_its_requests_by_default() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/user/current"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "accountId": "acc-1", "displayName": "Test User"
        })))
        .mount(&server)
        .await;
    let client = CloudClient::new(&format!("{}/wiki", server.uri()), Auth::None, 4).unwrap();
    let started = std::time::Instant::now();
    let (a, b, c) = tokio::join!(client.whoami(), client.whoami(), client.whoami());
    for result in [a, b, c] {
        result.unwrap();
    }
    assert!(
        started.elapsed() >= 2 * confed_cloud::DEFAULT_REQUEST_INTERVAL,
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn whoami_reads_the_v1_current_user_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/user/current"))
        .and(header_exists("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "accountId": "acc-1",
            "displayName": "Test User",
            "email": "tester@example.com",
        })))
        .expect(1)
        .mount(&server)
        .await;

    let user = client(&server).unwrap().whoami().await.unwrap();
    assert_eq!(user.display_name, "Test User");
    assert_eq!(user.account_id.as_deref(), Some("acc-1"));
    assert_eq!(user.email.as_deref(), Some("tester@example.com"));
}

#[tokio::test]
async fn a_401_maps_to_an_auth_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/user/current"))
        .respond_with(ResponseTemplate::new(401).set_body_string("Basic auth failed"))
        .mount(&server)
        .await;

    let err = client(&server).unwrap().whoami().await.unwrap_err();
    assert!(matches!(err, ApiError::Auth(_)), "got {err:?}");
}

#[tokio::test]
async fn a_bad_token_is_an_auth_error_on_cloud() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/user/current"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "statusCode": 403,
            "message": "Request rejected because caller cannot access Confluence"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces/1001/pages"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({ "errors": [{
                "status": 404, "code": "NOT_FOUND", "title": "Not Found"
            }]})),
        )
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    let err = c.whoami().await.unwrap_err();
    assert!(matches!(err, ApiError::Auth(_)), "got {err:?}");
    let space = SpaceId {
        key: "DOCS".into(),
        numeric: Some("1001".into()),
    };
    let err = c.list_pages(&space).await.unwrap_err();
    assert!(matches!(err, ApiError::Auth(_)), "got {err:?}");
}

#[tokio::test]
async fn a_permission_403_stays_forbidden() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/pages/1001"))
        .respond_with(ResponseTemplate::new(403).set_body_string("not permitted to view"))
        .mount(&server)
        .await;
    let err = client(&server)
        .unwrap()
        .get_page(&PageId::new("1001"), BodyFormat::Storage)
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Forbidden(_)), "got {err:?}");
}

#[tokio::test]
async fn a_404_maps_to_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/pages/404"))
        .respond_with(ResponseTemplate::new(404).set_body_string("no such page"))
        .mount(&server)
        .await;

    let err = client(&server)
        .unwrap()
        .get_page(&PageId::new("404"), BodyFormat::Storage)
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "got {err:?}");
}

#[tokio::test]
async fn a_503_is_retried_and_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/user/current"))
        .respond_with(ResponseTemplate::new(503).set_body_string("try later"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/user/current"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "displayName": "Test User" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let user = client(&server).unwrap().whoami().await.unwrap();
    assert_eq!(user.display_name, "Test User");
}

#[tokio::test]
async fn a_persistent_429_ends_as_rate_limited() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/user/current"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "0")
                .set_body_string("slow down"),
        )
        .expect(3)
        .mount(&server)
        .await;

    let err = client(&server).unwrap().whoami().await.unwrap_err();
    assert!(matches!(err, ApiError::RateLimited(_)), "got {err:?}");
    assert!(err.is_transient());
}

#[tokio::test]
async fn capabilities_advertise_the_cloud_feature_set() {
    let server = MockServer::start().await;
    let c = client(&server).unwrap();
    let caps = c.capabilities();
    assert!(caps.inline_comment_create);
    assert!(caps.comment_resolve);
    assert!(caps.adf);
    assert_eq!(
        c.page_url(&PageId::new("1001"), "DOCS"),
        format!("{}/wiki/spaces/DOCS/pages/1001", server.uri())
    );
}
