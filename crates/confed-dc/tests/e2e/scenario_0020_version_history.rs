use crate::instance::client;
use confed_api::{ApiError, ConfluenceClient, PageId};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

#[tokio::test]
async fn version_history_and_page_at_version() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                { "number": 3, "when": "2026-03-03T00:00:00Z",
                  "by": { "displayName": "Alice Ng" }, "message": "third" },
                { "number": 2, "when": "2026-02-02T00:00:00Z",
                  "by": { "displayName": "Bob Lee" }, "message": "" }
            ],
            "size": 2, "_links": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001"))
        .and(query_param("version", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1001", "type": "page", "title": "Onboarding",
            "space": { "key": "DOCS" },
            "version": { "number": 2, "when": "2026-02-02T00:00:00Z",
                         "by": { "displayName": "Bob Lee" } },
            "body": { "storage": { "value": "<p>Old</p>" } }
        })))
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    let versions = c.get_page_versions(&PageId::new("1001"), 10).await.unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].number, 3);
    assert_eq!(versions[0].author.as_deref(), Some("Alice Ng"));
    assert_eq!(
        versions[1].message, None,
        "empty messages normalize to None"
    );

    let old = c
        .get_page_at_version(&PageId::new("1001"), 2)
        .await
        .unwrap();
    assert_eq!(old.body_storage, "<p>Old</p>");
    assert_eq!(old.summary.version, 2);
    assert_eq!(old.summary.space_key, "DOCS");
}

#[tokio::test]
async fn version_history_without_the_version_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001"))
        .and(query_param("expand", "version"))
        .and(|req: &Request| !req.url.query().unwrap_or("").contains("historical"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1001", "type": "page",
            "version": { "number": 3, "when": "2026-03-03T00:00:00Z", "by": { "displayName": "Alice Ng" } }
        })))
        .mount(&server)
        .await;
    for (n, who) in [(2, "Bob Lee"), (1, "Carol")] {
        Mock::given(method("GET"))
            .and(path("/confluence/rest/api/content/1001"))
            .and(query_param("status", "historical"))
            .and(query_param("version", n.to_string()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "1001", "type": "page",
                "version": { "number": n, "by": { "displayName": who }, "message": "m" }
            })))
            .mount(&server)
            .await;
    }

    let versions = client(&server)
        .unwrap()
        .get_page_versions(&PageId::new("1001"), 10)
        .await
        .unwrap();
    let numbers: Vec<u32> = versions.iter().map(|v| v.number).collect();
    assert_eq!(numbers, [3, 2, 1]);
    assert_eq!(versions[1].author.as_deref(), Some("Bob Lee"));

    let two = client(&server)
        .unwrap()
        .get_page_versions(&PageId::new("1001"), 2)
        .await
        .unwrap();
    assert_eq!(two.len(), 2, "the limit holds");
}

#[tokio::test]
async fn version_history_from_the_experimental_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/experimental/content/1001/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "number": 2, "by": { "displayName": "Bob Lee" } }, { "number": 1 }],
            "size": 2, "_links": {}
        })))
        .mount(&server)
        .await;
    let versions = client(&server)
        .unwrap()
        .get_page_versions(&PageId::new("1001"), 10)
        .await
        .unwrap();
    assert_eq!(
        versions.iter().map(|v| v.number).collect::<Vec<_>>(),
        [2, 1]
    );
}

#[tokio::test]
async fn version_history_of_a_missing_page_is_not_found() {
    let server = MockServer::start().await;
    let err = client(&server)
        .unwrap()
        .get_page_versions(&PageId::new("404"), 10)
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "{err:?}");
}
