//! Wiremock fixtures for the Confluence Cloud (REST v2) client.
//!
//! Every client is built with [`RetryPolicy::immediate`] so the retry tests finish in
//! milliseconds instead of sleeping through real backoff.

use confed_api::{
    AdminClient, ApiError, Attachment, AttachmentId, Auth, BodyFormat, CommentActivity,
    CommentKind, ConfluenceClient, ContentActivity, Http, InlineAnchor, NewPage, PageId,
    PageStatus, PageUpdate, Position, RetryPolicy, SpaceId,
};
use confed_cloud::CloudClient;
use serde_json::json;
use wiremock::matchers::{body_json, header_exists, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// The site root a Cloud tenant exposes: origin + `/wiki`.
fn client(server: &MockServer) -> CloudClient {
    let base = format!("{}/wiki", server.uri());
    let http = Http::new(
        &base,
        Auth::Basic {
            user: "tester@example.com".into(),
            secret: confed_api::Secret::new("token"),
        },
        4,
    )
    .unwrap()
    .with_policy(RetryPolicy::immediate());
    CloudClient::new(&base, Auth::None, 4)
        .unwrap()
        .with_http(http)
}

fn space_body() -> serde_json::Value {
    json!({ "results": [{ "id": "500", "key": "DOCS", "name": "Documentation", "type": "global",
                          "homepageId": "1000" }] })
}

/// The reverse lookup `get_page` performs to turn a `spaceId` back into a key.
async fn mount_space_lookup(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces/500"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "id": "500", "key": "DOCS", "name": "Documentation" })),
        )
        .mount(server)
        .await;
}

/// Built as the CLI builds it, a Cloud client keeps its requests about 200 ms
/// apart, so a long pull stays under the rate limit.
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

    let user = client(&server).whoami().await.unwrap();
    assert_eq!(user.display_name, "Test User");
    assert_eq!(user.account_id.as_deref(), Some("acc-1"));
    assert_eq!(user.email.as_deref(), Some("tester@example.com"));
}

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

    let client = client(&server);
    let space = client.get_space("DOCS").await.unwrap();
    assert_eq!(space.id.key, "DOCS");
    assert_eq!(space.id.numeric.as_deref(), Some("500"));
    assert_eq!(space.name, "Documentation");
    assert_eq!(space.homepage_id.unwrap(), PageId::new("1000"));

    // The lookup is cached: listing pages by key alone must not re-request the space
    // (the `expect(1)` above would fail if it did).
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
    // Page 1: has `_links.next`, which is site-rooted and already carries `/wiki`.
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
    // Page 2: the cursor request, with no `next` — the walk stops here.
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
    let pages = client(&server).list_pages(&space).await.unwrap();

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

    let spaces = client(&server).list_spaces(None).await.unwrap();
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
    let page = client(&server).create_page(&new).await.unwrap();
    assert_eq!(page.summary.id, PageId::new("2002"));
    assert_eq!(
        page.body_storage, "<p>Body</p>",
        "echoed back when v2 omits the body"
    );
    assert_eq!(page.summary.labels.unwrap_or_default(), vec!["draft"]);
}

/// A page with no parent is created at the top of the space, as its file at
/// the top of the workspace says: Cloud puts one created without a parent
/// under the space's home page unless asked for the root level.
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
            // Without it, the home page (100) becomes the parent.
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
    let page = client(&server).create_page(&new).await.unwrap();
    assert_eq!(page.summary.parent_id, None, "a top-level page");
}

/// What a folder sits under is asked of the folder itself.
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
    let c = client(&server);
    assert_eq!(
        c.container_parent("folder", "7001").await.unwrap(),
        Some(("page".to_string(), "1001".to_string()))
    );
    assert_eq!(c.container_parent("folder", "7002").await.unwrap(), None);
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

    let c = client(&server);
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

    let c = client(&server);
    assert_eq!(
        c.get_labels(&PageId::new("1001")).await.unwrap(),
        vec!["guide", "hr"]
    );
    c.remove_label(&PageId::new("1001"), "needs review")
        .await
        .unwrap();
}

/// As Cloud answers a comment that has no replies.
async fn mount_no_replies(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path_regex(
            r"^/wiki/api/v2/(footer|inline)-comments/[^/]+/children$",
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "results": [], "_links": {} })),
        )
        .with_priority(10)
        .mount(server)
        .await;
}

