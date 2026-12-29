use crate::workspace_harness::{
    attachment_reads, listed_files, pull_page, pull_with, updates, Harness,
};
use confed_api::{CommentKind, Flavor, PageId};
use confed_core::sync::{PullOptions, ATTACHMENTS_CHECKED_AT_KEY, COMMENTS_CHECKED_AT_KEY};

#[tokio::test]
async fn a_failed_attachment_check_is_reported_and_made_up_for() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await.unwrap();
    let then = chrono::Utc::now() - chrono::Duration::minutes(60);
    let mark = then.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    h.ws.state()
        .set_meta(ATTACHMENTS_CHECKED_AT_KEY, &mark)
        .unwrap();

    h.mock.attach_directly("1001", "report.pdf", b"numbers");
    h.mock.age_attachments(30);
    h.mock.break_attachment_search(true);
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert!(
        outcome.warnings[0].contains("which attachments changed"),
        "{outcome:?}"
    );
    assert!(
        outcome.warnings[0].contains("search is unavailable"),
        "{outcome:?}"
    );
    assert!(!h.path(".Diagrams/report.pdf").exists());
    assert_eq!(
        h.ws.state()
            .get_meta(ATTACHMENTS_CHECKED_AT_KEY)
            .unwrap()
            .as_deref(),
        Some(mark.as_str()),
        "the mark stays"
    );

    h.mock.break_attachment_search(false);
    let outcome = h.pull().await.unwrap();
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert!(h.path(".Diagrams/report.pdf").exists());
}

#[tokio::test]
async fn a_failed_attachment_listing_keeps_the_attachments_already_here() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"bytes");
    h.pull().await.unwrap();
    h.mock.age_attachments(24 * 60);

    h.mock.break_attachment_listing("1001", true);
    h.mock.remote_edit("1001", "<p>Body, edited.</p>");
    h.mock.attach_directly("1001", "second.png", b"more bytes");
    let outcome = h.fetch().await.unwrap();
    assert_eq!(
        outcome.fetched, 1,
        "the page itself came through: {outcome:?}"
    );
    assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
    assert!(
        outcome.failed[0]
            .error
            .contains("attachments could not be listed"),
        "{outcome:?}"
    );
    assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 1);
    assert!(
        h.ws.state().removed_attachments("1001").unwrap().is_empty(),
        "nothing waits to be deleted"
    );

    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert!(
        outcome.warnings[0].contains("could not be listed again"),
        "{outcome:?}"
    );
    assert!(
        h.read("Diagrams.md").unwrap().contains("Body, edited."),
        "the page is not held back"
    );
    assert!(
        h.path(".Diagrams/chart.png").exists(),
        "nothing was taken for deleted"
    );
    assert_eq!(h.ws.state().pending_fetches().unwrap().len(), 1);

    h.mock.break_attachment_listing("1001", false);
    let outcome = h.pull().await.unwrap();
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(h.path(".Diagrams/second.png")).unwrap(),
        b"more bytes"
    );
    assert!(
        h.ws.state().pending_fetches().unwrap().is_empty(),
        "nothing is still owed"
    );
}

#[tokio::test]
async fn a_dry_run_reports_changed_attachments_without_touching_them() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    let gone = h.mock.attach_directly("1001", "old.png", b"old");
    h.pull().await.unwrap();
    h.mock.delete_attachment_directly(&gone);
    h.mock.attach_directly("1001", "new.png", b"new");

    let opts = PullOptions {
        dry_run: true,
        scope: vec!["1001".into()],
        ..PullOptions::everything()
    };
    let dry = pull_with(&mut h, opts).await.unwrap();
    assert_eq!(updates(&dry), [("1001", vec!["attachments"])], "{dry:?}");
    assert_eq!(
        (dry.attachments_downloaded, dry.attachments_removed),
        (0, 0)
    );
    assert!(h.path(".Diagrams/old.png").exists(), "nothing was removed");
    assert!(
        !h.path(".Diagrams/new.png").exists(),
        "nothing was downloaded"
    );
    assert_eq!(
        listed_files(&h, "Diagrams.md").unwrap(),
        ["old.png"],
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
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert_eq!(listed_files(&h, "Diagrams.md").unwrap(), ["new.png"]);
}

#[tokio::test]
async fn attachments_put_off_are_pulled_later() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"bytes");
    let outcome = pull_with(
        &mut h,
        PullOptions {
            with_comments: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(outcome.attachments_downloaded, 0);
    assert!(!h.path(".Diagrams/chart.png").exists());

    h.mock.age_attachments(24 * 60);
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
    assert!(h.path(".Diagrams/chart.png").exists());
}

#[tokio::test]
async fn a_comment_referring_to_a_missing_attachment_is_pointed_out() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "here.png", b"present");
    let id = h.mock.seed_comment(
        "1001",
        "<p><ac:image><ri:attachment ri:filename=\"here.png\"/></ac:image> and \
         <ac:link><ri:attachment ri:filename=\"lost.pdf\"/></ac:link>, unlike \
         <ac:link><ri:attachment ri:filename=\"elsewhere.pdf\">\
         <ri:page ri:content-title=\"Team Handbook\"/></ri:attachment></ac:link>.</p>",
        CommentKind::Footer,
    );

    let outcome = h.pull().await.unwrap();
    let expected = format!(
        "Discussed.md: comment {id} references lost.pdf, which is not among the page's \
         attachments (deleted from the page since, or — on Cloud — a file dropped into the \
         comment, which belongs to the comment and is not downloaded)"
    );
    assert_eq!(
        outcome.warnings,
        std::slice::from_ref(&expected),
        "{outcome:?}"
    );

    h.mock.age_comments(24 * 60);
    h.mock.age_attachments(24 * 60);
    assert!(
        h.pull().await.unwrap().warnings.is_empty(),
        "nothing new, nothing repeated"
    );
    assert_eq!(
        pull_page(&mut h, "1001").await.unwrap().warnings,
        [expected]
    );
}

