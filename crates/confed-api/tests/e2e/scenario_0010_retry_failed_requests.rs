use crate::stub_server::{client, requests_to};
use confed_api::{ApiError, Auth, Http, RetryPolicy};
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn a_gateway_error_is_retried_only_for_requests_safe_to_repeat() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/rest/api/content"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/content"))
        .respond_with(ResponseTemplate::new(504))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/content"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
        .mount(&server)
        .await;

    let http = client(&server).unwrap();
    let err = http
        .post_json::<_, Value>("rest/api/content", &json!({ "title": "Team Handbook" }))
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Network { .. }), "{err:?}");
    assert_eq!(
        requests_to(&server, "/rest/api/content").await.unwrap(),
        1,
        "the create was sent once"
    );

    let read: Value = http.get_json("rest/api/content", &[]).await.unwrap();
    assert_eq!(read, json!({ "ok": true }));
    assert_eq!(
        requests_to(&server, "/rest/api/content").await.unwrap(),
        3,
        "the read was retried"
    );
}

#[tokio::test]
async fn a_delete_retried_after_a_gateway_error_and_found_gone_succeeded() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/rest/api/content/1001"))
        .respond_with(ResponseTemplate::new(504))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/rest/api/content/1001"))
        .respond_with(ResponseTemplate::new(404).set_body_string("no such page"))
        .mount(&server)
        .await;
    client(&server)
        .unwrap()
        .delete("rest/api/content/1001")
        .await
        .expect("deleted by the first attempt");

    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .respond_with(ResponseTemplate::new(404).set_body_string("no such page"))
        .mount(&server)
        .await;
    let err = client(&server)
        .unwrap()
        .delete("rest/api/content/1001")
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "{err:?}");
}

#[tokio::test]
async fn a_rate_limited_create_is_sent_again() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/rest/api/content"))
        .respond_with(ResponseTemplate::new(429))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/rest/api/content"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "1001" })))
        .mount(&server)
        .await;

    let created: Value = client(&server)
        .unwrap()
        .post_json("rest/api/content", &json!({ "title": "Onboarding" }))
        .await
        .unwrap();
    assert_eq!(created["id"], "1001");
}

#[tokio::test]
async fn a_network_error_keeps_its_source() {
    let http = Http::new("http://127.0.0.1:1", Auth::None, 1)
        .unwrap()
        .with_policy(RetryPolicy {
            max_attempts: 1,
            ..RetryPolicy::immediate()
        });
    let err = http
        .get_json::<Value>("rest/api/space", &[])
        .await
        .unwrap_err();
    let ApiError::Network { message, source } = &err else {
        panic!("{err:?}")
    };
    assert!(message.contains("could not connect"), "{message}");
    assert!(source.is_some(), "the reqwest error is kept");
    assert!(std::error::Error::source(&err).is_some());
}
