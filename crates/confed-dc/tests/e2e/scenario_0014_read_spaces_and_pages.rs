use crate::instance::client;
use confed_api::{ApiError, BodyFormat, ConfluenceClient, PageId, PageStatus, SpaceId};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn get_space_captures_the_numeric_id_alongside_the_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/space"))
        .and(query_param("spaceKey", "DOCS"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": 500, "key": "DOCS", "name": "Documentation", "type": "global",
                "homepage": { "id": "1000", "type": "page", "title": "Home" }
            }],
            "size": 1, "start": 0, "limit": 1, "_links": {}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let space = client(&server).unwrap().get_space("DOCS").await.unwrap();
    assert_eq!(space.id.key, "DOCS");
    assert_eq!(space.id.numeric.as_deref(), Some("500"));
    assert_eq!(space.name, "Documentation");
    assert_eq!(space.kind.as_deref(), Some("global"));
    assert_eq!(space.homepage_id, Some(PageId::new("1000")));
}

#[tokio::test]
async fn get_space_reports_an_unknown_key_as_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/space"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [], "size": 0 })))
        .mount(&server)
        .await;

    let err = client(&server)
        .unwrap()
        .get_space("NOPE")
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "got {err:?}");
}

#[tokio::test]
async fn list_pages_walks_start_and_limit_and_returns_every_item_once() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content"))
        .and(query_param("spaceKey", "DOCS"))
        .and(query_param("type", "page"))
        .and(query_param("start", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                { "id": "1", "type": "page", "status": "current", "title": "Alpha",
                  "space": { "key": "DOCS" }, "version": { "number": 3 }, "ancestors": [] },
                { "id": "2", "type": "page", "status": "current", "title": "Beta",
                  "space": { "key": "DOCS" }, "version": { "number": 1 },
                  "ancestors": [{ "id": "1", "type": "page" }] }
            ],
            "start": 0, "limit": 2, "size": 2,
            "_links": { "next": "/rest/api/content?spaceKey=DOCS&start=2&limit=2" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content"))
        .and(query_param("start", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                { "id": "3", "type": "page", "status": "archived", "title": "Gamma",
                  "space": { "key": "DOCS" }, "version": { "number": 9 },
                  "ancestors": [{ "id": "1", "type": "page" }, { "id": "2", "type": "page" }] }
            ],
            "start": 2, "limit": 2, "size": 1, "_links": {}
        })))
        .mount(&server)
        .await;

    let pages = client(&server)
        .unwrap()
        .list_pages(&SpaceId::from_key("DOCS"))
        .await
        .unwrap();
    let ids: Vec<&str> = pages.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, vec!["1", "2", "3"], "each item exactly once, in order");
    assert!(pages[0].parent_id.is_none());
    assert_eq!(pages[1].parent_id, Some(PageId::new("1")));
    assert_eq!(
        pages[2].parent_id,
        Some(PageId::new("2")),
        "deepest ancestor wins"
    );
    assert_eq!(pages[2].status, PageStatus::Archived);
    assert!(pages.iter().all(|p| p.space_key == "DOCS"));
}

#[tokio::test]
async fn an_empty_collection_yields_no_items_and_stops_immediately() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [], "start": 0, "limit": 100, "size": 0, "_links": {}
        })))
        .expect(1)
        .mount(&server)
        .await;

    assert!(client(&server)
        .unwrap()
        .list_pages(&SpaceId::from_key("DOCS"))
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn get_page_parses_body_version_parent_and_labels() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001"))
        .and(query_param(
            "expand",
            "body.storage,version,ancestors,metadata.labels,space",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1001", "type": "page", "status": "current", "title": "Onboarding",
            "space": { "id": 500, "key": "DOCS", "name": "Documentation" },
            "version": { "number": 7, "when": "2026-02-02T00:00:00Z",
                         "by": { "displayName": "Alice Ng" }, "message": "tweak" },
            "ancestors": [{ "id": "1", "type": "page" }, { "id": "900", "type": "page" }],
            "body": { "storage": { "value": "<p>Welcome</p>", "representation": "storage" } },
            "metadata": { "labels": { "results": [
                { "name": "guide", "prefix": "global" }, { "name": "hr", "prefix": "global" }
            ] } },
            "history": { "createdDate": "2026-01-01T00:00:00Z" }
        })))
        .mount(&server)
        .await;

    let page = client(&server)
        .unwrap()
        .get_page(&PageId::new("1001"), BodyFormat::Storage)
        .await
        .unwrap();
    assert_eq!(page.body_storage, "<p>Welcome</p>");
    assert_eq!(page.summary.version, 7);
    assert_eq!(page.summary.parent_id, Some(PageId::new("900")));
    assert_eq!(page.summary.labels.unwrap_or_default(), vec!["guide", "hr"]);
    assert_eq!(page.summary.space_key, "DOCS");
    assert_eq!(page.summary.author.as_deref(), Some("Alice Ng"));
    assert_eq!(
        page.summary.created_at.as_deref(),
        Some("2026-01-01T00:00:00Z")
    );
    assert_eq!(
        page.summary.updated_at.as_deref(),
        Some("2026-02-02T00:00:00Z")
    );
}