#[tokio::test]
async fn comments_merge_footer_and_inline_lists() {
    let server = MockServer::start().await;
    mount_no_replies(&server).await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/pages/1001/footer-comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "10", "pageId": "1001",
                "version": { "number": 1, "createdAt": "2026-07-30T10:00:00Z", "authorId": "acc-2" },
                "body": { "storage": { "value": "<p>Nice page</p>" } }
            }],
            "_links": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/pages/1001/inline-comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "11", "pageId": "1001", "resolutionStatus": "resolved",
                "properties": { "inlineMarkerRef": "m-7",
                                "inlineOriginalSelection": "first week checklist" },
                "body": { "storage": { "value": "<p>Fixed</p>" } }
            }],
            "_links": {}
        })))
        .mount(&server)
        .await;

    let comments = client(&server)
        .list_comments(&PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0].kind, CommentKind::Footer);
    assert_eq!(comments[0].body_storage, "<p>Nice page</p>");
    assert!(comments[0].anchor.is_none());
    assert_eq!(comments[1].kind, CommentKind::Inline);
    assert!(comments[1].resolved);
    assert_eq!(
        comments[1].anchor.as_ref().unwrap().text,
        "first week checklist"
    );
}

/// Cloud lists only the top of each thread under the page; replies are read
/// from each comment's `children`, footer replies to any depth.
#[tokio::test]
async fn comment_listings_read_the_replies_of_each_thread() {
    let server = MockServer::start().await;
    mount_no_replies(&server).await;
    let comment = |id: &str, body: &str| json!({ "id": id, "pageId": "1001", "body": { "storage": { "value": body } } });
    let listing = |items: Vec<serde_json::Value>| {
        ResponseTemplate::new(200).set_body_json(json!({ "results": items, "_links": {} }))
    };
    for (route, items) in [
        (
            "/wiki/api/v2/pages/1001/footer-comments",
            vec![comment("10", "<p>Root</p>")],
        ),
        (
            "/wiki/api/v2/pages/1001/inline-comments",
            vec![comment("11", "<p>Inline</p>")],
        ),
        (
            "/wiki/api/v2/footer-comments/10/children",
            vec![comment("20", "<p>Reply</p>")],
        ),
        (
            "/wiki/api/v2/footer-comments/20/children",
            vec![comment("30", "<p>Deeper</p>")],
        ),
        (
            "/wiki/api/v2/inline-comments/11/children",
            vec![comment("21", "<p>Inline reply</p>")],
        ),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(listing(items))
            .mount(&server)
            .await;
    }

    let comments = client(&server)
        .list_comments(&PageId::new("1001"))
        .await
        .unwrap();
    let parent = |id: &str| {
        let c = comments
            .iter()
            .find(|c| c.id.as_str() == id)
            .unwrap_or_else(|| panic!("{id}"));
        (
            c.kind,
            c.parent_comment_id.as_ref().map(|p| p.as_str().to_string()),
        )
    };
    assert_eq!(comments.len(), 5, "{comments:?}");
    assert_eq!(parent("20"), (CommentKind::Footer, Some("10".into())));
    assert_eq!(parent("30"), (CommentKind::Footer, Some("20".into())));
    assert_eq!(parent("21"), (CommentKind::Inline, Some("11".into())));
}

/// Deleting a comment on Cloud leaves its replies: they are deleted first.
#[tokio::test]
async fn deleting_a_comment_deletes_its_replies_first() {
    let server = MockServer::start().await;
    mount_no_replies(&server).await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/footer-comments/10/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "id": "20", "body": { "storage": { "value": "<p>r</p>" } } }],
            "_links": {}
        })))
        .mount(&server)
        .await;
    for id in ["10", "20"] {
        Mock::given(method("DELETE"))
            .and(path(format!("/wiki/api/v2/footer-comments/{id}")))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
    }
    client(&server)
        .delete_comment(&confed_api::CommentId::new("10"), CommentKind::Footer)
        .await
        .unwrap();
    let deleted: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() == "DELETE")
        .map(|r| r.url.path().to_string())
        .collect();
    assert_eq!(
        deleted,
        [
            "/wiki/api/v2/footer-comments/20",
            "/wiki/api/v2/footer-comments/10"
        ]
    );
}

