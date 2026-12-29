use crate::instance::client;
use confed_api::{ApiError, Attachment, AttachmentId, ConfluenceClient, PageId};
use serde_json::json;
use wiremock::matchers::{header_exists, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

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

    let c = client(&server).unwrap();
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
