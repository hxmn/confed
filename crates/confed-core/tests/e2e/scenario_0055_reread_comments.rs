use crate::workspace_harness::{
    both_flavors, comment_reads, comment_updates, last_checked_minutes_ago, Harness, COMMENTED,
};
use confed_api::{CommentKind, Flavor};
use confed_core::sync::{PullOptions, COMMENTS_CHECKED_AT_KEY};
use confed_core::worktree::PageState;

both_flavors!(
    a_named_page_has_its_comments_read_again,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Body.</p>");
        let gone = h
            .mock
            .seed_comment("1001", "<p>Deleted soon.</p>", CommentKind::Footer);
        h.mock
            .seed_comment("1001", "<p>Stays.</p>", CommentKind::Footer);
        h.pull().await.unwrap();
        h.mock.age_comments(24 * 60);
        h.mock.delete_comment_directly(&gone);
        h.mock.break_comment_search(true);

        let other_reads = comment_reads(&h, "1002");
        for scope in ["1001", "Discussed.md"] {
            let reads = comment_reads(&h, "1001");
            let outcome = h
                .engine
                .pull(
                    &mut h.ws,
                    &PullOptions {
                        scope: vec![scope.to_string()],
                        ..PullOptions::everything()
                    },
                )
                .await
                .expect("pull");
            assert_eq!(
                comment_reads(&h, "1001"),
                reads + 1,
                "{scope}: read once more"
            );
            if scope == "1001" {
                assert_eq!(comment_updates(&outcome).unwrap(), ["1001"], "{outcome:?}");
            }
        }
        let sidecar = h.read(".Discussed/comments.md").unwrap();
        assert!(!sidecar.contains("Deleted soon."), "{sidecar}");
        assert!(sidecar.contains("Stays."), "{sidecar}");
        assert_eq!(
            comment_reads(&h, "1002"),
            other_reads,
            "a page not named is not read"
        );
    }
);

#[tokio::test]
async fn force_and_reset_read_comments_whatever_the_page_version() {
    for reset in [false, true] {
        let mut h = Harness::new(Flavor::DataCenter).unwrap();
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        let only = h
            .mock
            .seed_comment("1001", "<p>The only comment.</p>", CommentKind::Footer);
        h.pull().await.unwrap();
        h.mock.age_comments(24 * 60);
        h.mock.delete_comment_directly(&only);

        assert!(h.pull().await.unwrap().is_empty());

        let opts = PullOptions {
            force: !reset,
            reset,
            ..PullOptions::everything()
        };
        let outcome = h.engine.pull(&mut h.ws, &opts).await.expect("pull");
        assert!(
            outcome.updated.iter().any(|p| p.page_id == "1001"),
            "reset={reset}: {outcome:?}"
        );
        let sidecar = h.read(".Discussed/comments.md").unwrap();
        assert!(
            !sidecar.contains("The only comment."),
            "reset={reset}: {sidecar}"
        );
        assert!(
            sidecar.contains("No comments yet"),
            "reset={reset}: {sidecar}"
        );
        assert!(
            h.ws.state().page_comments("1001").unwrap().is_empty(),
            "the comments are forgotten"
        );
    }
}

