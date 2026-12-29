//! Wiremock fixtures for the Confluence Data Center (REST v1) client.
//!
//! Every client is built with [`RetryPolicy::immediate`] so the retry tests finish in
//! milliseconds instead of sleeping through real backoff.

use confed_api::{
    AdminClient, ApiError, Attachment, AttachmentId, Auth, BodyFormat, CommentActivity, CommentId,
    CommentKind, ConfluenceClient, ContentActivity, Http, InlineAnchor, NewPage, PageId,
    PageStatus, PageUpdate, Position, RetryPolicy, Secret, SpaceId,
};
use confed_dc::DcClient;
use serde_json::json;
use wiremock::matchers::{body_json, header, header_exists, method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// A Data Center install served from a context path, like most real deployments.
fn client_with(server: &MockServer, auth: Auth) -> DcClient {
    let base = format!("{}/confluence", server.uri());
    let http = Http::new(&base, auth, 8)
        .unwrap()
        .with_policy(RetryPolicy::immediate());
    DcClient::new(&base, Auth::None, 8).unwrap().with_http(http)
}

fn client(server: &MockServer) -> DcClient {
    client_with(server, Auth::Bearer(Secret::new("pat-token")))
}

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

    let user = client(&server).whoami().await.unwrap();
    assert_eq!(user.display_name, "Test User");
    assert_eq!(user.username.as_deref(), Some("tester"));
    assert_eq!(user.email.as_deref(), Some("tester@corp.example"));
}

#[tokio::test]
async fn whoami_also_works_with_basic_auth() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user/current"))
        // base64("tester:hunter2")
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
            .whoami()
            .await
            .unwrap()
            .display_name,
        "Test User"
    );
}

#[tokio::test]
async fn get_space_captures_the_numeric_id_alongside_the_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/space"))
        .and(query_param("spaceKey", "DOCS"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                // Data Center returns space ids as JSON numbers, not strings.
                "id": 500, "key": "DOCS", "name": "Documentation", "type": "global",
                "homepage": { "id": "1000", "type": "page", "title": "Home" }
            }],
            "size": 1, "start": 0, "limit": 1, "_links": {}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let space = client(&server).get_space("DOCS").await.unwrap();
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

    let err = client(&server).get_space("NOPE").await.unwrap_err();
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
    let page = client(&server).create_page(&new).await.unwrap();
    assert_eq!(page.summary.id, PageId::new("2002"));
    assert_eq!(page.summary.parent_id, Some(PageId::new("900")));
    assert_eq!(page.body_storage, "<p>Body</p>");
    assert_eq!(page.summary.labels.unwrap_or_default(), vec!["draft"]);
}

/// A label the server refuses once the page exists does not undo the create:
/// the page comes back, with the labels it has.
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
        .create_page(&new)
        .await
        .expect("the page was created");
    assert_eq!(page.summary.id, PageId::new("2002"));
    assert_eq!(page.summary.labels, Some(vec![]), "the label did not go on");
}

/// A summary is read without the body: polling a moved subtree must not
/// download it whole each time.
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
        .get_page_summary(&PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(summary.space_key, "ENG");
    assert_eq!(summary.version, 4);
}

#[tokio::test]
async fn moving_a_page_re_parents_it_with_a_version_bump() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1001", "type": "page", "title": "Onboarding", "version": { "number": 7 }
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/1001"))
        .and(body_json(json!({
            "id": "1001", "type": "page", "title": "Onboarding",
            "ancestors": [{ "id": "900" }],
            "version": { "number": 8, "message": "moved by confed" }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "1001" })))
        .expect(1)
        .mount(&server)
        .await;

    client(&server)
        .move_page(&PageId::new("1001"), &PageId::new("900"), Position::Append)
        .await
        .unwrap();
}

#[tokio::test]
async fn sibling_ordering_uses_the_move_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/1001/move/before/2002"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "pageId": "1001" })))
        .expect(1)
        .mount(&server)
        .await;

    client(&server)
        .move_page(
            &PageId::new("1001"),
            &PageId::new("900"),
            Position::Before(2002),
        )
        .await
        .unwrap();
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

    let c = client(&server);
    assert_eq!(
        c.get_labels(&PageId::new("1001")).await.unwrap(),
        vec!["guide", "hr"]
    );
    c.remove_label(&PageId::new("1001"), "needs review")
        .await
        .unwrap();
}

#[tokio::test]
async fn comments_split_into_footer_and_inline_by_inline_properties() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001/child/comment"))
        .and(query_param("depth", "all"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                {
                    "id": "10", "type": "comment",
                    "container": { "id": "1001", "type": "page" },
                    "body": { "storage": { "value": "<p>Nice page</p>" } },
                    "history": { "createdDate": "2026-07-30T10:00:00Z",
                                 "createdBy": { "displayName": "Bob Lee" } }
                },
                {
                    "id": "11", "type": "comment",
                    "container": { "id": "1001", "type": "page" },
                    "ancestors": [{ "id": "1001", "type": "page" },
                                  { "id": "10", "type": "comment" }],
                    "body": { "storage": { "value": "<p>Agreed</p>" } },
                    "history": { "createdDate": "2026-07-30T10:01:00Z" }
                },
                {
                    "id": "12", "type": "comment",
                    "container": { "id": "1001", "type": "page" },
                    "body": { "storage": { "value": "<p>Typo here</p>" } },
                    "extensions": {
                        "inlineProperties": { "originalSelection": "first week checklist",
                                              "markerRef": "m-7" },
                        "resolution": { "status": "resolved" }
                    },
                    "history": { "createdDate": "2026-07-30T10:02:00Z",
                                 "createdBy": { "displayName": "Alice Ng" } }
                }
            ],
            "size": 3, "_links": {}
        })))
        .mount(&server)
        .await;

    let comments = client(&server)
        .list_comments(&PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(comments.len(), 3);

    assert_eq!(comments[0].kind, CommentKind::Footer);
    assert_eq!(comments[0].author.as_deref(), Some("Bob Lee"));
    assert!(comments[0].parent_comment_id.is_none());

    assert_eq!(comments[1].kind, CommentKind::Footer);
    assert_eq!(
        comments[1].parent_comment_id,
        Some(CommentId::new("10")),
        "reply keeps its parent"
    );

    assert_eq!(comments[2].kind, CommentKind::Inline);
    assert!(comments[2].resolved);
    let anchor = comments[2].anchor.as_ref().unwrap();
    assert_eq!(anchor.text, "first week checklist");
    assert_eq!(anchor.marker_ref.as_deref(), Some("m-7"));
    assert!(!anchor.orphaned);
}

