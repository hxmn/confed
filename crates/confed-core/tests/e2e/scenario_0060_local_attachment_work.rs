use crate::workspace_harness::{
    attachment_reads, both_flavors, listed_files, pull_page, pull_with, push_attachments, updates,
    Harness,
};
use confed_api::{Flavor, PageId};
use confed_core::sync::{PullOptions, PushOptions};
use confed_core::worktree::PageState;

#[tokio::test]
async fn a_locally_changed_attachment_is_not_overwritten_or_removed() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"server v1");
    let doomed = h.mock.attach_directly("1001", "notes.txt", b"server notes");
    h.pull().await.unwrap();

    std::fs::write(h.path(".Diagrams/chart.png"), b"my local edit").unwrap();
    std::fs::write(h.path(".Diagrams/notes.txt"), b"my local notes").unwrap();
    h.mock.attach_directly("1001", "chart.png", b"server v2");
    h.mock.delete_attachment_directly(&doomed);

    let outcome = pull_page(&mut h, "1001").await.unwrap();
    assert_eq!(
        std::fs::read(h.path(".Diagrams/chart.png")).unwrap(),
        b"my local edit"
    );
    assert_eq!(
        std::fs::read(h.path(".Diagrams/notes.txt")).unwrap(),
        b"my local notes"
    );
    assert_eq!(
        (outcome.attachments_downloaded, outcome.attachments_removed),
        (0, 0)
    );
    assert_eq!(outcome.warnings.len(), 2, "{outcome:?}");
    let about = |file: &str| outcome.warnings.iter().find(|w| w.contains(file)).unwrap();
    assert!(
        about("chart.png").contains("has not been downloaded here"),
        "{outcome:?}"
    );
    assert!(
        about("notes.txt").contains("deleted on the server"),
        "{outcome:?}"
    );
    assert_eq!(listed_files(&h, "Diagrams.md").unwrap(), ["chart.png"]);

    let again = pull_page(&mut h, "1001").await.unwrap();
    assert_eq!(again.warnings.len(), 1, "{again:?}");
    assert!(again.warnings[0].contains("chart.png"), "{again:?}");

    let forced = pull_with(
        &mut h,
        PullOptions {
            force: true,
            ..PullOptions::everything()
        },
    )
    .await
    .unwrap();
    assert!(forced.warnings.is_empty(), "{forced:?}");
    assert_eq!(forced.attachments_downloaded, 1, "{forced:?}");
    assert_eq!(
        std::fs::read(h.path(".Diagrams/chart.png")).unwrap(),
        b"server v2"
    );
    assert!(
        h.path(".Diagrams/notes.txt").exists(),
        "a new local file is not confed's to remove"
    );
}

#[tokio::test]
async fn a_local_file_is_not_overwritten_by_an_attachment_of_the_same_name() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await.unwrap();
    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/chart.png"), b"mine, not pushed").unwrap();
    h.mock.attach_directly("1001", "chart.png", b"theirs");

    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Diagrams/chart.png")).unwrap(),
        b"mine, not pushed"
    );
}

#[tokio::test]
async fn an_attachment_removed_here_is_not_brought_back_by_a_pull() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"bytes");
    h.pull().await.unwrap();
    std::fs::remove_file(h.path(".Diagrams/chart.png")).unwrap();

    let outcome = pull_page(&mut h, "1001").await.unwrap();
    assert!(outcome.is_empty(), "{outcome:?}");
    assert!(!h.path(".Diagrams/chart.png").exists());
    let plan = h.engine.plan_push(&h.ws, &push_attachments()).unwrap();
    assert_eq!(
        plan.attachment_ops.len(),
        1,
        "the deletion is still there to push: {plan:?}"
    );
}

#[tokio::test]
async fn a_push_does_not_upload_back_what_the_server_deleted() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    let gone = h.mock.attach_directly("1001", "old.png", b"bytes");
    h.pull().await.unwrap();
    h.mock.delete_attachment_directly(&gone);

    let opts = confed_core::sync::FetchOptions {
        pages: vec!["1001".into()],
        ..Default::default()
    };
    let outcome = h.engine.fetch(&mut h.ws, &opts).await.expect("fetch");
    assert_eq!(outcome.attachments_refreshed, 1, "{outcome:?}");
    assert_eq!(outcome.attachments_changed, ["1001"], "{outcome:?}");
    assert!(
        h.path(".Diagrams/old.png").exists(),
        "a fetch touches no working file"
    );

    let pushed = h
        .engine
        .push(&mut h.ws, &push_attachments())
        .await
        .expect("push");
    assert!(pushed.attachments_uploaded.is_empty(), "{pushed:?}");
    assert!(h
        .mock
        .calls()
        .iter()
        .all(|c| !c.starts_with("upload_attachment")));
    let skipped = pushed
        .skipped
        .iter()
        .find(|s| s.path == ".Diagrams/old.png")
        .unwrap();
    assert!(
        skipped.reason.contains("deleted on the server"),
        "{skipped:?}"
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
    assert_eq!(outcome.attachments_removed, 1, "{outcome:?}");
    assert!(!h.path(".Diagrams/old.png").exists());
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn an_attachment_not_downloaded_yet_is_not_deleted_by_a_push() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await.unwrap();
    h.mock
        .attach_directly("1001", "theirs.pdf", b"a colleague's file");
    h.fetch().await.unwrap();
    assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 1);

    let opts = PushOptions {
        allow_delete: true,
        ..push_attachments()
    };
    let pushed = h.engine.push(&mut h.ws, &opts).await.expect("push");
    assert!(pushed.attachments_deleted.is_empty(), "{pushed:?}");
    assert!(h
        .mock
        .calls()
        .iter()
        .all(|c| !c.starts_with("delete_attachment")));
    let remote = h
        .engine
        .client()
        .list_attachments(&PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(remote.len(), 1, "the file is still on the server");
}

