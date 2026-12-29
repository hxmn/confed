use crate::instance::client;
use confed_api::{CommentId, CommentKind, ConfluenceClient, PageId};
use serde_json::json;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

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
        .unwrap()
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
        .unwrap()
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

    let c = client(&server).unwrap();
    c.update_comment(&CommentId::new("77"), CommentKind::Inline, "<p>new</p>")
        .await
        .unwrap();
    c.delete_comment(&CommentId::new("77"), CommentKind::Inline)
        .await
        .unwrap();
}