#[tokio::test]
async fn footer_comments_are_created_as_child_content() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/content"))
        .and(body_json(json!({
            "type": "comment",
            "container": { "id": "1001", "type": "page" },
            "body": { "storage": { "value": "<p>Reply</p>", "representation": "storage" } },
            "ancestors": [{ "id": "10" }]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "13", "type": "comment",
            "container": { "id": "1001", "type": "page" },
            "body": { "storage": { "value": "<p>Reply</p>" } }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let comment = client(&server)
        .add_footer_comment(
            &PageId::new("1001"),
            "<p>Reply</p>",
            Some(&CommentId::new("10")),
        )
        .await
        .unwrap();
    assert_eq!(comment.id, CommentId::new("13"));
    assert_eq!(comment.kind, CommentKind::Footer);
    assert_eq!(comment.parent_comment_id, Some(CommentId::new("10")));
}

// --------------------------------------------- inline comments (private API) ----
//
// Data Center has no public API for inline comments; confed uses the plugin API
// the page view calls. These replay the requests captured from DC 9.5.4 in
// `fixtures/dc-inline`.

const TEST_PAGE: &str = "900000099218";

fn fixture(name: &str) -> serde_json::Value {
    let path = format!(
        "{}/tests/fixtures/dc-inline/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// The applinks manifest, as Data Center serves it (XML) to anyone.
async fn mount_manifest(server: &MockServer, version: &str) {
    Mock::given(method("GET"))
        .and(path("/confluence/rest/applinks/1.0/manifest"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            "<manifest><id>abc</id><name>Confluence</name><typeId>confluence</typeId>\
             <version>{version}</version><buildNumber>10000</buildNumber></manifest>"
        )))
        .mount(server)
        .await;
}

async fn mount_page_version(server: &MockServer, version: u32) {
    Mock::given(method("GET"))
        .and(path(format!("/confluence/rest/api/content/{TEST_PAGE}")))
        .and(query_param("expand", "version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": TEST_PAGE, "type": "page", "title": "Test", "status": "current",
            "version": { "number": version }
        })))
        .mount(server)
        .await;
}

fn selection() -> InlineAnchor {
    InlineAnchor {
        text: "Фраза 3.".into(),
        match_index: Some(0),
        match_count: Some(1),
        ..Default::default()
    }
}

#[tokio::test]
async fn an_inline_comment_is_created_the_way_the_page_view_does_it() {
    let server = MockServer::start().await;
    mount_manifest(&server, "9.5.4").await;
    mount_page_version(&server, 1).await;
    let captured = fixture("create.request.json");
    Mock::given(method("POST"))
        .and(path("/confluence/rest/inlinecomments/1.0/comments"))
        .and(header("authorization", "Bearer pat-token"))
        .and(header("content-type", "application/json"))
        .and(header("x-atlassian-token", "no-check"))
        .and(move |req: &Request| {
            let sent: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            // Everything the server validates matches the browser's request.
            [
                "originalSelection",
                "body",
                "matchIndex",
                "numMatches",
                "containerId",
                "containerVersion",
                "parentCommentId",
                "deleted",
            ]
            .iter()
            .all(|k| sent[k] == captured[k])
                && sent["serializedHighlights"].is_string()
                && sent["lastFetchTime"]
                    .as_str()
                    .is_some_and(|t| t.parse::<u64>().is_ok())
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture("create.response.json")))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server)
        .add_inline_comment(&PageId::new(TEST_PAGE), &selection(), "<p>test comment</p>")
        .await
        .unwrap();
    assert_eq!(c.id, CommentId::new("900000099220"));
    assert_eq!(c.kind, CommentKind::Inline);
    let anchor = c.anchor.unwrap();
    assert_eq!(anchor.text, "Фраза 3.");
    assert_eq!(
        anchor.marker_ref.as_deref(),
        Some("0f8c1a52-4e7b-4c3d-9a6e-2b5d7e9f1c30")
    );
}

#[tokio::test]
async fn a_reply_to_an_inline_thread_goes_to_its_replies() {
    let server = MockServer::start().await;
    mount_manifest(&server, "9.5.4").await;
    Mock::given(method("POST"))
        .and(path(
            "/confluence/rest/inlinecomments/1.0/comments/900000099222/replies",
        ))
        .and(query_param("containerId", TEST_PAGE))
        .and(header("x-atlassian-token", "no-check"))
        .and(body_json(
            json!({ "body": "<p>replya</p>", "commentId": 900000099222u64 }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture("reply.response.json")))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server)
        .add_inline_reply(
            &PageId::new(TEST_PAGE),
            &CommentId::new("900000099222"),
            "<p>replya</p>",
        )
        .await
        .unwrap();
    assert_eq!(c.id, CommentId::new("900000099224"));
    assert_eq!(c.parent_comment_id, Some(CommentId::new("900000099222")));
}

#[tokio::test]
async fn resolving_sends_the_comment_back_to_its_resolve_endpoint() {
    let server = MockServer::start().await;
    mount_manifest(&server, "9.5.4").await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/900000099220"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "900000099220", "type": "comment", "status": "current",
            "container": { "id": TEST_PAGE, "type": "page" },
            "body": { "storage": { "value": "<p>test comment</p>", "representation": "storage" } },
            "extensions": {
                "location": "inline",
                "inlineProperties": {
                    "originalSelection": "Фраза 3.",
                    "markerRef": "0f8c1a52-4e7b-4c3d-9a6e-2b5d7e9f1c30"
                },
                "resolution": { "status": "open" }
            }
        })))
        .mount(&server)
        .await;
    let captured = fixture("resolve.request.json");
    Mock::given(method("PUT"))
        .and(path(
            "/confluence/rest/inlinecomments/1.0/comments/900000099220/resolve/true/dangling/false",
        ))
        .and(header("x-atlassian-token", "no-check"))
        .and(move |req: &Request| {
            let sent: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            [
                "id",
                "originalSelection",
                "body",
                "containerId",
                "markerRef",
                "parentCommentId",
            ]
            .iter()
            .all(|k| sent[k] == captured[k])
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture("resolve.response.json")))
        .expect(1)
        .mount(&server)
        .await;

    client(&server)
        .resolve_comment(&CommentId::new("900000099220"))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_footer_comment_cannot_be_resolved_on_data_center() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "10", "type": "comment", "container": { "id": "1001", "type": "page" },
            "body": { "storage": { "value": "<p>x</p>", "representation": "storage" } }
        })))
        .mount(&server)
        .await;
    let err = client(&server)
        .resolve_comment(&CommentId::new("10"))
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Unsupported { .. }), "{err:?}");
}