both_flavors!(
    a_push_lists_the_attachments_of_the_page_it_pushed,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
        let gone = h.mock.attach_directly("1001", "old.png", b"old");
        h.pull().await.unwrap();

        h.mock
            .attach_directly("1001", "theirs.pdf", b"a colleague's file");
        h.mock.delete_attachment_directly(&gone);
        h.mock.age_attachments(24 * 60);
        assert!(
            h.pull().await.unwrap().is_empty(),
            "nothing tells a plain pull"
        );

        h.edit_body("Diagrams.md", "\nA new paragraph.\n").unwrap();
        let pushed = h
            .engine
            .push(&mut h.ws, &push_attachments())
            .await
            .expect("push");
        assert_eq!(pushed.pushed.len(), 1, "{pushed:?}");
        assert!(pushed.attachments_uploaded.is_empty(), "{pushed:?}");
        assert_eq!(
            listed_files(&h, "Diagrams.md").unwrap(),
            ["theirs.pdf"],
            "the page file lists them"
        );
        assert!(
            h.path(".Diagrams/old.png").exists(),
            "a push removes nothing here"
        );
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);

        let outcome = h.pull().await.unwrap();
        assert_eq!(
            updates(&outcome),
            [("1001", vec!["attachments"])],
            "{outcome:?}"
        );
        assert_eq!(
            (outcome.attachments_downloaded, outcome.attachments_removed),
            (1, 1)
        );
        assert_eq!(
            std::fs::read(h.path(".Diagrams/theirs.pdf")).unwrap(),
            b"a colleague's file"
        );
        assert!(!h.path(".Diagrams/old.png").exists());
    }
);

#[tokio::test]
async fn a_file_deleted_and_attached_again_is_one_file_here() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    let first = h.mock.attach_directly("1001", "chart.png", b"first");
    h.pull().await.unwrap();
    h.mock.delete_attachment_directly(&first);
    let second = h.mock.attach_directly("1001", "chart.png", b"second");
    assert_ne!(first, second);

    let outcome = h.pull().await.unwrap();
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert_eq!(
        (outcome.attachments_downloaded, outcome.attachments_removed),
        (1, 0)
    );
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Diagrams/chart.png")).unwrap(),
        b"second"
    );
    let records = h.ws.state().page_attachments("1001").unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].attachment_id, second.0);
}

#[tokio::test]
async fn a_file_deleted_before_it_was_downloaded_is_let_go() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await.unwrap();
    let brief = h
        .mock
        .attach_directly("1001", "brief.pdf", b"here and gone");
    h.fetch().await.unwrap();
    assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 1);
    h.mock.delete_attachment_directly(&brief);

    let offline = PullOptions {
        no_fetch: true,
        ..PullOptions::everything()
    };
    let outcome = pull_with(&mut h, offline.clone()).await.unwrap();
    assert!(
        outcome.is_empty() && outcome.warnings.is_empty(),
        "{outcome:?}"
    );
    assert!(
        h.ws.state().page_attachments("1001").unwrap().is_empty(),
        "the attachment is forgotten"
    );
    assert!(
        listed_files(&h, "Diagrams.md").unwrap().is_empty(),
        "nothing is listed"
    );

    let reads = attachment_reads(&h, "1001");
    pull_with(&mut h, offline).await.unwrap();
    assert_eq!(
        attachment_reads(&h, "1001"),
        reads,
        "nothing is left to ask about"
    );
}

#[tokio::test]
async fn a_file_that_only_shares_a_deleted_attachments_name_is_left_alone() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await.unwrap();
    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/chart.png"), b"mine, never pushed").unwrap();

    let theirs = h.mock.attach_directly("1001", "chart.png", b"theirs");
    let kept = h.pull().await.unwrap();
    assert_eq!(kept.warnings.len(), 1, "{kept:?}");
    h.mock.delete_attachment_directly(&theirs);

    let forced = pull_with(
        &mut h,
        PullOptions {
            reset: true,
            ..PullOptions::everything()
        },
    )
    .await
    .unwrap();
    assert_eq!(forced.attachments_removed, 0, "{forced:?}");
    assert_eq!(
        std::fs::read(h.path(".Diagrams/chart.png")).unwrap(),
        b"mine, never pushed"
    );
    assert!(
        h.ws.state().removed_attachments("1001").unwrap().is_empty(),
        "nothing waits to be deleted"
    );
}