#[tokio::test]
async fn a_dry_run_reports_changed_comments_without_writing_them() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await.unwrap();
    h.mock.edit_comment_directly(&id, "<p>After.</p>");

    let dry = h
        .engine
        .pull(
            &mut h.ws,
            &PullOptions {
                dry_run: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("dry run");
    assert_eq!(comment_updates(&dry).unwrap(), ["1001"], "{dry:?}");
    assert!(
        h.read(".Discussed/comments.md")
            .unwrap()
            .contains("Before."),
        "nothing was written"
    );

    let outcome = h
        .engine
        .pull(
            &mut h.ws,
            &PullOptions {
                no_fetch: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("pull");
    assert_eq!(comment_updates(&outcome).unwrap(), ["1001"], "{outcome:?}");
    assert!(h.read(".Discussed/comments.md").unwrap().contains("After."));
}

#[tokio::test]
async fn one_pages_comments_can_be_refreshed() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
    let inline = h
        .mock
        .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
    let footer = h
        .mock
        .seed_comment("1001", "<p>Reviewed.</p>", CommentKind::Footer);
    h.pull().await.unwrap();
    let mut sidecar = h.read(".Onboarding/comments.md").unwrap();
    sidecar.push_str("\n<!-- confed:new -->\nA draft of mine.\n");
    h.write(".Onboarding/comments.md", &sidecar).unwrap();

    assert!(
        !h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap(),
        "nothing changed"
    );

    h.mock.delete_comment_directly(&inline);
    h.mock
        .edit_comment_directly(&footer, "<p>Reviewed twice.</p>");
    assert!(h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap());
    let sidecar = h.read(".Onboarding/comments.md").unwrap();
    assert!(sidecar.contains("Reviewed twice."), "{sidecar}");
    assert!(!sidecar.contains("Link the template?"), "{sidecar}");
    assert!(
        sidecar.contains("A draft of mine."),
        "the draft is kept: {sidecar}"
    );
    assert!(
        !h.read("Onboarding.md").unwrap().contains("<!--c"),
        "the deleted thread's mark is gone"
    );

    let err = h
        .engine
        .refresh_comments(&mut h.ws, "4040")
        .await
        .unwrap_err();
    assert_eq!(err.exit_code(), confed_core::error::ExitCode::NotFound);
}

#[tokio::test]
async fn a_failed_comment_listing_keeps_the_comments_already_here() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await.unwrap();

    h.mock.break_comment_listing("1001", true);
    h.mock.remote_edit("1001", "<p>Body, edited.</p>");
    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    let outcome = h.fetch().await.unwrap();
    assert_eq!(
        outcome.fetched, 1,
        "the page itself came through: {outcome:?}"
    );
    assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
    assert!(
        outcome.failed[0]
            .error
            .contains("comments could not be read"),
        "{outcome:?}"
    );
    assert_eq!(
        h.ws.state().page_comments("1001").unwrap()[0]
            .body_markdown
            .trim(),
        "Before."
    );

    h.mock.age_comments(24 * 60);
    let outcome = h.fetch().await.unwrap();
    assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
    assert_eq!(h.ws.state().page_comments("1001").unwrap().len(), 1);

    h.mock.break_comment_listing("1001", false);
    let outcome = h.pull().await.unwrap();
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert!(h.read(".Discussed/comments.md").unwrap().contains("After."));
    assert!(h.read("Discussed.md").unwrap().contains("Body, edited."));
    assert!(
        h.ws.state().pending_fetches().unwrap().is_empty(),
        "nothing is still owed"
    );
}

#[tokio::test]
async fn nothing_stays_owed_for_a_page_that_is_gone() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await.unwrap();

    h.mock.break_comment_listing("1001", true);
    let outcome = h.fetch().await.unwrap();
    assert_eq!(outcome.failed.len(), 1, "the read is owed: {outcome:?}");

    h.mock.delete_page_directly("1001");
    let outcome = h.fetch().await.unwrap();
    assert_eq!(outcome.deleted_on_remote, ["1001"]);
    assert!(outcome.failed.is_empty(), "{outcome:?}");
    assert!(
        h.ws.state().pending_fetches().unwrap().is_empty(),
        "nothing is still owed"
    );
}