#[tokio::test]
async fn a_missing_inline_api_is_unsupported_and_names_the_step() {
    let server = MockServer::start().await;
    mount_manifest(&server, "7.13.0").await;
    mount_page_version(&server, 1).await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/inlinecomments/1.0/comments"))
        .respond_with(ResponseTemplate::new(405).set_body_string("Method Not Allowed"))
        .mount(&server)
        .await;
    let err = client(&server)
        .add_inline_comment(&PageId::new(TEST_PAGE), &selection(), "<p>x</p>")
        .await
        .unwrap_err();
    match err {
        ApiError::Unsupported { operation, .. } => {
            assert!(operation.contains("create inline comment"), "{operation}");
            assert!(
                operation.contains("7.13.0"),
                "says which server: {operation}"
            );
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

#[tokio::test]
async fn a_refused_selection_is_rejected_not_a_generic_error() {
    let server = MockServer::start().await;
    mount_manifest(&server, "9.5.4").await;
    mount_page_version(&server, 1).await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/inlinecomments/1.0/comments"))
        .respond_with(ResponseTemplate::new(412).set_body_string("The text selection is wrong"))
        .mount(&server)
        .await;
    let err = client(&server)
        .add_inline_comment(&PageId::new(TEST_PAGE), &selection(), "<p>x</p>")
        .await
        .unwrap_err();
    match err {
        ApiError::Rejected(message) => {
            assert!(message.contains("create inline comment"), "{message}");
            assert!(message.contains("412"), "{message}");
        }
        other => panic!("expected Rejected, got {other:?}"),
    }
}

#[tokio::test]
async fn the_server_version_comes_from_the_applinks_manifest() {
    let server = MockServer::start().await;
    mount_manifest(&server, "9.5.4").await;
    assert_eq!(
        client(&server).server_version().await.unwrap().as_deref(),
        Some("9.5.4")
    );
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

    let c = client(&server);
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
async fn a_401_maps_to_an_auth_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user/current"))
        .respond_with(ResponseTemplate::new(401).set_body_string("PAT rejected"))
        .mount(&server)
        .await;

    let err = client(&server).whoami().await.unwrap_err();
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
        client(&server).whoami().await.unwrap().display_name,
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

    let err = client(&server).whoami().await.unwrap_err();
    assert!(matches!(err, ApiError::RateLimited(_)), "got {err:?}");
}

#[tokio::test]
async fn attachments_list_upload_and_download() {
    let server = MockServer::start().await;
    let bytes: &[u8] = b"%PDF-1.4 fake pdf bytes";

    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001/child/attachment"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "att123", "type": "attachment", "title": "spec.pdf",
                "container": { "id": "1001", "type": "page" },
                "version": { "number": 2 },
                "extensions": { "mediaType": "application/pdf", "fileSize": 23 },
                "_links": { "download": "/download/attachments/1001/spec.pdf?version=2" }
            }],
            "size": 1, "_links": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/download/attachments/1001/spec.pdf"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.to_vec()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/content/1001/child/attachment"))
        .and(header_exists("x-atlassian-token"))
        .respond_with(|req: &Request| {
            let content_type = req
                .headers
                .get("content-type")
                .map(|v| v.to_str().unwrap_or_default().to_string())
                .unwrap_or_default();
            let body = String::from_utf8_lossy(&req.body).to_string();
            if !content_type.starts_with("multipart/form-data")
                || !body.contains("name=\"file\"")
                || !body.contains("spec.pdf")
                || !body.contains("minorEdit")
            {
                return ResponseTemplate::new(400)
                    .set_body_string(format!("bad upload: {content_type}"));
            }
            ResponseTemplate::new(200).set_body_json(json!({
                "results": [{
                    "id": "att123", "type": "attachment", "title": "spec.pdf",
                    "container": { "id": "1001", "type": "page" },
                    "version": { "number": 3 },
                    "extensions": { "mediaType": "application/pdf", "fileSize": 23 }
                }],
                "size": 1
            }))
        })
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("spec.pdf");
    tokio::fs::write(&source, bytes).await.unwrap();

    let c = client(&server);
    let listed = c.list_attachments(&PageId::new("1001")).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, AttachmentId::new("att123"));
    assert_eq!(listed[0].media_type.as_deref(), Some("application/pdf"));

    let dest = dir.path().join("nested/spec.pdf");
    let written = c.download_attachment(&listed[0], &dest).await.unwrap();
    assert_eq!(written, bytes.len() as u64);
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), bytes);

    let uploaded = c
        .upload_attachment(&PageId::new("1001"), &source, None)
        .await
        .unwrap();
    assert_eq!(uploaded.version, 3);
    assert_eq!(uploaded.page_id, PageId::new("1001"));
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

    let c = client(&server);
    c.delete_page(&PageId::new("1001")).await.unwrap();
    c.delete_attachment(&AttachmentId::new("att123"))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_download_without_a_link_fails_before_any_request() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let attachment = Attachment {
        id: AttachmentId::new("att-9"),
        page_id: PageId::new("1001"),
        filename: "x.bin".into(),
        media_type: None,
        file_size: None,
        version: 1,
        download_url: String::new(),
    };
    let err = client(&server)
        .download_attachment(&attachment, &dir.path().join("x.bin"))
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "got {err:?}");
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

    let spaces = client(&server).list_spaces(Some(2)).await.unwrap();
    assert_eq!(spaces.len(), 2);
    assert_eq!(spaces[1].id.key, "OPS");
    assert_eq!(spaces[1].id.numeric.as_deref(), Some("501"));
}