/// A reply names its parent and nothing else — Cloud refuses `pageId` beside
/// `parentCommentId` — and an inline thread's reply goes to the inline API.
#[tokio::test]
async fn replies_name_only_their_parent() {
    let server = MockServer::start().await;
    let refuse_both = |req: &Request| {
        let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
        if body.get("pageId").is_some() && body.get("parentCommentId").is_some() {
            return ResponseTemplate::new(400).set_body_json(json!({ "errors": [{
                "status": 400, "code": "INVALID_REQUEST_PARAMETER",
                "title": "Must specify one and only one of the following fields: pageId, \
                          blogPostId, attachmentId, customContentId, or parentCommentId"
            }]}));
        }
        let parent = body["parentCommentId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        ResponseTemplate::new(200).set_body_json(json!({
            "id": "99", "parentCommentId": parent,
            "body": { "storage": { "value": "<p>Agreed.</p>" } }
        }))
    };
    Mock::given(method("POST"))
        .and(path("/wiki/api/v2/footer-comments"))
        .respond_with(refuse_both)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/wiki/api/v2/inline-comments"))
        .respond_with(refuse_both)
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server);
    let page = PageId::new("1001");
    let reply = c
        .add_footer_comment(
            &page,
            "<p>Agreed.</p>",
            Some(&confed_api::CommentId::new("10")),
        )
        .await
        .unwrap();
    assert_eq!(reply.parent_comment_id.unwrap().as_str(), "10");
    assert_eq!(reply.page_id, page);
    let reply = c
        .add_inline_reply(&page, &confed_api::CommentId::new("11"), "<p>Agreed.</p>")
        .await
        .unwrap();
    assert_eq!(reply.kind, CommentKind::Inline);
    assert_eq!(reply.parent_comment_id.unwrap().as_str(), "11");
}

/// Cloud refuses a selection holding a non-breaking space with a bare 400;
/// the same text with a plain space is found. One refused anyway says what.
#[tokio::test]
async fn an_inline_selection_goes_with_plain_spaces() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/wiki/api/v2/inline-comments"))
        .respond_with(|req: &Request| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
            let text = body["inlineCommentProperties"]["textSelection"]
                .as_str()
                .unwrap_or("");
            if text.contains('\u{a0}') || text == "missing" {
                return ResponseTemplate::new(400).set_body_json(json!({ "errors": [{
                    "status": 400, "code": "INVALID_REQUEST_PARAMETER",
                    "title": "Can not create inline comment"
                }]}));
            }
            ResponseTemplate::new(200).set_body_json(json!({
                "id": "77", "body": { "storage": { "value": "<p>ok</p>" } },
                "properties": { "inlineMarkerRef": "m-77", "inlineOriginalSelection": text }
            }))
        })
        .mount(&server)
        .await;
    let c = client(&server);
    let anchor = |text: &str| InlineAnchor {
        text: text.into(),
        match_index: Some(0),
        match_count: Some(1),
        ..Default::default()
    };
    let posted = c
        .add_inline_comment(
            &PageId::new("1001"),
            &anchor("Team\u{a0}Handbook"),
            "<p>ok</p>",
        )
        .await
        .unwrap();
    assert_eq!(posted.anchor.unwrap().text, "Team Handbook");

    let err = c
        .add_inline_comment(&PageId::new("1001"), &anchor("missing"), "<p>ok</p>")
        .await
        .unwrap_err();
    let said = err.to_string();
    assert!(
        said.contains("\"missing\"") && said.contains("page 1001"),
        "{said}"
    );
}

