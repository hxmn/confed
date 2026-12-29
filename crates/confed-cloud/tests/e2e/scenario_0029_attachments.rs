use crate::site::client;
use confed_api::{ApiError, Attachment, AttachmentId, ConfluenceClient, PageId};
use serde_json::json;
use wiremock::matchers::{header_exists, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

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

    let c = client(&server).unwrap();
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
        .unwrap()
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
        .unwrap()
        .download_attachment(&attachment, &dir.path().join("x.bin"))
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "got {err:?}");
}