#[tokio::test]
async fn capabilities_advertise_the_data_center_gaps() {
    let server = MockServer::start().await;
    let c = client(&server);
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

#[tokio::test]
async fn a_comment_is_edited_and_deleted_through_rest_v1() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/77"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "77", "type": "comment", "status": "current",
            "container": { "id": "1001", "type": "page" },
            "version": { "number": 2 }
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/77"))
        .and(body_json(json!({
            "id": "77",
            "type": "comment",
            "version": { "number": 3 },
            "body": { "storage": { "value": "<p>new</p>", "representation": "storage" } },
            "container": { "id": "1001", "type": "page" }
        })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "id": "77", "type": "comment" })),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/confluence/rest/api/content/77"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server);
    c.update_comment(&CommentId::new("77"), CommentKind::Inline, "<p>new</p>")
        .await
        .unwrap();
    c.delete_comment(&CommentId::new("77"), CommentKind::Inline)
        .await
        .unwrap();
}

/// Data Center 9.5.4 has no `rest/api/content/{id}/version`. History comes from
/// the experimental endpoint when there is one, else version by version.
#[tokio::test]
async fn version_history_without_the_version_endpoint() {
    let server = MockServer::start().await;
    // Unmatched requests answer 404, as the missing endpoint does.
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
        .get_page_versions(&PageId::new("1001"), 10)
        .await
        .unwrap();
    let numbers: Vec<u32> = versions.iter().map(|v| v.number).collect();
    assert_eq!(numbers, [3, 2, 1]);
    assert_eq!(versions[1].author.as_deref(), Some("Bob Lee"));

    let two = client(&server)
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
        .get_page_versions(&PageId::new("404"), 10)
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "{err:?}");
}

/// Data Center's inline-comment API answers 500 to a body with `<ac:link>`.
/// The comment is created without them, and its real body put right after
/// through the content API — one comment, mentions and links intact.
#[tokio::test]
async fn an_inline_comment_with_a_mention_and_a_page_link() {
    let server = MockServer::start().await;
    mount_manifest(&server, "9.5.4").await;
    mount_page_version(&server, 1).await;
    let body = "<p>Ask <ac:link><ri:user ri:userkey=\"ff8081\" /></ac:link> about \
                <ac:link><ri:page ri:content-title=\"CH-200.1\" /></ac:link></p>";
    Mock::given(method("POST"))
        .and(path("/confluence/rest/inlinecomments/1.0/comments"))
        .and(|req: &Request| {
            let sent: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            let posted = sent["body"].as_str().unwrap_or_default();
            !posted.contains("<ac:link")
                && posted.contains("@ff8081")
                && posted.contains("CH-200.1")
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture("create.response.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/900000099220"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "900000099220", "type": "comment",
            "container": { "id": TEST_PAGE, "type": "page" },
            "version": { "number": 1 }
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/900000099220"))
        .and(move |req: &Request| {
            let sent: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            sent["body"]["storage"]["value"] == json!(body) && sent["version"]["number"] == json!(2)
        })
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "id": "900000099220", "type": "comment" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server)
        .add_inline_comment(&PageId::new(TEST_PAGE), &selection(), body)
        .await
        .unwrap();
    assert_eq!(c.id, CommentId::new("900000099220"));
    assert_eq!(c.body_storage, body, "recorded with its links");
}

#[tokio::test]
async fn people_are_found_by_name_with_their_userkey() {
    let server = MockServer::start().await;
    // No user search endpoint (404): the general search answers instead.
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/search"))
        .and(query_param(
            "cql",
            "type = user and user.fullname ~ \"Danny\"",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "user": {
                "type": "known", "username": "kimball", "userKey": "8a8b81",
                "displayName": "Kimball Danny"
            } }],
            "size": 1, "_links": {}
        })))
        .mount(&server)
        .await;
    let people = client(&server).search_users("Danny", 10).await.unwrap();
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].user_key.as_deref(), Some("8a8b81"));
    assert_eq!(people[0].display_name, "Kimball Danny");
}

// ------------------------------------------------ comments that changed ----
//
// A comment has its own version: editing one leaves the page's alone, so the
// page listing cannot show it. CQL is asked instead.

fn comment_hit(id: &str, container: Option<(&str, &str)>) -> serde_json::Value {
    let mut content =
        json!({ "id": id, "type": "comment", "status": "current", "title": "Re: Team Handbook" });
    if let Some((page, kind)) = container {
        content["container"] = json!({ "id": page, "type": kind, "title": "Team Handbook" });
    }
    json!({
        "content": content,
        "title": "Re: Team Handbook",
        "url": format!("/display/DOCS/Team+Handbook?focusedCommentId={id}#comment-{id}"),
        "lastModified": "2026-08-30T09:00:00.000Z"
    })
}

