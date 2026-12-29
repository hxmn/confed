use crate::workspace_harness::{
    both_flavors, comment_reads, comment_updates, last_checked_minutes_ago, Harness, COMMENTED,
};
use confed_api::{CommentKind, Flavor};
use confed_core::sync::COMMENTS_CHECKED_AT_KEY;
use confed_core::worktree::PageState;

both_flavors!(
    an_edited_footer_comment_reaches_the_workspace,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.mock.seed_page("1002", "Quiet", None, "<p>Body.</p>");
        let id = h
            .mock
            .seed_comment("1001", "<p>Фраза 1.</p>", CommentKind::Footer);
        h.mock
            .seed_comment("1002", "<p>Nobody edits this one.</p>", CommentKind::Footer);
        h.pull().await.unwrap();
        assert!(h
            .read(".Discussed/comments.md")
            .unwrap()
            .contains("Фраза 1."));

        h.mock.age_comments(24 * 60);
        last_checked_minutes_ago(&h, 3 * 60).unwrap();
        h.mock.edit_comment_directly(&id, "<p>Фраза 2, edited.</p>");
        assert_eq!(h.mock.page_version("1001"), Some(1));
        let quiet_reads = comment_reads(&h, "1002");

        let outcome = h.pull().await.unwrap();
        assert_eq!(comment_updates(&outcome).unwrap(), ["1001"], "{outcome:?}");
        assert_eq!(outcome.updated.len(), 1, "and nothing else: {outcome:?}");
        assert!(outcome.warnings.is_empty(), "{outcome:?}");
        let sidecar = h.read(".Discussed/comments.md").unwrap();
        assert!(sidecar.contains("Фраза 2, edited."), "{sidecar}");
        assert!(!sidecar.contains("Фраза 1."), "{sidecar}");
        assert_eq!(
            h.status("1001").unwrap(),
            PageState::Unchanged,
            "a comment is not a page edit"
        );
        assert_eq!(
            comment_reads(&h, "1002"),
            quiet_reads,
            "only the commented page is read again"
        );

        let written = std::fs::metadata(h.path(".Discussed/comments.md"))
            .unwrap()
            .modified()
            .unwrap();
        let again = h.pull().await.unwrap();
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(
            std::fs::metadata(h.path(".Discussed/comments.md"))
                .unwrap()
                .modified()
                .unwrap(),
            written,
            "an unchanged sidecar is left alone"
        );
    }
);

both_flavors!(
    an_edited_inline_comment_reaches_the_workspace,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
        let id = h
            .mock
            .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
        h.pull().await.unwrap();
        assert!(h
            .read("Onboarding.md")
            .unwrap()
            .contains(&format!("<!--c {id} Alice Ng: Link the template?")));

        h.mock.age_comments(24 * 60);
        h.mock
            .edit_comment_directly(&id, "<p>Link the new template?</p>");
        let outcome = h.pull().await.unwrap();

        assert_eq!(comment_updates(&outcome).unwrap(), ["1001"], "{outcome:?}");
        assert!(h
            .read(".Onboarding/comments.md")
            .unwrap()
            .contains("Link the new template?"));
        let file = h.read("Onboarding.md").unwrap();
        assert!(
            file.contains(&format!(
                "<!--c {id} Alice Ng: Link the new template?-->first week checklist"
            )),
            "the preview in the body follows: {file}"
        );
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
        assert!(h.pull().await.unwrap().is_empty(), "and then it is settled");
    }
);

both_flavors!(
    a_new_comment_on_an_unchanged_page_is_pulled,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.pull().await.unwrap();
        assert!(
            !h.path(".Discussed/comments.md").exists(),
            "no comments, no sidecar"
        );

        h.mock
            .seed_comment("1001", "<p>First to comment.</p>", CommentKind::Footer);
        let outcome = h.pull().await.unwrap();
        assert_eq!(comment_updates(&outcome).unwrap(), ["1001"], "{outcome:?}");
        assert!(h
            .read(".Discussed/comments.md")
            .unwrap()
            .contains("First to comment."));
    }
);

