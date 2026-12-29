use crate::workspace_harness::{
    attachment_reads, both_flavors, listed_files, pull_page, pull_with, push_attachments, updates,
    Harness,
};
use confed_api::{CommentKind, Flavor};
use confed_core::sync::{PullOptions, ATTACHMENTS_CHECKED_AT_KEY, COMMENTS_CHECKED_AT_KEY};
use confed_core::worktree::PageState;

both_flavors!(
    a_file_attached_on_the_server_is_pulled,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Diagrams", None, "<p>See the files.</p>");
        h.mock.seed_page("1002", "Quiet", None, "<p>Body.</p>");
        h.mock
            .attach_directly("1002", "settled.txt", b"nobody touches this one");
        h.pull().await.unwrap();
        assert!(
            listed_files(&h, "Diagrams.md").unwrap().is_empty(),
            "nothing is listed"
        );

        h.mock.age_attachments(24 * 60);
        h.mock
            .attach_directly("1001", "report.pdf", b"quarterly numbers");
        assert_eq!(h.mock.page_version("1001"), Some(1));
        let quiet_reads = attachment_reads(&h, "1002");

        let outcome = h.pull().await.unwrap();
        assert_eq!(
            updates(&outcome),
            [("1001", vec!["attachments"])],
            "{outcome:?}"
        );
        assert_eq!(
            outcome.updated[0].from_version,
            outcome.updated[0].to_version
        );
        assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
        assert!(outcome.warnings.is_empty(), "{outcome:?}");
        assert_eq!(
            std::fs::read(h.path(".Diagrams/report.pdf")).unwrap(),
            b"quarterly numbers"
        );
        assert_eq!(listed_files(&h, "Diagrams.md").unwrap(), ["report.pdf"]);
        assert_eq!(
            h.status("1001").unwrap(),
            PageState::Unchanged,
            "an attachment is not a page edit"
        );
        assert_eq!(
            attachment_reads(&h, "1002"),
            quiet_reads,
            "only that page is listed again"
        );

        let plan = h.engine.plan_push(&h.ws, &push_attachments()).unwrap();
        assert!(plan.is_empty(), "{plan:?}");
        let written = std::fs::metadata(h.path("Diagrams.md"))
            .unwrap()
            .modified()
            .unwrap();
        let again = h.pull().await.unwrap();
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(again.attachments_downloaded, 0);
        assert_eq!(
            std::fs::metadata(h.path("Diagrams.md"))
                .unwrap()
                .modified()
                .unwrap(),
            written
        );
    }
);

both_flavors!(
    a_file_uploaded_in_a_comment_is_pulled,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.pull().await.unwrap();
        h.mock.age_attachments(24 * 60);
        h.mock.age_comments(24 * 60);

        h.mock
            .attach_directly("1001", "screenshot.png", b"png bytes");
        h.mock.seed_comment(
        "1001",
        "<p>Like this: <ac:image><ri:attachment ri:filename=\"screenshot.png\"/></ac:image></p>",
        CommentKind::Footer,
    );
        assert_eq!(h.mock.page_version("1001"), Some(1));

        let outcome = h.pull().await.unwrap();
        assert_eq!(
            updates(&outcome),
            [("1001", vec!["attachments", "comments"])],
            "{outcome:?}"
        );
        assert!(
            outcome.warnings.is_empty(),
            "the file the comment shows is here: {outcome:?}"
        );
        assert_eq!(
            std::fs::read(h.path(".Discussed/screenshot.png")).unwrap(),
            b"png bytes"
        );
        assert_eq!(
            listed_files(&h, "Discussed.md").unwrap(),
            ["screenshot.png"]
        );
        assert!(h
            .read(".Discussed/comments.md")
            .unwrap()
            .contains("screenshot.png"));
        assert!(h.pull().await.unwrap().is_empty(), "and then it is settled");
    }
);

both_flavors!(
    an_attachment_deleted_on_the_server_is_removed_here,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Diagrams", None, "<p>See the files.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Body.</p>");
        let gone = h.mock.attach_directly("1001", "old.png", b"to be deleted");
        h.mock.attach_directly("1001", "kept.png", b"stays");
        h.pull().await.unwrap();
        assert_eq!(
            listed_files(&h, "Diagrams.md").unwrap(),
            ["kept.png", "old.png"]
        );
        h.mock.age_attachments(24 * 60);
        h.mock.delete_attachment_directly(&gone);

        assert!(h.pull().await.unwrap().is_empty());
        assert!(h.path(".Diagrams/old.png").exists());

        h.mock.break_attachment_search(true);
        let other_reads = attachment_reads(&h, "1002");
        let outcome = pull_page(&mut h, "Diagrams.md").await.unwrap();
        assert_eq!(
            updates(&outcome),
            [("1001", vec!["attachments"])],
            "{outcome:?}"
        );
        assert_eq!(outcome.attachments_removed, 1, "{outcome:?}");
        assert_eq!(
            outcome.warnings.len(),
            1,
            "only the search is complained about: {outcome:?}"
        );
        assert!(
            outcome.warnings[0].contains("which attachments changed"),
            "{outcome:?}"
        );
        assert!(
            !h.path(".Diagrams/old.png").exists(),
            "the local copy is removed"
        );
        assert_eq!(
            std::fs::read(h.path(".Diagrams/kept.png")).unwrap(),
            b"stays"
        );
        assert_eq!(listed_files(&h, "Diagrams.md").unwrap(), ["kept.png"]);
        assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 1);
        assert_eq!(
            attachment_reads(&h, "1002"),
            other_reads,
            "a page not named is not listed"
        );

        h.mock.break_attachment_search(false);
        let settled = pull_page(&mut h, "1001").await.unwrap();
        assert!(
            settled.is_empty() && settled.warnings.is_empty(),
            "{settled:?}"
        );
        assert!(h
            .engine
            .plan_push(&h.ws, &push_attachments())
            .unwrap()
            .is_empty());
    }
);

