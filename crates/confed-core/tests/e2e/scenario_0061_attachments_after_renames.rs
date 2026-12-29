use crate::workspace_harness::{listed_files, push_attachments, Harness};
use confed_api::Flavor;
use confed_core::sync::PullOptions;

#[tokio::test]
async fn a_renamed_page_keeps_its_attachments_and_loses_the_deleted_ones() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Before", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "kept.png", b"stays");
    let gone = h.mock.attach_directly("1001", "old.png", b"goes");
    h.pull().await.unwrap();
    h.mock.age_attachments(24 * 60);

    h.mock.rename_page("1001", "After");
    h.mock.delete_attachment_directly(&gone);
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.moved.len(), 1, "{outcome:?}");
    assert_eq!(
        (outcome.attachments_downloaded, outcome.attachments_removed),
        (0, 1)
    );
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(std::fs::read(h.path(".After/kept.png")).unwrap(), b"stays");
    assert!(
        !h.path(".After/old.png").exists(),
        "the deleted attachment's copy did not move in"
    );
    assert!(!h.path(".Before").exists());
    assert_eq!(listed_files(&h, "After.md").unwrap(), ["kept.png"]);
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn pages_that_swap_titles_keep_their_attachments() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Alpha", None, "<p>First.</p>");
    h.mock.seed_page("1002", "Beta", None, "<p>Second.</p>");
    h.mock
        .attach_directly("1001", "alpha.png", b"of the first page");
    h.mock
        .attach_directly("1002", "beta.png", b"of the second page");
    h.pull().await.unwrap();
    h.mock.age_attachments(24 * 60);

    h.mock.rename_page("1001", "Temporary");
    h.mock.rename_page("1002", "Alpha");
    h.mock.rename_page("1001", "Beta");
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.moved.len(), 2, "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Beta/alpha.png")).unwrap(),
        b"of the first page"
    );
    assert_eq!(
        std::fs::read(h.path(".Alpha/beta.png")).unwrap(),
        b"of the second page"
    );
    let plan = h.engine.plan_push(&h.ws, &push_attachments()).unwrap();
    assert!(
        plan.attachment_ops
            .iter()
            .all(|op| op.kind != confed_core::sync::AttachmentOpKind::Delete),
        "no attachment is taken for removed: {plan:?}"
    );
}

#[tokio::test]
async fn pages_that_swap_titles_do_not_swap_attachments_of_the_same_name() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Alpha", None, "<p>First.</p>");
    h.mock.seed_page("1002", "Beta", None, "<p>Second.</p>");
    h.mock
        .attach_directly("1001", "image.png", b"of the first page");
    h.mock
        .attach_directly("1002", "image.png", b"of the second page");
    h.pull().await.unwrap();
    h.mock.age_attachments(24 * 60);

    h.mock.rename_page("1001", "Temporary");
    h.mock.rename_page("1002", "Alpha");
    h.mock.rename_page("1001", "Beta");
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.moved.len(), 2, "{outcome:?}");
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Beta/image.png")).unwrap(),
        b"of the first page"
    );
    assert_eq!(
        std::fs::read(h.path(".Alpha/image.png")).unwrap(),
        b"of the second page"
    );
    let plan = h.engine.plan_push(&h.ws, &push_attachments()).unwrap();
    assert!(
        plan.attachment_ops.is_empty(),
        "nothing to push over anything: {plan:?}"
    );
}

#[tokio::test]
async fn a_page_taking_over_anothers_title_keeps_its_own_attachments() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Alpha", None, "<p>First.</p>");
    h.mock.seed_page("1002", "Beta", None, "<p>Second.</p>");
    h.mock
        .attach_directly("1001", "image.png", b"of the first page");
    h.mock
        .attach_directly("1002", "image.png", b"of the second page");
    h.pull().await.unwrap();
    h.mock.age_attachments(24 * 60);

    h.mock.rename_page("1002", "Gamma");
    h.mock.rename_page("1001", "Beta");
    let outcome = h.pull().await.unwrap();
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Beta/image.png")).unwrap(),
        b"of the first page"
    );
    assert_eq!(
        std::fs::read(h.path(".Gamma/image.png")).unwrap(),
        b"of the second page"
    );
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .attachment_ops
        .is_empty());
}

#[tokio::test]
async fn a_pull_that_fails_after_a_rename_leaves_that_page_its_attachments() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Before", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "kept.png", b"stays");
    h.pull().await.unwrap();
    h.mock.age_attachments(24 * 60);

    h.mock.rename_page("1001", "After");
    h.mock.seed_page("1002", "Blocked", None, "<p>Body.</p>");
    std::fs::create_dir_all(h.path("Blocked.md/in-the-way")).unwrap();
    let failed = h.engine.pull(&mut h.ws, &PullOptions::everything()).await;
    assert!(failed.is_err(), "the pull cannot finish: {failed:?}");

    assert!(
        h.path("After.md").exists(),
        "the renamed page was written before the failure"
    );
    assert_eq!(std::fs::read(h.path(".After/kept.png")).unwrap(), b"stays");
    let plan = h.engine.plan_push(&h.ws, &push_attachments()).unwrap();
    assert!(
        plan.attachment_ops.is_empty(),
        "no attachment reads as removed: {plan:?}"
    );

    std::fs::remove_dir_all(h.path("Blocked.md")).unwrap();
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.attachments_downloaded, 0, "{outcome:?}");
    assert!(h.path("Blocked.md").is_file());
    assert_eq!(std::fs::read(h.path(".After/kept.png")).unwrap(), b"stays");
}