#[tokio::test]
async fn a_quiet_pull_reads_no_comments() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    for i in 1..=3 {
        h.mock.seed_page(
            &format!("100{i}"),
            &format!("Page {i}"),
            None,
            "<p>Body.</p>",
        );
        h.mock
            .seed_comment(&format!("100{i}"), "<p>Settled.</p>", CommentKind::Footer);
    }
    h.pull().await.unwrap();
    h.mock.age_comments(24 * 60);

    let before = h.mock.comment_listings().len();
    let outcome = h.pull().await.unwrap();
    assert!(outcome.is_empty(), "{outcome:?}");
    assert_eq!(
        h.mock.comment_listings().len(),
        before,
        "{:?}",
        h.mock.comment_listings()
    );
}

#[tokio::test]
async fn the_comment_check_covers_everything_since_the_last_one() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await.unwrap();

    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    h.mock.age_comments(2 * 24 * 60);
    last_checked_minutes_ago(&h, 3 * 24 * 60).unwrap();
    let outcome = h.fetch().await.unwrap();
    assert_eq!(outcome.comments_refreshed, 1, "{outcome:?}");
    assert_eq!(outcome.comments_changed, ["1001"], "{outcome:?}");
    assert_eq!(outcome.fetched, 0, "the page body was not downloaded again");

    let reads = comment_reads(&h, "1001");
    let outcome = h.fetch().await.unwrap();
    assert_eq!(outcome.comments_refreshed, 0, "{outcome:?}");
    assert_eq!(comment_reads(&h, "1001"), reads);
}

#[tokio::test]
async fn a_workspace_from_before_the_check_reads_every_pages_comments_once() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock.seed_page("1002", "Quiet", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await.unwrap();

    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    h.mock.age_comments(400 * 24 * 60);
    h.ws.state().delete_meta(COMMENTS_CHECKED_AT_KEY).unwrap();

    let outcome = h.pull().await.unwrap();
    assert_eq!(comment_updates(&outcome).unwrap(), ["1001"], "{outcome:?}");
    assert!(h.read(".Discussed/comments.md").unwrap().contains("After."));
    assert!(h
        .ws
        .state()
        .get_meta(COMMENTS_CHECKED_AT_KEY)
        .unwrap()
        .is_some());

    let reads = h.mock.comment_listings().len();
    h.pull().await.unwrap();
    assert_eq!(h.mock.comment_listings().len(), reads, "once is enough");
}

#[tokio::test]
async fn a_failed_comment_check_is_reported_and_made_up_for() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await.unwrap();
    last_checked_minutes_ago(&h, 60).unwrap();
    let mark = h.ws.state().get_meta(COMMENTS_CHECKED_AT_KEY).unwrap();

    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    h.mock.age_comments(30);
    h.mock.break_comment_search(true);
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert!(
        outcome.warnings[0].contains("which comments changed"),
        "{outcome:?}"
    );
    assert!(
        outcome.warnings[0].contains("search is unavailable"),
        "{outcome:?}"
    );
    assert!(h
        .read(".Discussed/comments.md")
        .unwrap()
        .contains("Before."));
    assert_eq!(
        h.ws.state().get_meta(COMMENTS_CHECKED_AT_KEY).unwrap(),
        mark,
        "the mark stays"
    );

    h.mock.break_comment_search(false);
    let outcome = h.pull().await.unwrap();
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(comment_updates(&outcome).unwrap(), ["1001"], "{outcome:?}");
    assert!(h.read(".Discussed/comments.md").unwrap().contains("After."));
}

#[tokio::test]
async fn too_many_comment_changes_to_list_means_reading_them_all() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock.seed_page("1002", "Quiet", None, "<p>Body.</p>");
    h.pull().await.unwrap();
    h.mock.age_comments(24 * 60);

    h.mock.overflow_comment_search(true);
    let before = h.mock.comment_listings().len();
    let outcome = h.fetch().await.unwrap();
    assert_eq!(outcome.comments_refreshed, 2, "{outcome:?}");
    assert_eq!(h.mock.comment_listings().len(), before + 2);
    assert!(outcome.comment_check_failed.is_none());
}

#[tokio::test]
async fn a_mark_from_the_future_is_not_trusted() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await.unwrap();

    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    h.mock.age_comments(3 * 60);
    last_checked_minutes_ago(&h, -2 * 60).unwrap();
    let outcome = h.pull().await.unwrap();
    assert_eq!(comment_updates(&outcome).unwrap(), ["1001"], "{outcome:?}");
    assert!(h.read(".Discussed/comments.md").unwrap().contains("After."));
}
