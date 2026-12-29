use crate::instance::{client, client_with, mount_manifest};
use confed_api::{ApiError, Auth, BodyFormat, ConfluenceClient, PageId, Secret};
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn whoami_works_with_a_personal_access_token() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user/current"))
        .and(header("authorization", "Bearer pat-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "type": "known", "username": "tester", "userKey": "ff8081",
            "displayName": "Test User", "email": "tester@corp.example"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let user = client(&server).unwrap().whoami().await.unwrap();
    assert_eq!(user.display_name, "Test User");
    assert_eq!(user.username.as_deref(), Some("tester"));
    assert_eq!(user.email.as_deref(), Some("tester@corp.example"));
}

#[tokio::test]
async fn whoami_also_works_with_basic_auth() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user/current"))
        .and(header("authorization", "Basic dGVzdGVyOmh1bnRlcjI="))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "displayName": "Test User" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let auth = Auth::Basic {
        user: "tester".into(),
        secret: Secret::new("hunter2"),
    };
    assert_eq!(
        client_with(&server, auth)
            .unwrap()
            .whoami()
            .await
            .unwrap()
            .display_name,
        "Test User"
    );
}

#[tokio::test]
async fn the_server_version_comes_from_the_applinks_manifest() {
    let server = MockServer::start().await;
    mount_manifest(&server, "9.5.4").await;
    assert_eq!(
        client(&server)
            .unwrap()
            .server_version()
            .await
            .unwrap()
            .as_deref(),
        Some("9.5.4")
    );
}

#[tokio::test]
async fn a_401_maps_to_an_auth_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user/current"))
        .respond_with(ResponseTemplate::new(401).set_body_string("PAT rejected"))
        .mount(&server)
        .await;

    let err = client(&server).unwrap().whoami().await.unwrap_err();
    assert!(matches!(err, ApiError::Auth(_)), "got {err:?}");
}

#[tokio::test]
async fn a_403_is_a_permission_naming_the_page_not_a_bad_credential() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001"))
        .respond_with(ResponseTemplate::new(403).set_body_string("no permission"))
        .mount(&server)
        .await;

    let err = client(&server)
        .unwrap()
        .get_page(&PageId::new("1001"), BodyFormat::Storage)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ApiError::Forbidden(m) if m.contains("1001")),
        "got {err:?}"
    );
}

#[tokio::test]
async fn a_sign_in_page_instead_of_the_api_is_named_as_one() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_string("<!DOCTYPE html><html><body>Sign in</body></html>"),
        )
        .mount(&server)
        .await;

    let err = client(&server)
        .unwrap()
        .get_page(&PageId::new("1001"), BodyFormat::Storage)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("a web page came back"),
        "got {err:?}"
    );
}

#[tokio::test]
async fn a_503_is_retried_and_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user/current"))
        .respond_with(ResponseTemplate::new(503).set_body_string("maintenance"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user/current"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "displayName": "Test User" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    assert_eq!(
        client(&server)
            .unwrap()
            .whoami()
            .await
            .unwrap()
            .display_name,
        "Test User"
    );
}

#[tokio::test]
async fn a_persistent_429_ends_as_rate_limited() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user/current"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "0")
                .set_body_string("busy"),
        )
        .expect(3)
        .mount(&server)
        .await;

    let err = client(&server).unwrap().whoami().await.unwrap_err();
    assert!(matches!(err, ApiError::RateLimited(_)), "got {err:?}");
}

#[tokio::test]
async fn capabilities_advertise_the_data_center_gaps() {
    let server = MockServer::start().await;
    let c = client(&server).unwrap();
    assert!(c.capabilities().inline_comment_create);
    assert!(c.capabilities().comment_resolve);
    assert!(!c.capabilities().adf);
    assert_eq!(
        c.page_url(&PageId::new("1001"), "DOCS"),
        format!(
            "{}/confluence/pages/viewpage.action?pageId=1001",
            server.uri()
        )
    );
}