#[tokio::test]
async fn recent_comment_activity_names_the_pages_commented_on() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/search"))
        .and(query_param(
            "cql",
            r#"space = "DOCS" and type = comment and lastmodified >= now("-90m")"#,
        ))
        .and(query_param("expand", "content.container"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                comment_hit("2001", Some(("1001", "page"))),
                // A second comment on the same page names it once.
                comment_hit("2002", Some(("1001", "page"))),
                // A comment on a blog post is not a page comment.
                comment_hit("2003", Some(("7001", "blogpost"))),
                // A hit that does not say where it is gets asked.
                comment_hit("2004", None),
                // And a server that ignored `type = comment` is not believed.
                { "content": { "id": "1003", "type": "page", "title": "Onboarding" } },
            ],
            "start": 0, "limit": 100, "size": 5, "_links": {}
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/2004"))
        .and(query_param("expand", "container"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "2004", "type": "comment",
            "container": { "id": 1002, "type": "page" }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let activity = client(&server)
        .recent_comment_activity(&SpaceId::from_key("DOCS"), 90)
        .await
        .unwrap();
    assert_eq!(
        activity,
        CommentActivity::Pages(vec![PageId::new("1001"), PageId::new("1002")])
    );
}

#[tokio::test]
async fn a_comment_search_that_fails_is_an_error_not_an_empty_answer() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/search"))
        .respond_with(ResponseTemplate::new(400).set_body_string("Could not parse cql"))
        .mount(&server)
        .await;

    let err = client(&server)
        .recent_comment_activity(&SpaceId::from_key("DOCS"), 90)
        .await
        .unwrap_err();
    assert!(
        matches!(err, ApiError::Server { status: 400, .. }),
        "got {err:?}"
    );
}

#[tokio::test]
async fn a_comment_that_cannot_be_placed_means_any_page_may_have_changed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [comment_hit("2004", None), comment_hit("2005", None)],
            "start": 0, "limit": 100, "size": 2, "_links": {}
        })))
        .mount(&server)
        .await;
    // Deleted since the search listed it: nothing to read anywhere.
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/2004"))
        .respond_with(ResponseTemplate::new(404).set_body_string("No content found"))
        .mount(&server)
        .await;
    let space = SpaceId::from_key("DOCS");
    let c = client(&server);

    // …but one the server knows and cannot place is a change with no address.
    let unplaced = Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/2005"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "id": "2005", "type": "comment" })),
        )
        .mount_as_scoped(&server)
        .await;
    assert_eq!(
        c.recent_comment_activity(&space, 90).await.unwrap(),
        CommentActivity::Unbounded
    );
    drop(unplaced);

    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/2005"))
        .respond_with(ResponseTemplate::new(404).set_body_string("No content found"))
        .mount(&server)
        .await;
    assert_eq!(
        c.recent_comment_activity(&space, 90).await.unwrap(),
        CommentActivity::Pages(vec![])
    );
}

#[tokio::test]
async fn more_comment_changes_than_can_be_listed_are_reported_as_such() {
    let server = MockServer::start().await;
    // A full page of hits for every request: the search never runs dry.
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/search"))
        .respond_with(|req: &Request| {
            let start: usize = req
                .url
                .query_pairs()
                .find(|(k, _)| k == "start")
                .and_then(|(_, v)| v.parse().ok())
                .unwrap_or(0);
            let limit: usize = req
                .url
                .query_pairs()
                .find(|(k, _)| k == "limit")
                .and_then(|(_, v)| v.parse().ok())
                .unwrap_or(100);
            let results: Vec<_> = (start..start + limit)
                .map(|i| comment_hit(&(2000 + i).to_string(), Some(("1001", "page"))))
                .collect();
            ResponseTemplate::new(200).set_body_json(json!({
                "results": results, "start": start, "limit": limit, "size": limit,
                "_links": { "next": "/rest/api/search?next" }
            }))
        })
        .mount(&server)
        .await;

    let activity = client(&server)
        .recent_comment_activity(&SpaceId::from_key("DOCS"), 90)
        .await
        .unwrap();
    assert_eq!(activity, CommentActivity::Unbounded);
}

// --------------------------------------------- attachments that changed ----
//
// An attachment has its own version too: a file attached to a page, or
// uploaded while writing a comment on it, leaves the page's alone.

fn attachment_hit(id: &str, file: &str, container: Option<(&str, &str)>) -> serde_json::Value {
    let mut content = json!({ "id": id, "type": "attachment", "status": "current", "title": file });
    if let Some((page, kind)) = container {
        content["container"] = json!({ "id": page, "type": kind, "title": "Team Handbook" });
    }
    json!({
        "content": content,
        "title": file,
        "url": format!("/pages/viewpage.action?pageId=1001&preview=%2F1001%2F{id}%2F{file}"),
        "lastModified": "2026-08-30T09:00:00.000Z"
    })
}

#[tokio::test]
async fn recent_attachment_activity_names_the_pages_attached_to() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/search"))
        .and(query_param(
            "cql",
            r#"space = "DOCS" and type = attachment and lastmodified >= now("-90m")"#,
        ))
        .and(query_param("expand", "content.container"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                attachment_hit("3001", "diagram.png", Some(("1001", "page"))),
                // A second file on the same page names it once.
                attachment_hit("3002", "notes.txt", Some(("1001", "page"))),
                // A file on a blog post is not a page's.
                attachment_hit("3003", "photo.jpg", Some(("7001", "blogpost"))),
                // A hit that does not say where it is gets asked.
                attachment_hit("3004", "report.pdf", None),
                // And a server that ignored `type = attachment` is not believed.
                comment_hit("2001", Some(("1003", "page"))),
            ],
            "start": 0, "limit": 100, "size": 5, "_links": {}
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/3004"))
        .and(query_param("expand", "container"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "3004", "type": "attachment",
            "container": { "id": 1002, "type": "page" }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let activity = client(&server)
        .recent_attachment_activity(&SpaceId::from_key("DOCS"), 90)
        .await
        .unwrap();
    assert_eq!(
        activity,
        ContentActivity::Pages(vec![PageId::new("1001"), PageId::new("1002")])
    );
}

#[tokio::test]
async fn an_attachment_search_that_fails_is_an_error_not_an_empty_answer() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/search"))
        .respond_with(ResponseTemplate::new(400).set_body_string("Could not parse cql"))
        .mount(&server)
        .await;

    let err = client(&server)
        .recent_attachment_activity(&SpaceId::from_key("DOCS"), 90)
        .await
        .unwrap_err();
    assert!(
        matches!(err, ApiError::Server { status: 400, .. }),
        "got {err:?}"
    );
}

// ------------------------------------------------- moves between spaces ---

#[tokio::test]
async fn a_move_to_another_space_uses_the_move_endpoint_for_every_position() {
    use confed_api::MovePosition;
    let server = MockServer::start().await;
    for position in ["append", "before", "after"] {
        Mock::given(method("PUT"))
            .and(path(format!(
                "/confluence/rest/api/content/1002/move/{position}/2002"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "pageId": "1002" })))
            .expect(1)
            .mount(&server)
            .await;
    }
    let c = client(&server);
    for position in [
        MovePosition::Append,
        MovePosition::Before,
        MovePosition::After,
    ] {
        c.move_page_to(&PageId::new("1002"), position, &PageId::new("2002"))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_refused_move_keeps_its_meaning() {
    use confed_api::{ApiError, MovePosition};
    for (status, check) in [
        (
            403,
            (|e: &ApiError| matches!(e, ApiError::Forbidden(m) if m.contains("403")))
                as fn(&ApiError) -> bool,
        ),
        (404, |e: &ApiError| matches!(e, ApiError::NotFound(_))),
        (409, |e: &ApiError| matches!(e, ApiError::Conflict(_))),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/confluence/rest/api/content/1002/move/append/2002"))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({
                "statusCode": status, "message": "refused"
            })))
            .mount(&server)
            .await;
        let err = client(&server)
            .move_page_to(
                &PageId::new("1002"),
                MovePosition::Append,
                &PageId::new("2002"),
            )
            .await
            .unwrap_err();
        assert!(check(&err), "{status}: {err:?}");
    }
}

