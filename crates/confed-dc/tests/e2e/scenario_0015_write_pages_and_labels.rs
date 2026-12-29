use crate::instance::client;
use confed_api::{ApiError, AttachmentId, ConfluenceClient, NewPage, PageId, PageUpdate, SpaceId};
use serde_json::json;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn update_page_sends_the_version_number_verbatim() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/1001"))
        .and(body_json(json!({
            "id": "1001",
            "type": "page",
            "title": "Onboarding",
            "version": { "number": 8, "message": "confed push" },
            "body": { "storage": { "value": "<p>New</p>", "representation": "storage" } },
            "ancestors": [{ "id": "900" }]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1001", "type": "page", "status": "current", "title": "Onboarding",
            "space": { "key": "DOCS" }, "version": { "number": 8 },
            "body": { "storage": { "value": "<p>New</p>" } }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let update = PageUpdate {
        title: "Onboarding".into(),
        body_storage: Some("<p>New</p>".into()),
        version: 8,
        parent_id: Some(PageId::new("900")),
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
        .and(path("/confluence/rest/api/content/1001"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({
            "statusCode": 409,
            "message": "Version must be incremented on update."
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
async fn create_page_posts_the_v1_shape_and_applies_labels() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/content"))
        .and(body_json(json!({
            "type": "page",
            "title": "New Page",
            "space": { "key": "DOCS" },
            "ancestors": [{ "id": "900" }],
            "body": { "storage": { "value": "<p>Body</p>", "representation": "storage" } }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "2002", "type": "page", "status": "current", "title": "New Page",
            "space": { "key": "DOCS" }, "version": { "number": 1 }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/content/2002/label"))
        .and(body_json(json!([{ "prefix": "global", "name": "draft" }])))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [] })))
        .expect(1)
        .mount(&server)
        .await;

    let new = NewPage {
        space: SpaceId::from_key("DOCS"),
        title: "New Page".into(),
        parent_id: Some(PageId::new("900")),
        body_storage: "<p>Body</p>".into(),
        labels: vec!["draft".into()],
    };
    let page = client(&server).unwrap().create_page(&new).await.unwrap();
    assert_eq!(page.summary.id, PageId::new("2002"));
    assert_eq!(page.summary.parent_id, Some(PageId::new("900")));
    assert_eq!(page.body_storage, "<p>Body</p>");
    assert_eq!(page.summary.labels.unwrap_or_default(), vec!["draft"]);
}

#[tokio::test]
async fn a_refused_label_does_not_turn_a_created_page_into_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/content"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "2002", "type": "page", "status": "current", "title": "New Page",
            "space": { "key": "DOCS" }, "version": { "number": 1 }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/content/2002/label"))
        .respond_with(ResponseTemplate::new(403).set_body_string("no"))
        .mount(&server)
        .await;
    let new = NewPage {
        space: SpaceId::from_key("DOCS"),
        title: "New Page".into(),
        parent_id: None,
        body_storage: "<p>Body</p>".into(),
        labels: vec!["draft".into()],
    };
    let page = client(&server)
        .unwrap()
        .create_page(&new)
        .await
        .expect("the page was created");
    assert_eq!(page.summary.id, PageId::new("2002"));
    assert_eq!(page.summary.labels, Some(vec![]), "the label did not go on");
}

#[tokio::test]
async fn labels_round_trip_through_the_v1_label_endpoints() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001/label"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "name": "guide", "prefix": "global" },
                        { "name": "hr", "prefix": "global" }],
            "size": 2, "_links": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/confluence/rest/api/content/1001/label"))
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

#[tokio::test]
async fn deleting_a_page_or_attachment_uses_the_content_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/confluence/rest/api/content/1001"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/confluence/rest/api/content/att123"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    c.delete_page(&PageId::new("1001")).await.unwrap();
    c.delete_attachment(&AttachmentId::new("att123"))
        .await
        .unwrap();
}