#[tokio::test]
async fn fetching_a_named_page_lists_its_attachments() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.seed_page("1002", "Other", None, "<p>Body.</p>");
    h.pull().await.unwrap();
    let mark = h.ws.state().get_meta(ATTACHMENTS_CHECKED_AT_KEY).unwrap();
    assert!(mark.is_some());
    h.mock.attach_directly("1001", "report.pdf", b"numbers");
    h.mock.age_attachments(24 * 60);

    let opts = confed_core::sync::FetchOptions {
        pages: vec!["1001".into()],
        ..Default::default()
    };
    let outcome = h.engine.fetch(&mut h.ws, &opts).await.expect("fetch");
    assert_eq!(outcome.attachments_refreshed, 1, "{outcome:?}");
    assert_eq!(outcome.attachments_changed, ["1001"], "{outcome:?}");
    assert_eq!(outcome.fetched, 0, "the page body was not downloaded again");
    assert_eq!(
        attachment_reads(&h, "1002"),
        1,
        "the other page was listed once, when pulled"
    );
    assert_eq!(
        h.ws.state().get_meta(ATTACHMENTS_CHECKED_AT_KEY).unwrap(),
        mark
    );

    let record = &h.ws.state().page_attachments("1001").unwrap()[0];
    assert!(!record.downloaded);
    assert!(!h.path(".Diagrams/report.pdf").exists());
}

#[tokio::test]
async fn attachments_restored_from_the_cache_are_brought_up_to_date() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    for i in 1..=3 {
        h.mock.seed_page(
            &format!("100{i}"),
            &format!("Page {i}"),
            None,
            "<p>Body.</p>",
        );
    }
    h.mock.attach_directly("1001", "first.png", b"one");
    h.pull().await.unwrap();
    h.mock.age_attachments(24 * 60);

    let forget = |h: &Harness| {
        h.ws.state()
            .conn()
            .execute("DELETE FROM remote_pages", [])
            .unwrap();
        h.ws.state()
            .conn()
            .execute("DELETE FROM attachments", [])
            .unwrap();
        h.ws.state()
            .delete_meta(ATTACHMENTS_CHECKED_AT_KEY)
            .unwrap();
        h.ws.state().delete_meta(COMMENTS_CHECKED_AT_KEY).unwrap();
    };

    forget(&h);
    h.mock.attach_directly("1001", "second.png", b"two");
    let before = h.mock.attachment_listings().len();
    let outcome = h.fetch().await.unwrap();
    assert_eq!((outcome.fetched, outcome.from_cache), (0, 3), "{outcome:?}");
    assert_eq!(outcome.attachments_changed, ["1001"], "{outcome:?}");
    assert_eq!(
        h.mock.attachment_listings().len(),
        before + 1,
        "only the page that changed"
    );
    assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 2);

    forget(&h);
    rusqlite::Connection::open(h.path(".pages.db"))
        .unwrap()
        .execute(
            "DELETE FROM cache_meta WHERE key = 'attachments_checked_at'",
            [],
        )
        .unwrap();
    let before = h.mock.attachment_listings().len();
    let outcome = h.fetch().await.unwrap();
    assert_eq!(outcome.from_cache, 3, "{outcome:?}");
    assert_eq!(
        h.mock.attachment_listings().len(),
        before + 3,
        "every restored page is listed"
    );
}

#[tokio::test]
async fn attachments_are_cached_even_when_the_comments_could_not_be_read() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    let file = h.path("diagram.png");
    std::fs::write(&file, b"png").unwrap();
    h.engine
        .client()
        .upload_attachment(&PageId::new("1001"), &file, None)
        .await
        .unwrap();
    std::fs::remove_file(&file).unwrap();

    h.mock.break_comment_listing("1001", true);
    h.fetch().await.unwrap();
    h.mock.break_comment_listing("1001", false);
    h.fetch().await.unwrap();
    assert_eq!(h.ws.state().page_comments("1001").unwrap().len(), 1);

    h.ws.state()
        .conn()
        .execute("DELETE FROM remote_pages", [])
        .unwrap();
    h.ws.state()
        .conn()
        .execute("DELETE FROM attachments", [])
        .unwrap();
    h.ws.state()
        .conn()
        .execute("DELETE FROM comments", [])
        .unwrap();
    let outcome = h.fetch().await.unwrap();
    assert_eq!(outcome.from_cache, 1, "{outcome:?}");
    assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 1);
    assert_eq!(h.ws.state().page_comments("1001").unwrap().len(), 1);
}
