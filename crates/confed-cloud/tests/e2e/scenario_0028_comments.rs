use crate::site::client;
use confed_api::{CommentId, CommentKind, ConfluenceClient, InlineAnchor, PageId};
use serde_json::json;
use wiremock::matchers::{body_json, method, path, path_regex};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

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
        .unwrap()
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
        .unwrap()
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
        .unwrap()
        .delete_comment(&CommentId::new("10"), CommentKind::Footer)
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

    let c = client(&server).unwrap();
    let page = PageId::new("1001");
    let reply = c
        .add_footer_comment(&page, "<p>Agreed.</p>", Some(&CommentId::new("10")))
        .await
        .unwrap();
    assert_eq!(reply.parent_comment_id.unwrap().as_str(), "10");
    assert_eq!(reply.page_id, page);
    let reply = c
        .add_inline_reply(&page, &CommentId::new("11"), "<p>Agreed.</p>")
        .await
        .unwrap();
    assert_eq!(reply.kind, CommentKind::Inline);
    assert_eq!(reply.parent_comment_id.unwrap().as_str(), "11");
}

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
    let c = client(&server).unwrap();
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
        .unwrap()
        .add_inline_comment(&PageId::new("1001"), &anchor, "<p>typo?</p>")
        .await
        .unwrap();
    assert_eq!(comment.kind, CommentKind::Inline);
    assert!(!comment.resolved);
}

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
        .unwrap()
        .resolve_comment(&CommentId::new("30"))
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
        .unwrap()
        .resolve_comment(&CommentId::new("12"))
        .await
        .unwrap();
}