#[tokio::test]
async fn the_move_probe_names_no_real_page_in_a_write() {
    use confed_api::Probe;
    use wiremock::matchers::body_string_contains;
    // The endpoint is there: its resource looked for content 0, and said so.
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/0/move/append/0"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "statusCode": 404, "message": "No content found with id: ContentId{id=0}"
        })))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(
        client(&server)
            .probe_move(&PageId::new("1001"))
            .await
            .unwrap(),
        Probe::Available
    );

    // No REST route: the web action is asked about page 0, which cannot move.
    let no_route = || {
        ResponseTemplate::new(404).set_body_json(json!({
            "statusCode": 404,
            "message": "null for uri: https://wiki.example.test/rest/api/content/1001/move/append/0"
        }))
    };
    let gate_passes = MockServer::start().await;
    Mock::given(method("PUT"))
        .respond_with(no_route())
        .mount(&gate_passes)
        .await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .and(header("X-Atlassian-Token", "no-check"))
        .and(body_string_contains("pageId=0"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>Page not found</html>"))
        .expect(1)
        .mount(&gate_passes)
        .await;
    assert_eq!(
        client(&gate_passes)
            .probe_move(&PageId::new("1001"))
            .await
            .unwrap(),
        Probe::WebAction
    );

    // The XSRF check refuses no-check, and the page view gives no session.
    let refused = MockServer::start().await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(405))
        .mount(&refused)
        .await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .respond_with(ResponseTemplate::new(403).set_body_string(
            "<html><title>Session Expired</title>XSRF Security Token Missing</html>",
        ))
        .mount(&refused)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/pages/viewpage.action"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html></html>"))
        .mount(&refused)
        .await;
    assert_eq!(
        client(&refused)
            .probe_move(&PageId::new("1001"))
            .await
            .unwrap(),
        Probe::WebActionRefused
    );

    // No such action: Struts says so.
    let neither = MockServer::start().await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(405))
        .mount(&neither)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(404).set_body_string(
            "There is no Action mapped for namespace [/pages] and action name [movepage]",
        ))
        .mount(&neither)
        .await;
    assert_eq!(
        client(&neither)
            .probe_move(&PageId::new("1001"))
            .await
            .unwrap(),
        Probe::Unavailable
    );
}

#[tokio::test]
async fn a_web_action_that_refuses_even_the_sessions_token_is_exit_9() {
    use confed_api::{ApiError, MovePosition};
    let server = server_without_the_move_endpoint().await;
    mount_page_view(&server).await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .respond_with(ResponseTemplate::new(403).set_body_string(
            "<html><title>Session Expired</title>a required security token was not present</html>",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let err = client(&server)
        .move_page_to(
            &PageId::new("1002"),
            MovePosition::Append,
            &PageId::new("2002"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ApiError::Unsupported { operation, .. } if operation.contains("XSRF")),
        "{err:?}"
    );
}

/// The REST move endpoint is missing, as on Data Center: the target is read
/// for its space and title, and the move goes to the web UI's action.
async fn server_without_the_move_endpoint() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/1002/move/append/2002"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "statusCode": 404,
            "message": "null for uri: https://wiki.example.test/rest/api/content/1002/move/append/2002"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/2002"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "2002", "type": "page", "title": "Runbooks & Checklists",
            "space": { "key": "ENG", "name": "Engineering" }
        })))
        .mount(&server)
        .await;
    server
}

/// The page view a browser session starts from: a session cookie, and the
/// token the page's forms carry.
async fn mount_page_view(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/confluence/pages/viewpage.action"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Set-Cookie", "JSESSIONID=9000000abc; Path=/; HttpOnly")
                .set_body_string(
                    r#"<html><head><meta name="ajs-atl-token" content="9000000def"></head></html>"#,
                ),
        )
        .mount(server)
        .await;
}

#[tokio::test]
async fn without_the_rest_endpoint_data_center_moves_through_the_web_action() {
    use confed_api::MovePosition;
    use wiremock::matchers::body_string_contains;
    let server = server_without_the_move_endpoint().await;
    mount_page_view(&server).await;
    // The form a 9.5 browser sends: the new parent by title, ASYNC, the
    // session's token with the session's cookie.
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .and(header("X-Requested-With", "XMLHttpRequest"))
        .and(header("cookie", "JSESSIONID=9000000abc"))
        .and(body_string_contains("pageId=1002"))
        .and(body_string_contains("spaceKey=ENG"))
        .and(body_string_contains("targetTitle=Runbooks+%26+Checklists"))
        .and(body_string_contains("position=append"))
        .and(body_string_contains("mode=ASYNC"))
        .and(body_string_contains("atl_token=9000000def"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "complete": false, "status": "Starting", "longTaskId": "9000000t1"
        })))
        .expect(1)
        .mount(&server)
        .await;
    // The task runs a while before it is done.
    let polls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counter = polls.clone();
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/longtask/9000000t1"))
        .respond_with(move |_: &Request| {
            let n = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let body = if n < 2 {
                json!({ "percentageComplete": 30, "successful": true })
            } else {
                json!({ "percentageComplete": 100, "successful": true })
            };
            ResponseTemplate::new(200).set_body_json(body)
        })
        .mount(&server)
        .await;
    client(&server)
        .move_page_to(
            &PageId::new("1002"),
            MovePosition::Append,
            &PageId::new("2002"),
        )
        .await
        .unwrap();
    assert_eq!(
        polls.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "followed to the end"
    );
    let sent = server.received_requests().await.unwrap();
    let form = sent.iter().find(|r| r.method.as_str() == "POST").unwrap();
    assert!(
        !String::from_utf8_lossy(&form.body).contains("targetId"),
        "as the browser: by title"
    );
}

