use crate::site::{client, mount_space_lookup, space_body};
use confed_api::{BodyFormat, ConfluenceClient, PageId, PageStatus, SpaceId};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn get_space_captures_the_numeric_id_alongside_the_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces"))
        .and(query_param("keys", "DOCS"))
        .respond_with(ResponseTemplate::new(200).set_body_json(space_body()))
        .expect(1)
        .mount(&server)
        .await;

    let client = client(&server).unwrap();
    let space = client.get_space("DOCS").await.unwrap();
    assert_eq!(space.id.key, "DOCS");
    assert_eq!(space.id.numeric.as_deref(), Some("500"));
    assert_eq!(space.name, "Documentation");
    assert_eq!(space.homepage_id.unwrap(), PageId::new("1000"));

    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces/500/pages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [] })))
        .mount(&server)
        .await;
    assert!(client
        .list_pages(&SpaceId::from_key("DOCS"))
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn list_pages_follows_the_cursor_and_returns_every_item_once() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces/500/pages"))
        .and(query_param("status", "current"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                { "id": "1", "title": "Alpha", "status": "current", "spaceId": "500",
                  "version": { "number": 3 } },
                { "id": "2", "title": "Beta", "status": "current", "spaceId": "500",
                  "parentId": "1", "version": { "number": 1 } }
            ],
            "_links": { "next": "/wiki/api/v2/spaces/500/pages?cursor=PAGE2" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces/500/pages"))
        .and(query_param("cursor", "PAGE2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                { "id": "3", "title": "Gamma", "status": "archived", "spaceId": "500",
                  "parentId": "2", "version": { "number": 9 } }
            ],
            "_links": {}
        })))
        .mount(&server)
        .await;

    let space = SpaceId {
        key: "DOCS".into(),
        numeric: Some("500".into()),
    };
    let pages = client(&server).unwrap().list_pages(&space).await.unwrap();

    let ids: Vec<&str> = pages.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, vec!["1", "2", "3"], "each item exactly once, in order");
    assert!(pages.iter().all(|p| p.space_key == "DOCS"));
    assert_eq!(pages[0].version, 3);
    assert_eq!(pages[1].parent_id, Some(PageId::new("1")));
    assert_eq!(pages[2].status, PageStatus::Archived);
}

#[tokio::test]
async fn a_single_page_of_results_makes_exactly_one_request() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "id": "500", "key": "DOCS", "name": "Documentation" }],
            "_links": {}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let spaces = client(&server).unwrap().list_spaces(None).await.unwrap();
    assert_eq!(spaces.len(), 1);
}

#[tokio::test]
async fn get_page_parses_body_version_parent_and_labels() {
    let server = MockServer::start().await;
    mount_space_lookup(&server).await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/pages/1001"))
        .and(query_param("body-format", "storage"))
        .and(query_param("include-labels", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1001",
            "status": "current",
            "title": "Onboarding",
            "spaceId": "500",
            "parentId": "900",
            "createdAt": "2026-01-01T00:00:00Z",
            "version": { "number": 7, "createdAt": "2026-02-02T00:00:00Z", "authorId": "acc-1",
                         "message": "tweak" },
            "body": { "storage": { "value": "<p>Welcome</p>", "representation": "storage" } },
            "labels": { "results": [{ "name": "guide" }, { "name": "hr" }] }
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
    assert_eq!(
        page.summary.space_key, "DOCS",
        "spaceId resolved back to the key"
    );
    assert_eq!(page.summary.title, "Onboarding");
    assert_eq!(
        page.summary.updated_at.as_deref(),
        Some("2026-02-02T00:00:00Z")
    );
}

#[tokio::test]
async fn a_folders_parent_is_read_from_the_folder() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/folders/7001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "7001", "type": "folder", "title": "Archive",
            "parentId": "1001", "parentType": "page"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/folders/7002"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "7002", "type": "folder", "title": "Top", "parentId": null
        })))
        .mount(&server)
        .await;
    let c = client(&server).unwrap();
    assert_eq!(
        c.container_parent("folder", "7001").await.unwrap(),
        Some(("page".to_string(), "1001".to_string()))
    );
    assert_eq!(c.container_parent("folder", "7002").await.unwrap(), None);
}

#[tokio::test]
async fn search_passes_cql_through_to_v1_and_builds_browser_urls() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/search"))
        .and(query_param("cql", "text ~ \"onboarding\""))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "content": { "id": "1001", "type": "page", "title": "Onboarding" },
                "title": "@@@hl@@@Onboarding@@@endhl@@@",
                "excerpt": "your @@@hl@@@first week@@@endhl@@@",
                "url": "/spaces/DOCS/pages/1001/Onboarding",
                "resultGlobalContainer": { "title": "Documentation", "displayUrl": "/spaces/DOCS" }
            }],
            "size": 1, "limit": 25, "start": 0, "_links": {}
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
        format!("{}/wiki/spaces/DOCS/pages/1001/Onboarding", server.uri())
    );
}

#[tokio::test]
async fn version_history_comes_from_v2_and_historical_bodies_from_v1() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/pages/1001/versions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                { "number": 3, "createdAt": "2026-03-03T00:00:00Z", "authorId": "acc-1",
                  "message": "third" },
                { "number": 2, "createdAt": "2026-02-02T00:00:00Z", "authorId": "acc-2",
                  "message": "" }
            ],
            "_links": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/content/1001"))
        .and(query_param("version", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1001", "type": "page", "title": "Onboarding",
            "space": { "key": "DOCS" },
            "version": { "number": 2, "when": "2026-02-02T00:00:00Z",
                         "by": { "displayName": "Alice Ng" } },
            "body": { "storage": { "value": "<p>Old</p>" } }
        })))
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    let versions = c.get_page_versions(&PageId::new("1001"), 10).await.unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].number, 3);
    assert_eq!(versions[0].message.as_deref(), Some("third"));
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
    assert_eq!(old.summary.author.as_deref(), Some("Alice Ng"));
}