#[tokio::test]
async fn comments_restored_from_the_cache_are_brought_up_to_date() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    for i in 1..=3 {
        h.mock.seed_page(
            &format!("100{i}"),
            &format!("Page {i}"),
            None,
            "<p>Body.</p>",
        );
    }
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await.unwrap();
    h.mock.age_comments(24 * 60);

    let forget = |h: &Harness| {
        h.ws.state()
            .conn()
            .execute("DELETE FROM remote_pages", [])
            .unwrap();
        h.ws.state()
            .conn()
            .execute("DELETE FROM comments", [])
            .unwrap();
        h.ws.state().delete_meta(COMMENTS_CHECKED_AT_KEY).unwrap();
    };

    forget(&h);
    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    let before = h.mock.comment_listings().len();
    let outcome = h.fetch().await.unwrap();
    assert_eq!((outcome.fetched, outcome.from_cache), (0, 3), "{outcome:?}");
    assert_eq!(outcome.comments_changed, ["1001"], "{outcome:?}");
    assert_eq!(
        h.mock.comment_listings().len(),
        before + 1,
        "only the page that changed"
    );
    assert_eq!(
        h.ws.state().page_comments("1001").unwrap()[0]
            .body_markdown
            .trim(),
        "After."
    );

    forget(&h);
    rusqlite::Connection::open(h.path(".pages.db"))
        .unwrap()
        .execute("DELETE FROM cache_meta", [])
        .unwrap();
    let before = h.mock.comment_listings().len();
    let outcome = h.fetch().await.unwrap();
    assert_eq!(outcome.from_cache, 3, "{outcome:?}");
    assert_eq!(
        h.mock.comment_listings().len(),
        before + 3,
        "every restored page is read"
    );
}

#[tokio::test]
async fn fetching_a_named_page_reads_its_comments() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock.seed_page("1002", "Other", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await.unwrap();
    last_checked_minutes_ago(&h, 60).unwrap();
    let mark = h.ws.state().get_meta(COMMENTS_CHECKED_AT_KEY).unwrap();
    h.mock.delete_comment_directly(&id);

    let opts = confed_core::sync::FetchOptions {
        pages: vec!["1001".into()],
        ..Default::default()
    };
    let outcome = h.engine.fetch(&mut h.ws, &opts).await.expect("fetch");
    assert_eq!(outcome.comments_refreshed, 1, "{outcome:?}");
    assert_eq!(outcome.comments_changed, ["1001"], "{outcome:?}");
    assert_eq!(
        comment_reads(&h, "1002"),
        1,
        "the other page was read once, when first pulled"
    );
    assert_eq!(
        h.ws.state().get_meta(COMMENTS_CHECKED_AT_KEY).unwrap(),
        mark
    );
}

#[tokio::test]
async fn reading_comments_does_not_cancel_a_body_still_owed() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Notes", None, "<p>One.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    h.pull().await.unwrap();

    h.mock.remote_edit("1001", "<p>Two.</p>");
    h.mock.break_page_fetch("1001", true);
    let opts = PullOptions {
        force: true,
        ..PullOptions::everything()
    };
    let outcome = h.engine.pull(&mut h.ws, &opts).await.expect("pull");
    assert!(
        outcome.warnings.iter().any(|w| w.contains("1001")),
        "{outcome:?}"
    );
    assert_eq!(
        h.ws.state().pending_fetches().unwrap().len(),
        1,
        "the body is still owed"
    );
    assert!(outcome.updated.is_empty(), "{outcome:?}");
    assert_eq!(h.ws.state().get_page("1001").unwrap().unwrap().version, 1);
    assert_eq!(h.status("1001").unwrap(), PageState::Behind);

    h.mock.break_page_fetch("1001", false);
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.updated.len(), 1, "{outcome:?}");
    assert!(
        h.read("Notes.md").unwrap().contains("Two."),
        "{}",
        h.read("Notes.md").unwrap()
    );
    assert!(
        h.ws.state().pending_fetches().unwrap().is_empty(),
        "nothing is still owed"
    );
}

#[tokio::test]
async fn a_page_that_comes_back_has_its_comments_read() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await.unwrap();

    h.mock.delete_page_directly("1001");
    h.fetch().await.unwrap();
    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    h.mock.age_comments(24 * 60);
    h.mock.restore_page_directly("1001");

    let outcome = h.fetch().await.unwrap();
    assert_eq!(outcome.comments_changed, ["1001"], "{outcome:?}");
}