#[tokio::test]
async fn inline_comment_creation_sends_the_anchor_selection() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/wiki/api/v2/inline-comments"))
        .and(body_json(json!({
            "pageId": "1001",
            "body": { "representation": "storage", "value": "<p>typo?</p>" },
            "inlineCommentProperties": {
                "textSelection": "first week checklist",
                "textSelectionMatchCount": 1,
                "textSelectionMatchIndex": 0
            }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "12", "pageId": "1001", "resolutionStatus": "open",
            "properties": { "inlineOriginalSelection": "first week checklist" },
            "body": { "storage": { "value": "<p>typo?</p>" } }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let anchor = InlineAnchor {
        text: "first week checklist".into(),
        ..Default::default()
    };
    let comment = client(&server)
        .add_inline_comment(&PageId::new("1001"), &anchor, "<p>typo?</p>")
        .await
        .unwrap();
    assert_eq!(comment.kind, CommentKind::Inline);
    assert!(!comment.resolved);
}

/// Cloud resolves footer comments too, through their own route: a comment
/// the inline route does not know is resolved there.
#[tokio::test]
async fn resolving_a_footer_comment_uses_the_footer_route() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/wiki/api/v2/inline-comments/30"))
        .respond_with(ResponseTemplate::new(404).set_body_string("not an inline comment"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/inline-comments/30"))
        .respond_with(ResponseTemplate::new(404).set_body_string("not an inline comment"))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/wiki/api/v2/footer-comments/30"))
        .and(body_json(json!({ "resolved": true })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "30" })))
        .expect(1)
        .mount(&server)
        .await;
    client(&server)
        .resolve_comment(&confed_api::CommentId::new("30"))
        .await
        .unwrap();
}

#[tokio::test]
async fn resolving_an_inline_comment_puts_resolved_true() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/wiki/api/v2/inline-comments/12"))
        .and(body_json(json!({ "resolved": true })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "12" })))
        .expect(1)
        .mount(&server)
        .await;

    client(&server)
        .resolve_comment(&confed_api::CommentId::new("12"))
        .await
        .unwrap();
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

    let c = client(&server);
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

#[tokio::test]
async fn a_401_maps_to_an_auth_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/user/current"))
        .respond_with(ResponseTemplate::new(401).set_body_string("Basic auth failed"))
        .mount(&server)
        .await;

    let err = client(&server).whoami().await.unwrap_err();
    assert!(matches!(err, ApiError::Auth(_)), "got {err:?}");
}

/// Cloud answers a wrong or revoked token with 403 on v1 ("Request rejected
/// because caller cannot access Confluence") and 404 on v2: both are an
/// authentication failure, not a missing permission or page.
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

    let c = client(&server);
    let err = c.whoami().await.unwrap_err();
    assert!(matches!(err, ApiError::Auth(_)), "got {err:?}");
    let space = SpaceId {
        key: "DOCS".into(),
        numeric: Some("1001".into()),
    };
    let err = c.list_pages(&space).await.unwrap_err();
    assert!(matches!(err, ApiError::Auth(_)), "got {err:?}");
}

/// A real 403 — the signed-in user lacks a permission — stays one.
#[tokio::test]
async fn a_permission_403_stays_forbidden() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/pages/1001"))
        .respond_with(ResponseTemplate::new(403).set_body_string("not permitted to view"))
        .mount(&server)
        .await;
    let err = client(&server)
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

    let user = client(&server).whoami().await.unwrap();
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
        // `RetryPolicy::immediate` allows three attempts in total.
        .expect(3)
        .mount(&server)
        .await;

    let err = client(&server).whoami().await.unwrap_err();
    assert!(matches!(err, ApiError::RateLimited(_)), "got {err:?}");
    assert!(err.is_transient());
}

#[tokio::test]
async fn attachments_list_upload_and_download() {
    let server = MockServer::start().await;
    let bytes: &[u8] = b"\x89PNG\r\n\x1a\nfake-image-bytes";

    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/pages/1001/attachments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "att-1", "title": "diagram.png", "pageId": "1001",
                "mediaType": "image/png", "fileSize": 21, "version": { "number": 2 },
                // Cloud hands back a link that omits the `/wiki` context path.
                "downloadLink": "/download/attachments/1001/diagram.png?version=2"
            }],
            "_links": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/download/attachments/1001/diagram.png"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.to_vec()))
        .expect(1)
        .mount(&server)
        .await;
    // v1 multipart upload: assert the body really is multipart with a `file` part.
    Mock::given(method("POST"))
        .and(path("/wiki/rest/api/content/1001/child/attachment"))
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
                || !body.contains("minorEdit")
                || file_part_type(req).as_deref() != Some("image/png")
            {
                return ResponseTemplate::new(400).set_body_string(format!(
                    "expected multipart with a file part, got {content_type}"
                ));
            }
            ResponseTemplate::new(200).set_body_json(json!({
                "results": [{
                    "id": "att-1", "title": "diagram.png", "type": "attachment",
                    "container": { "id": "1001", "type": "page" },
                    "version": { "number": 3 },
                    "extensions": { "mediaType": "image/png", "fileSize": 21 },
                    "_links": { "download": "/download/attachments/1001/diagram.png?version=3" }
                }],
                "size": 1
            }))
        })
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("diagram.png");
    tokio::fs::write(&source, bytes).await.unwrap();

    let c = client(&server);
    let listed = c.list_attachments(&PageId::new("1001")).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].filename, "diagram.png");
    assert_eq!(listed[0].version, 2);
    assert_eq!(listed[0].file_size, Some(21));

    let dest = dir.path().join("nested/out.png");
    let written = c.download_attachment(&listed[0], &dest).await.unwrap();
    assert_eq!(written, bytes.len() as u64);
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), bytes);

    let uploaded = c
        .upload_attachment(&PageId::new("1001"), &source, None)
        .await
        .unwrap();
    assert_eq!(uploaded.id, AttachmentId::new("att-1"));
    assert_eq!(uploaded.version, 3);
    assert_eq!(uploaded.page_id, PageId::new("1001"));
}