#[tokio::test]
async fn a_move_task_that_fails_is_an_error_with_its_reason() {
    use confed_api::{ApiError, MovePosition};
    let server = server_without_the_move_endpoint().await;
    mount_page_view(&server).await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "complete": false, "longTaskId": "9000000t2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/longtask/9000000t2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "percentageComplete": 100, "successful": false,
            "messages": [{ "translation": "A page with this title already exists" }]
        })))
        .mount(&server)
        .await;
    let err = client(&server)
        .move_page_to(
            &PageId::new("1002"),
            MovePosition::Append,
            &PageId::new("2002"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ApiError::Server { body, .. } if body.contains("already exists")),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_web_action_that_lands_on_the_login_page_or_is_missing_is_said_plainly() {
    use confed_api::{ApiError, MovePosition};
    let server = server_without_the_move_endpoint().await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", "/confluence/login.action?os_destination=x"),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/login.action"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>Log in</html>"))
        .mount(&server)
        .await;
    let err = client(&server)
        .move_page_to(
            &PageId::new("1002"),
            MovePosition::Append,
            &PageId::new("2002"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ApiError::Auth(m) if m.contains("login page")),
        "{err:?}"
    );

    let missing = server_without_the_move_endpoint().await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&missing)
        .await;
    let err = client(&missing)
        .move_page_to(
            &PageId::new("1002"),
            MovePosition::Append,
            &PageId::new("2002"),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Unsupported { .. }), "{err:?}");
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

    let c = client(&server);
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

// ------------------------------------------------------- administration ---

/// The applinks manifest a server reports its version through.
async fn mount_version(server: &MockServer, version: &str) {
    Mock::given(method("GET"))
        .and(path("/confluence/rest/applinks/1.0/manifest"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(format!("<manifest><version>{version}</version></manifest>")),
        )
        .mount(server)
        .await;
}

#[tokio::test]
async fn creating_a_user_sends_the_documented_body_and_returns_the_key() {
    let server = MockServer::start().await;
    mount_version(&server, "9.5.4").await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/admin/user"))
        .and(body_json(json!({
            "userName": "alice.ng", "fullName": "Alice Ng", "email": "alice@example.com",
            "notifyViaEmail": false, "password": "s3cret-Pass"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "userKey": "ff80a1" })))
        .expect(1)
        .mount(&server)
        .await;

    let created = client(&server)
        .create_user(&confed_api::NewUser {
            username: "alice.ng".into(),
            full_name: "Alice Ng".into(),
            email: "alice@example.com".into(),
            password: Some(Secret::new("s3cret-Pass")),
            notify: false,
        })
        .await
        .unwrap();
    assert_eq!(created.user_key.as_deref(), Some("ff80a1"));
    assert_eq!(created.username.as_deref(), Some("alice.ng"));
}

#[tokio::test]
async fn deleting_a_user_follows_the_background_task() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/confluence/rest/api/admin/user/bob.lee"))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({ "id": "77" })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/longtask/77"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "successful": true, "percentageComplete": 100 })),
        )
        .expect(1)
        .mount(&server)
        .await;

    client(&server).delete_user("bob.lee").await.unwrap();
}

#[tokio::test]
async fn an_older_server_is_refused_before_anything_is_sent() {
    let server = MockServer::start().await;
    mount_version(&server, "8.2.1").await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/admin/group"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;

    let c = client(&server);
    let err = c.create_group("writers").await.unwrap_err();
    assert!(matches!(err, ApiError::Unsupported { .. }), "{err}");
    assert!(
        err.to_string().contains("needs Data Center 8.4 or later"),
        "{err}"
    );

    // 9.0 has users and groups, but not yet space permissions.
    let server = MockServer::start().await;
    mount_version(&server, "9.0.1").await;
    let err = client(&server).space_permissions("DOCS").await.unwrap_err();
    assert!(err.to_string().contains("9.1 or later"), "{err}");
}

#[tokio::test]
async fn a_group_is_created_with_its_entity_type() {
    let server = MockServer::start().await;
    // Without `"type": "group"` the server answers 400: missing type id property.
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/admin/group"))
        .and(body_json(json!({ "type": "group", "name": "writers" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "name": "writers" })))
        .expect(1)
        .mount(&server)
        .await;

    let group = client(&server).create_group("writers").await.unwrap();
    assert_eq!(group.name, "writers");
}

#[tokio::test]
async fn members_of_a_missing_group_are_not_found_and_of_an_empty_one_are_none() {
    let server = MockServer::start().await;
    let no_members = json!({ "results": [], "start": 0, "limit": 100, "size": 0, "_links": {} });
    for name in ["nobody", "empty"] {
        Mock::given(method("GET"))
            .and(path(format!("/confluence/rest/api/group/{name}/member")))
            .respond_with(ResponseTemplate::new(200).set_body_json(no_members.clone()))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/group/nobody"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "no group" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/group/empty"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "name": "empty", "type": "group" })),
        )
        .mount(&server)
        .await;

    let c = client(&server);
    let err = c.group_members("nobody", None).await.unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "{err}");
    assert!(err.to_string().contains("nobody"), "{err}");
    assert!(c.group_members("empty", None).await.unwrap().is_empty());
}

#[tokio::test]
async fn group_membership_goes_through_the_user_group_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(
            "/confluence/rest/api/user/alice.ng/group/tech%20writers",
        ))
        .and(header("X-Atlassian-Token", "no-check"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(
            "/confluence/rest/api/user/alice.ng/group/tech%20writers",
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/group/tech%20writers/member"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "type": "known", "username": "alice.ng", "userKey": "ff80a1",
                          "displayName": "Alice Ng" }],
            "start": 0, "limit": 100, "size": 1, "_links": {}
        })))
        .mount(&server)
        .await;

    let c = client(&server);
    c.add_group_member("tech writers", "alice.ng")
        .await
        .unwrap();
    c.remove_group_member("tech writers", "alice.ng")
        .await
        .unwrap();
    let members = c.group_members("tech writers", None).await.unwrap();
    assert_eq!(members[0].display_name, "Alice Ng");
}