#[tokio::test]
async fn force_and_reset_list_attachments_whatever_the_page_version() {
    for reset in [false, true] {
        let mut h = Harness::new(Flavor::DataCenter).unwrap();
        h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
        let only = h.mock.attach_directly("1001", "only.png", b"the only file");
        h.pull().await.unwrap();
        h.mock.age_attachments(24 * 60);
        h.mock.delete_attachment_directly(&only);

        let opts = PullOptions {
            force: !reset,
            reset,
            ..PullOptions::everything()
        };
        let outcome = pull_with(&mut h, opts).await.unwrap();
        assert_eq!(outcome.attachments_removed, 1, "reset={reset}: {outcome:?}");
        assert!(!h.path(".Diagrams/only.png").exists(), "reset={reset}");
        assert!(
            listed_files(&h, "Diagrams.md").unwrap().is_empty(),
            "reset={reset}"
        );
    }
}

#[tokio::test]
async fn a_new_version_of_an_attachment_replaces_the_local_copy() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"first");
    h.mock
        .attach_directly("1001", "steady.png", b"never changes");
    h.pull().await.unwrap();
    h.mock.age_attachments(24 * 60);
    let steady = std::fs::metadata(h.path(".Diagrams/steady.png"))
        .unwrap()
        .modified()
        .unwrap();

    h.mock
        .attach_directly("1001", "chart.png", b"second, longer");
    let outcome = h.pull().await.unwrap();
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Diagrams/chart.png")).unwrap(),
        b"second, longer"
    );
    assert_eq!(
        std::fs::metadata(h.path(".Diagrams/steady.png"))
            .unwrap()
            .modified()
            .unwrap(),
        steady
    );
    let record = &h.ws.state().page_attachments("1001").unwrap()[0];
    assert_eq!((record.version, record.downloaded), (2, true));
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn an_edited_page_keeps_the_attachments_it_already_has() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"bytes");
    let first = h.pull().await.unwrap();
    assert_eq!(first.attachments_downloaded, 1);

    h.mock.remote_edit("1001", "<p>Body, edited.</p>");
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.updated.len(), 1, "{outcome:?}");
    assert_eq!(outcome.attachments_downloaded, 0, "{outcome:?}");
    assert_eq!(listed_files(&h, "Diagrams.md").unwrap(), ["chart.png"]);
}

#[tokio::test]
async fn a_quiet_pull_lists_no_attachments() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    for i in 1..=3 {
        h.mock.seed_page(
            &format!("100{i}"),
            &format!("Page {i}"),
            None,
            "<p>Body.</p>",
        );
        h.mock
            .attach_directly(&format!("100{i}"), "settled.txt", b"settled");
    }
    h.pull().await.unwrap();
    h.mock.age_attachments(24 * 60);

    let before = h.mock.attachment_listings().len();
    let outcome = h.pull().await.unwrap();
    assert!(outcome.is_empty(), "{outcome:?}");
    assert_eq!(
        h.mock.attachment_listings().len(),
        before,
        "{:?}",
        h.mock.attachment_listings()
    );
}

#[tokio::test]
async fn a_workspace_from_before_the_check_lists_every_pages_attachments_once() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.seed_page("1002", "Quiet", None, "<p>Body.</p>");
    h.pull().await.unwrap();

    h.mock
        .attach_directly("1001", "old-news.pdf", b"attached long ago");
    h.mock.age_attachments(400 * 24 * 60);
    h.ws.state()
        .delete_meta(ATTACHMENTS_CHECKED_AT_KEY)
        .unwrap();
    assert!(h
        .ws
        .state()
        .get_meta(COMMENTS_CHECKED_AT_KEY)
        .unwrap()
        .is_some());
    let comment_reads = h.mock.comment_listings().len();

    let outcome = h.pull().await.unwrap();
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert!(h.path(".Diagrams/old-news.pdf").exists());
    assert!(h
        .ws
        .state()
        .get_meta(ATTACHMENTS_CHECKED_AT_KEY)
        .unwrap()
        .is_some());
    assert_eq!(
        h.mock.comment_listings().len(),
        comment_reads,
        "the comments had been checked"
    );

    let reads = h.mock.attachment_listings().len();
    h.pull().await.unwrap();
    assert_eq!(h.mock.attachment_listings().len(), reads, "once is enough");
}
