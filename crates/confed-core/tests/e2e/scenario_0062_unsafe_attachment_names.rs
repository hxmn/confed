use crate::workspace_harness::{listed_files, pull_with, push_attachments, Harness};
use confed_api::{CommentKind, Flavor};
use confed_core::sync::PullOptions;

#[tokio::test]
async fn an_attachment_whose_name_is_not_a_file_name_is_left_out() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    h.mock
        .attach_directly("1001", "../Escaped.md", b"not a page");
    h.mock
        .attach_directly("1001", "comments.md", b"not the comments");
    h.mock
        .attach_directly("1001", "fine.txt", b"an ordinary file");

    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
    assert!(!h.path("Escaped.md").exists());
    assert!(h
        .read(".Diagrams/comments.md")
        .unwrap()
        .contains("A comment."));
    assert_eq!(listed_files(&h, "Diagrams.md").unwrap(), ["fine.txt"]);
}

#[tokio::test]
async fn an_unstorable_name_from_an_older_workspace_is_dropped_without_removing_anything() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock
        .seed_page("1002", "Other", None, "<p>Another page.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    h.pull().await.unwrap();
    let hash = |file: &str| confed_core::attachments::file_sha256(&h.path(file)).unwrap();
    for (id, name, file) in [
        ("9001", "comments.md", ".Diagrams/comments.md"),
        ("9002", "../Other.md", "Other.md"),
    ] {
        h.ws.state()
            .upsert_attachment(&confed_core::state::AttachmentRecord {
                attachment_id: id.into(),
                page_id: "1001".into(),
                filename: name.into(),
                media_type: None,
                file_size: Some(1),
                version: 1,
                sha256: Some(hash(file)),
                downloaded: true,
            })
            .unwrap();
    }

    let forced = pull_with(
        &mut h,
        PullOptions {
            force: true,
            ..PullOptions::everything()
        },
    )
    .await
    .unwrap();
    assert_eq!(forced.attachments_removed, 0, "{forced:?}");
    assert!(h
        .read(".Diagrams/comments.md")
        .unwrap()
        .contains("A comment."));
    assert!(h.read("Other.md").unwrap().contains("Another page."));
    assert!(
        h.ws.state().page_attachments("1001").unwrap().is_empty(),
        "the attachment is forgotten"
    );
    assert!(
        h.ws.state().removed_attachments("1001").unwrap().is_empty(),
        "nothing waits to be deleted"
    );
}

#[tokio::test]
async fn a_dot_named_attachment_is_pulled_and_not_taken_for_removed() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock
        .attach_directly("1001", ".editorconfig", b"root = true");
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
    assert!(h.path(".Diagrams/.editorconfig").exists());
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .is_empty());
}
