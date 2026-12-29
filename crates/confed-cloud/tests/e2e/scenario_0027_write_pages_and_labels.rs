use crate::site::{client, mount_space_lookup};
use confed_api::{ApiError, ConfluenceClient, NewPage, PageId, PageUpdate, Position, SpaceId};
use serde_json::json;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

#[tokio::test]
async fn update_page_sends_the_version_number_verbatim() {
    let server = MockServer::start().await;
    mount_space_lookup(&server).await;
    Mock::given(method("PUT"))
        .and(path("/wiki/api/v2/pages/1001"))
        .and(body_json(json!({
            "id": "1001",
            "status": "current",
            "title": "Onboarding",
            "version": { "number": 8, "message": "confed push" },
            "body": { "representation": "storage", "value": "<p>New</p>" }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1001", "title": "Onboarding", "status": "current", "spaceId": "500",
            "version": { "number": 8 },
            "body": { "storage": { "value": "<p>New</p>" } }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let update = PageUpdate {
        title: "Onboarding".into(),
        body_storage: Some("<p>New</p>".into()),
        version: 8,
        parent_id: None,
        status: None,
        message: Some("confed push".into()),
    };
    let page = client(&server)
        .unwrap()
        .update_page(&PageId::new("1001"), &update)
        .await
        .unwrap();
    assert_eq!(page.summary.version, 8);
    assert_eq!(page.body_storage, "<p>New</p>");
}

#[tokio::test]
async fn a_stale_update_maps_409_to_conflict() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/wiki/api/v2/pages/1001"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({
            "errors": [{ "title": "Version must be incremented" }]
        })))
        .mount(&server)
        .await;

    let update = PageUpdate {
        title: "Onboarding".into(),
        body_storage: Some("<p>mine</p>".into()),
        version: 5,
        parent_id: None,
        status: None,
        message: None,
    };
    let err = client(&server)
        .unwrap()
        .update_page(&PageId::new("1001"), &update)
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Conflict(_)), "got {err:?}");
}

#[tokio::test]
async fn a_400_that_complains_about_the_version_is_also_a_conflict() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/wiki/api/v2/pages/1001"))
        .respond_with(
            ResponseTemplate::new(400).set_body_string("Version must be incremented by one"),
        )
        .mount(&server)
        .await;

    let update = PageUpdate {
        title: "T".into(),
        body_storage: None,
        version: 2,
        parent_id: None,
        status: None,
        message: None,
    };
    let err = client(&server)
        .unwrap()
        .update_page(&PageId::new("1001"), &update)
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Conflict(_)), "got {err:?}");
}

#[tokio::test]
async fn create_page_posts_the_v2_shape_and_applies_labels_through_v1() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/wiki/api/v2/pages"))
        .and(body_json(json!({
            "spaceId": "500",
            "status": "current",
            "title": "New Page",
            "parentId": "900",
            "body": { "representation": "storage", "value": "<p>Body</p>" }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "2002", "title": "New Page", "status": "current", "spaceId": "500",
            "parentId": "900", "version": { "number": 1 }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/wiki/rest/api/content/2002/label"))
        .and(body_json(json!([{ "name": "draft" }])))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [] })))
        .expect(1)
        .mount(&server)
        .await;
    mount_space_lookup(&server).await;

    let new = NewPage {
        space: SpaceId {
            key: "DOCS".into(),
            numeric: Some("500".into()),
        },
        title: "New Page".into(),
        parent_id: Some(PageId::new("900")),
        body_storage: "<p>Body</p>".into(),
        labels: vec!["draft".into()],
    };
    let page = client(&server).unwrap().create_page(&new).await.unwrap();
    assert_eq!(page.summary.id, PageId::new("2002"));
    assert_eq!(
        page.body_storage, "<p>Body</p>",
        "echoed back when v2 omits the body"
    );
    assert_eq!(page.summary.labels.unwrap_or_default(), vec!["draft"]);
}

#[tokio::test]
async fn a_page_without_a_parent_is_created_at_the_root_level() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/wiki/api/v2/pages"))
        .respond_with(|req: &Request| {
            let root = req
                .url
                .query_pairs()
                .any(|(k, v)| k == "root-level" && v == "true");
            let parent = if root {
                serde_json::Value::Null
            } else {
                json!("100")
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "id": "2003", "title": "Top", "status": "current", "spaceId": "500",
                "parentId": parent, "version": { "number": 1 }
            }))
        })
        .expect(1)
        .mount(&server)
        .await;
    mount_space_lookup(&server).await;
    let new = NewPage {
        space: SpaceId {
            key: "DOCS".into(),
            numeric: Some("500".into()),
        },
        title: "Top".into(),
        parent_id: None,
        body_storage: "<p>Body</p>".into(),
        labels: vec![],
    };
    let page = client(&server).unwrap().create_page(&new).await.unwrap();
    assert_eq!(page.summary.parent_id, None, "a top-level page");
}

#[tokio::test]
async fn delete_and_move_hit_the_expected_endpoints() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/wiki/api/v2/pages/1001"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/wiki/rest/api/content/1001/move/append/900"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "pageId": "1001" })))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    c.delete_page(&PageId::new("1001")).await.unwrap();
    c.move_page(&PageId::new("1001"), &PageId::new("900"), Position::Append)
        .await
        .unwrap();
}

#[tokio::test]
async fn labels_read_from_v2_and_write_through_v1() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/pages/1001/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "name": "guide" }, { "name": "hr" }], "_links": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/wiki/rest/api/content/1001/label"))
        .and(query_param("name", "needs review"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    assert_eq!(
        c.get_labels(&PageId::new("1001")).await.unwrap(),
        vec!["guide", "hr"]
    );
    c.remove_label(&PageId::new("1001"), "needs review")
        .await
        .unwrap();
}