/// The Content-Type of a multipart body's `file` part, if it has one.
fn file_part_type(req: &Request) -> Option<String> {
    let body = String::from_utf8_lossy(&req.body).to_string();
    let part = body.split("name=\"file\"").nth(1)?;
    let headers = part.split("\r\n\r\n").next()?;
    headers
        .lines()
        .find_map(|l| {
            l.strip_prefix("Content-Type: ")
                .or_else(|| l.strip_prefix("content-type: "))
        })
        .map(|t| t.trim().to_string())
}

/// As Cloud does: a new version of an attachment is refused with 415 when
/// its file part has no Content-Type (the first upload is not, but stores
/// the file as `application/octet-stream`).
#[tokio::test]
async fn replacing_an_attachment_posts_to_the_data_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(
            "/wiki/rest/api/content/1001/child/attachment/att-1/data",
        ))
        .respond_with(|req: &Request| match file_part_type(req) {
            Some(t) if t == "image/png" => ResponseTemplate::new(200).set_body_json(json!({
                "id": "att-1", "title": "diagram.png", "type": "attachment",
                "container": { "id": "1001", "type": "page" },
                "version": { "number": 4 },
                "extensions": { "mediaType": "image/png", "fileSize": 3 }
            })),
            other => ResponseTemplate::new(415)
                .set_body_string(format!("Unsupported Media Type: file part type {other:?}")),
        })
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("diagram.png");
    tokio::fs::write(&source, b"abc").await.unwrap();

    let uploaded = client(&server)
        .upload_attachment(
            &PageId::new("1001"),
            &source,
            Some(&AttachmentId::new("att-1")),
        )
        .await
        .unwrap();
    assert_eq!(uploaded.version, 4);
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
async fn capabilities_advertise_the_cloud_feature_set() {
    let server = MockServer::start().await;
    let c = client(&server);
    let caps = c.capabilities();
    assert!(caps.inline_comment_create);
    assert!(caps.comment_resolve);
    assert!(caps.adf);
    assert_eq!(
        c.page_url(&PageId::new("1001"), "DOCS"),
        format!("{}/wiki/spaces/DOCS/pages/1001", server.uri())
    );
}

/// v2 lists comments page by page only, so the comments changed across a space
/// are asked of CQL, which v1 still serves — by key, even when only the
/// numeric id is at hand.
#[tokio::test]
async fn recent_comment_activity_searches_the_space_by_key() {
    let server = MockServer::start().await;
    mount_space_lookup(&server).await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/search"))
        .and(query_param(
            "cql",
            r#"space = "DOCS" and type = comment and lastmodified >= now("-20m")"#,
        ))
        .and(query_param("expand", "content.container"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "content": {
                    "id": "2001", "type": "comment", "status": "current",
                    "container": { "id": "1001", "type": "page", "title": "Team Handbook" }
                },
                "title": "Re: Team Handbook",
                "url": "/spaces/DOCS/pages/1001/Team+Handbook?focusedCommentId=2001",
                "lastModified": "2026-08-30T09:00:00.000Z"
            }],
            "start": 0, "limit": 100, "size": 1, "_links": {}
        })))
        .expect(2)
        .mount(&server)
        .await;

    let c = client(&server);
    for space in [
        SpaceId::from_key("DOCS"),
        SpaceId {
            key: String::new(),
            numeric: Some("500".into()),
        },
    ] {
        let activity = c.recent_comment_activity(&space, 20).await.unwrap();
        assert_eq!(activity, CommentActivity::Pages(vec![PageId::new("1001")]));
    }
}

