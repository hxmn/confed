use crate::workspace_harness::{push_attachments, updates, Harness};
use confed_api::{Flavor, PageId};
use confed_core::sync::PushOptions;

#[tokio::test]
async fn a_partial_download_is_never_a_push_candidate() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the video.</p>");
    h.pull().await.unwrap();

    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/video.webm"), b"the whole thing").unwrap();
    std::fs::write(h.path(".Diagrams/.video.webm.confed-part"), b"the whole").unwrap();
    std::fs::write(h.path(".Diagrams/video.webm.confed-part"), b"the whole").unwrap();

    let opts = PushOptions {
        with_attachments: true,
        ..Default::default()
    };

    let plan = h.engine.plan_push(&h.ws, &opts).expect("plan");
    let planned: Vec<String> = plan
        .attachment_ops
        .iter()
        .map(|op| op.file.clone())
        .collect();
    assert_eq!(
        planned,
        vec![".Diagrams/video.webm".to_string()],
        "--dry-run lists the real attachment and nothing else: {planned:?}"
    );

    let outcome = h.engine.push(&mut h.ws, &opts).await.expect("push");
    assert_eq!(
        outcome.attachments_uploaded,
        vec![".Diagrams/video.webm".to_string()]
    );

    let remote = h
        .engine
        .client()
        .list_attachments(&PageId::new("1001"))
        .await
        .unwrap();
    let names: Vec<&str> = remote.iter().map(|a| a.filename.as_str()).collect();
    assert_eq!(
        names,
        vec!["video.webm"],
        "no scratch file reached Confluence"
    );
}

#[tokio::test]
async fn pull_sweeps_partial_downloads_left_behind() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await.unwrap();

    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/diagram.png"), b"content").unwrap();
    h.engine
        .push(
            &mut h.ws,
            &PushOptions {
                with_attachments: true,
                ..Default::default()
            },
        )
        .await
        .expect("push");

    std::fs::write(h.path(".Diagrams/.diagram.png.confed-part"), b"conte").unwrap();
    std::fs::write(h.path(".Diagrams/video.webm.confed-part"), b"half a video").unwrap();

    h.mock.remote_edit("1001", "<p>See the diagram, again.</p>");
    h.pull().await.unwrap();

    assert!(!h.path(".Diagrams/.diagram.png.confed-part").exists());
    assert!(!h.path(".Diagrams/video.webm.confed-part").exists());
    assert!(
        h.path(".Diagrams/diagram.png").exists(),
        "the real attachment is untouched"
    );
}

#[tokio::test]
async fn a_failed_download_is_reported_and_retried() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "big.bin", b"a lot of bytes");
    h.mock.attach_directly("1001", "small.txt", b"few");
    h.mock.break_download("big.bin", true);

    let outcome = h.pull().await.unwrap();
    assert_eq!(
        outcome.created.len(),
        1,
        "the page is written all the same: {outcome:?}"
    );
    assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert!(outcome.warnings[0].contains(".Diagrams/big.bin: could not be downloaded"));
    assert!(h.path(".Diagrams/small.txt").exists());
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .is_empty());

    h.mock.break_download("big.bin", false);
    h.mock.age_attachments(24 * 60);
    let outcome = h.pull().await.unwrap();
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(h.path(".Diagrams/big.bin")).unwrap(),
        b"a lot of bytes"
    );
}