#[tokio::test]
async fn a_page_summary_is_read_without_its_body() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001"))
        .and(query_param(
            "expand",
            "version,ancestors,metadata.labels,space",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1001", "type": "page", "status": "current", "title": "Onboarding",
            "space": { "key": "ENG" }, "version": { "number": 4 }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let summary = client(&server)
        .unwrap()
        .get_page_summary(&PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(summary.space_key, "ENG");
    assert_eq!(summary.version, 4);
}

#[tokio::test]
async fn search_passes_cql_through_and_builds_browser_urls() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/search"))
        .and(query_param("cql", "text ~ \"onboarding\""))
        .and(query_param("limit", "25"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "content": { "id": "1001", "type": "page", "title": "Onboarding" },
                "title": "@@@hl@@@Onboarding@@@endhl@@@",
                "excerpt": "your @@@hl@@@first week@@@endhl@@@",
                "url": "/display/DOCS/Onboarding",
                "resultGlobalContainer": { "title": "Documentation", "displayUrl": "/display/DOCS" }
            }],
            "size": 1, "limit": 25, "start": 0, "totalSize": 1, "_links": {}
        })))
        .mount(&server)
        .await;

    let hits = client(&server)
        .unwrap()
        .search_cql("text ~ \"onboarding\"", 25)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page_id, PageId::new("1001"));
    assert_eq!(hits[0].title, "Onboarding");
    assert_eq!(hits[0].space_key.as_deref(), Some("DOCS"));
    assert_eq!(hits[0].excerpt.as_deref(), Some("your first week"));
    assert_eq!(
        hits[0].url,
        format!("{}/confluence/display/DOCS/Onboarding", server.uri())
    );
}

#[tokio::test]
async fn list_spaces_respects_a_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/space"))
        .and(query_param("limit", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                { "id": 500, "key": "DOCS", "name": "Documentation" },
                { "id": 501, "key": "OPS", "name": "Operations" }
            ],
            "size": 2, "start": 0, "limit": 2, "_links": {}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let spaces = client(&server).unwrap().list_spaces(Some(2)).await.unwrap();
    assert_eq!(spaces.len(), 2);
    assert_eq!(spaces[1].id.key, "OPS");
    assert_eq!(spaces[1].id.numeric.as_deref(), Some("501"));
}

#[tokio::test]
async fn restrictions_operations_and_archived_spaces_are_read() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(
            "/confluence/rest/api/content/1002/restriction/byOperation",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "read": { "operation": "read", "restrictions": {
                "user": { "results": [{ "type": "known", "username": "alice" }], "size": 1 },
                "group": { "results": [], "size": 0 } } },
            "update": { "operation": "update", "restrictions": {
                "user": { "results": [], "size": 0 }, "group": { "results": [], "size": 0 } } }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1002"))
        .and(query_param("expand", "operations"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1002", "operations": [
                { "operation": "read", "targetType": "page" },
                { "operation": "update", "targetType": "page" }
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/space"))
        .and(query_param("status", "archived"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "id": 9, "key": "OLD", "name": "Old Projects", "type": "global" }],
            "start": 0, "limit": 100, "size": 1, "_links": {}
        })))
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    assert_eq!(
        c.page_restrictions(&PageId::new("1002")).await.unwrap(),
        ["read"]
    );
    assert_eq!(
        c.page_operations(&PageId::new("1002"))
            .await
            .unwrap()
            .unwrap(),
        ["read", "update"]
    );
    let archived = c.list_archived_spaces().await.unwrap();
    assert_eq!(archived[0].id.key, "OLD");
    assert_eq!(archived[0].status.as_deref(), Some("archived"));
}