/// The same for attachments: v2 lists them page by page, so the pages with a
/// file added or replaced are asked of CQL too.
#[tokio::test]
async fn recent_attachment_activity_searches_the_space_by_key() {
    let server = MockServer::start().await;
    mount_space_lookup(&server).await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/search"))
        .and(query_param(
            "cql",
            r#"space = "DOCS" and type = attachment and lastmodified >= now("-20m")"#,
        ))
        .and(query_param("expand", "content.container"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "content": {
                    "id": "att3001", "type": "attachment", "status": "current",
                    "title": "diagram.png",
                    "container": { "id": "1001", "type": "page", "title": "Team Handbook" }
                },
                "title": "diagram.png",
                "url": "/spaces/DOCS/pages/1001/Team+Handbook?preview=%2F1001%2F3001%2Fdiagram.png",
                "lastModified": "2026-08-30T09:00:00.000Z"
            }],
            "start": 0, "limit": 100, "size": 1, "_links": {}
        })))
        .expect(2)
        .mount(&server)
        .await;

    let c = client(&server);
    for space in [
        SpaceId::from_key("DOCS"),
        SpaceId {
            key: String::new(),
            numeric: Some("500".into()),
        },
    ] {
        let activity = c.recent_attachment_activity(&space, 20).await.unwrap();
        assert_eq!(activity, ContentActivity::Pages(vec![PageId::new("1001")]));
    }
}

// ------------------------------------------------------- administration ---

/// Groups are written by id: the picker turns a name into one.
async fn mount_group_picker(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/group/picker"))
        .and(query_param("query", "writers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                { "type": "group", "name": "writers-archive", "id": "g-2" },
                { "type": "group", "name": "writers", "id": "g-1" }
            ],
            "start": 0, "limit": 200, "size": 2
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn groups_are_changed_by_the_id_their_name_resolves_to() {
    let server = MockServer::start().await;
    mount_group_picker(&server).await;
    Mock::given(method("POST"))
        .and(path("/wiki/rest/api/group/userByGroupId"))
        .and(query_param("groupId", "g-1"))
        .and(body_json(json!({ "accountId": "5b10ac" })))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/wiki/rest/api/group/by-id"))
        .and(query_param("id", "g-1"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server);
    c.add_group_member("writers", "5b10ac").await.unwrap();
    c.delete_group("writers").await.unwrap();
    let err = c.delete_group("editors").await.unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "{err}");
}

#[tokio::test]
async fn a_site_without_roles_grants_permissions() {
    let server = MockServer::start().await;
    let c = client(&server);
    assert_eq!(
        c.space_role_mode().await.unwrap(),
        confed_api::RoleMode::Permissions
    );

    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/space-role-mode"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "mode": "ROLES" })))
        .mount(&server)
        .await;
    assert_eq!(
        c.space_role_mode().await.unwrap(),
        confed_api::RoleMode::Roles
    );
}

#[tokio::test]
async fn a_grant_posts_one_permission_per_operation() {
    let server = MockServer::start().await;
    mount_group_picker(&server).await;
    for (key, target) in [("read", "space"), ("create", "page")] {
        Mock::given(method("POST"))
            .and(path("/wiki/rest/api/space/DOCS/permission"))
            .and(body_json(json!({
                "subject": { "type": "group", "identifier": "g-1" },
                "operation": { "key": key, "target": target }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 7 })))
            .expect(1)
            .mount(&server)
            .await;
    }

    let ops = [
        confed_api::SpaceOperation::new("space", "read"),
        confed_api::SpaceOperation::new("page", "create"),
    ];
    client(&server)
        .grant_space_permissions("DOCS", &confed_api::Subject::Group("writers".into()), &ops)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_revoke_deletes_only_what_it_names_and_nothing_when_one_is_missing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces"))
        .and(query_param("keys", "DOCS"))
        .respond_with(ResponseTemplate::new(200).set_body_json(space_body()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces/500/permissions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                { "id": "p1", "principal": { "type": "user", "id": "5b10ac" },
                  "operation": { "key": "read", "targetType": "space" } },
                { "id": "p2", "principal": { "type": "user", "id": "5b10ac" },
                  "operation": { "key": "create", "targetType": "page" } },
                { "id": "p3", "principal": { "type": "user", "id": "7c20bd" },
                  "operation": { "key": "create", "targetType": "page" } }
            ],
            "_links": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/wiki/rest/api/space/DOCS/permission/p2"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server);
    let alice = confed_api::Subject::User("5b10ac".into());
    c.revoke_space_permissions(
        "DOCS",
        &alice,
        &[confed_api::SpaceOperation::new("page", "create")],
    )
    .await
    .unwrap();
    // `comment:create` is not granted: nothing at all is deleted.
    let err = c
        .revoke_space_permissions(
            "DOCS",
            &alice,
            &[
                confed_api::SpaceOperation::new("page", "create"),
                confed_api::SpaceOperation::new("comment", "create"),
            ],
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "{err}");
}

#[tokio::test]
async fn a_role_is_assigned_with_an_array_and_taken_away_without_a_role() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces"))
        .and(query_param("keys", "DOCS"))
        .respond_with(ResponseTemplate::new(200).set_body_json(space_body()))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/wiki/api/v2/spaces/500/role-assignments"))
        .and(body_json(json!([
            { "principal": { "principalType": "USER", "principalId": "5b10ac" }, "roleId": "r-viewer" }
        ])))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [] })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/wiki/api/v2/spaces/500/role-assignments"))
        .and(body_json(json!([
            { "principal": { "principalType": "USER", "principalId": "5b10ac" } }
        ])))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [] })))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server);
    let alice = confed_api::Subject::User("5b10ac".into());
    c.set_space_role("DOCS", &alice, Some("r-viewer"))
        .await
        .unwrap();
    c.set_space_role("DOCS", &alice, None).await.unwrap();
}

