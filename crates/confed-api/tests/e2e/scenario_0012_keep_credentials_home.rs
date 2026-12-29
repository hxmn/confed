use confed_api::paginate::collect_cursor;
use confed_api::{ApiError, Auth, Http, RetryPolicy, Secret};
use serde_json::{json, Value};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn the_credential_never_leaves_the_configured_host() {
    let wiki = MockServer::start().await;
    let other = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/space"))
        .and(query_param("cursor", "2"))
        .and(header("authorization", "Bearer pat-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": ["ENG"] })))
        .mount(&wiki)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/space"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": ["DOCS"],
            "_links": { "next": format!("{}/rest/api/space?cursor=2", other.uri()) }
        })))
        .mount(&wiki)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"file".to_vec()))
        .mount(&other)
        .await;

    let http = Http::new(&wiki.uri(), Auth::Bearer(Secret::new("pat-token")), 4)
        .unwrap()
        .with_policy(RetryPolicy::immediate());

    let spaces: Vec<String> = collect_cursor(&http, "rest/api/space", &[], None)
        .await
        .unwrap();
    assert_eq!(spaces, ["DOCS", "ENG"]);

    let dir = tempfile::tempdir().unwrap();
    let foreign = format!("{}/media/file.png", other.uri());
    http.download_to(&foreign, &dir.path().join("file.png"))
        .await
        .unwrap();

    let at_other = other.received_requests().await.unwrap();
    assert_eq!(at_other.len(), 1, "only the download went there");
    assert!(
        at_other
            .iter()
            .all(|r| !r.headers.contains_key("authorization")),
        "no credential sent to another host"
    );

    let err = http.get_json::<Value>(&foreign, &[]).await.unwrap_err();
    assert!(
        matches!(err, ApiError::Url(_)),
        "an API call elsewhere is refused: {err:?}"
    );
}