#[tokio::test]
async fn space_permissions_name_groups_users_and_anonymous() {
    let server = MockServer::start().await;
    // As a 9.1 server answers: a user by userkey only.
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/space/DOCS/permissions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "operation": { "targetType": "space", "operationKey": "read" },
              "subject": { "type": "group", "name": "writers" }, "spaceKey": "DOCS", "spaceId": 1001 },
            { "operation": { "targetType": "page", "operationKey": "create" },
              "subject": { "type": "user", "userKey": "ff80a1" }, "spaceKey": "DOCS", "spaceId": 1001 },
            { "operation": { "targetType": "space", "operationKey": "read" },
              "spaceKey": "DOCS", "spaceId": 1001 }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user"))
        .and(query_param("key", "ff80a1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "alice.ng", "userKey": "ff80a1", "displayName": "Alice Ng"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let perms = client(&server).space_permissions("DOCS").await.unwrap();
    assert_eq!(perms.len(), 3);
    assert_eq!(perms[0].principal.kind, confed_api::PrincipalKind::Group);
    assert_eq!(perms[0].principal.name.as_deref(), Some("writers"));
    assert_eq!(perms[1].principal.name.as_deref(), Some("Alice Ng"));
    assert_eq!(perms[1].principal.username.as_deref(), Some("alice.ng"));
    assert_eq!(perms[1].principal.id.as_deref(), Some("ff80a1"));
    assert_eq!(perms[1].operation.to_string(), "page:create");
    assert_eq!(
        perms[2].principal.kind,
        confed_api::PrincipalKind::Anonymous
    );
}

#[tokio::test]
async fn granting_to_a_user_puts_by_their_userkey() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user"))
        .and(query_param("username", "alice.ng"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "alice.ng", "userKey": "ff80a1", "displayName": "Alice Ng"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(
            "/confluence/rest/api/space/DOCS/permissions/user/ff80a1/grant",
        ))
        .and(body_json(json!([
            { "targetType": "space", "operationKey": "read" },
            { "targetType": "page", "operationKey": "create" }
        ])))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(
            "/confluence/rest/api/space/DOCS/permissions/anonymous/revoke",
        ))
        .and(body_json(
            json!([{ "targetType": "space", "operationKey": "read" }]),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server);
    let ops = [
        confed_api::SpaceOperation::new("space", "read"),
        confed_api::SpaceOperation::new("page", "create"),
    ];
    c.grant_space_permissions("DOCS", &confed_api::Subject::User("alice.ng".into()), &ops)
        .await
        .unwrap();
    c.revoke_space_permissions("DOCS", &confed_api::Subject::Anonymous, &ops[..1])
        .await
        .unwrap();
}

// -------------------------------------------------------- creating spaces ---

#[tokio::test]
async fn a_space_is_created_with_a_plain_description_and_read_back_for_its_home_page() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/space"))
        .and(header("x-atlassian-token", "no-check"))
        .and(body_json(json!({
            "key": "NOTES", "name": "Заметки",
            "description": { "plain": { "value": "Shared notes", "representation": "plain" } },
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 600, "key": "NOTES", "name": "Заметки", "type": "global",
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/space/NOTES"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 600, "key": "NOTES", "name": "Заметки", "type": "global", "status": "current",
            "homepage": { "id": "9001", "type": "page", "title": "Заметки Home" },
        })))
        .mount(&server)
        .await;

    let new = confed_api::NewSpace {
        key: "NOTES".into(),
        name: "Заметки".into(),
        description: Some("Shared notes".into()),
        private: false,
    };
    let space = client(&server).create_space(&new).await.unwrap();
    assert_eq!(space.id.numeric.as_deref(), Some("600"));
    assert_eq!(space.homepage_id.as_ref().map(|p| p.as_str()), Some("9001"));
}

#[tokio::test]
async fn a_private_space_goes_to_the_private_endpoint_and_refusals_are_named() {
    use confed_api::SpaceRefusal;
    let server = MockServer::start().await;
    let refusal = |status: u16, message: &str| {
        ResponseTemplate::new(status).set_body_json(json!({
            "statusCode": status,
            "data": { "authorized": status != 403, "valid": false,
                      "errors": [{ "message": { "translation": message, "args": [] } }] },
            "message": "com.atlassian.confluence.api.service.exceptions.BadRequestException",
        }))
    };
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/space/_private"))
        .respond_with(refusal(400, "A space already exists with key DOCS"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/space"))
        .respond_with(refusal(403, "No permission to create spaces"))
        .mount(&server)
        .await;

    let mut new = confed_api::NewSpace {
        key: "DOCS".into(),
        name: "Docs".into(),
        description: None,
        private: true,
    };
    let reason = |e: ApiError| match e {
        ApiError::SpaceRefused { reason, .. } => reason,
        other => panic!("not a named refusal: {other:?}"),
    };
    let e = client(&server).create_space(&new).await.unwrap_err();
    assert!(e.to_string().contains("already exists"), "{e}");
    assert_eq!(reason(e), SpaceRefusal::KeyTaken);
    new.private = false;
    let e = client(&server).create_space(&new).await.unwrap_err();
    assert_eq!(reason(e), SpaceRefusal::NoPermission);
    // The probe sends a key no server takes, and reads the same 403.
    assert_eq!(
        client(&server).probe_create_space().await.unwrap(),
        confed_api::Probe::Unavailable
    );
}

#[tokio::test]
async fn the_permission_probe_reads_a_refused_key_as_allowed_and_an_archived_space_is_found() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/space"))
        .and(body_json(json!({ "key": "!", "name": "confed permission check" })))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "statusCode": 400,
            "data": { "authorized": true, "valid": false,
                      "errors": [{ "message": { "translation": "Invalid space key", "args": [] } }] },
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/space/OLD"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 504, "key": "OLD", "name": "Old Notes", "type": "global", "status": "ARCHIVED",
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/space/NEW"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "statusCode": 404 })))
        .mount(&server)
        .await;

    let dc = client(&server);
    assert_eq!(
        dc.probe_create_space().await.unwrap(),
        confed_api::Probe::Available
    );
    let old = dc.find_space("OLD").await.unwrap().unwrap();
    assert_eq!(old.status.as_deref(), Some("archived"));
    assert!(dc.find_space("NEW").await.unwrap().is_none());
}