#[tokio::test]
async fn cloud_users_are_the_organizations_to_create() {
    let server = MockServer::start().await;
    let err = client(&server)
        .create_user(&confed_api::NewUser {
            username: "alice".into(),
            full_name: "Alice Ng".into(),
            email: "alice@example.com".into(),
            password: None,
            notify: true,
        })
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Unsupported { .. }), "{err}");
    assert!(err.to_string().contains("admin.atlassian.com"), "{err}");
}

// -------------------------------------------------------- creating spaces ---

#[tokio::test]
async fn a_space_is_created_through_v2_and_a_404_is_a_missing_permission() {
    use confed_api::{NewSpace, Probe, SpaceRefusal};
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/wiki/api/v2/spaces"))
        .and(body_json(json!({
            "key": "NOTES", "name": "Notes",
            "description": { "value": "Shared notes", "representation": "plain" },
            "createPrivateSpace": true,
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": "600", "key": "NOTES", "name": "Notes", "type": "global", "status": "current",
            "homepageId": "9001",
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/wiki/api/v2/spaces"))
        .and(body_json(json!({ "key": "PRIV", "name": "Private" })))
        .respond_with(ResponseTemplate::new(404).set_body_string(""))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/rest/api/user/current"))
        .and(query_param("expand", "operations"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "accountId": "9000000aaa",
            "operations": [{ "operation": "use", "targetType": "application" },
                           { "operation": "create", "targetType": "space" }],
        })))
        .mount(&server)
        .await;

    let cloud = client(&server);
    let space = cloud
        .create_space(&NewSpace {
            key: "NOTES".into(),
            name: "Notes".into(),
            description: Some("Shared notes".into()),
            private: true,
        })
        .await
        .unwrap();
    assert_eq!(space.homepage_id.as_ref().map(|p| p.as_str()), Some("9001"));
    let e = cloud
        .create_space(&NewSpace {
            key: "PRIV".into(),
            name: "Private".into(),
            description: None,
            private: false,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(
            e,
            ApiError::SpaceRefused {
                reason: SpaceRefusal::NoPermission,
                ..
            }
        ),
        "{e:?}"
    );
    assert_eq!(cloud.probe_create_space().await.unwrap(), Probe::Available);
}

#[tokio::test]
async fn an_archived_space_is_found_by_its_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces"))
        .and(query_param("status", "archived"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "results": [
            { "id": "504", "key": "OLD", "name": "Old Notes", "status": "archived" }
        ] })),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [] })))
        .mount(&server)
        .await;
    let found = client(&server).find_space("OLD").await.unwrap().unwrap();
    assert_eq!(found.status.as_deref(), Some("archived"));
}
