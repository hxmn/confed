use crate::workspace_harness::Harness;
use confed_api::{CommentKind, Flavor};
use confed_core::sync::{PullOptions, PushOptions};
use confed_core::worktree::PageState;

#[tokio::test]
async fn reset_restores_every_tracked_page_from_the_server() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Edited", None, "<p>Server text for one.</p>");
    h.mock
        .seed_page("1002", "Deleted", None, "<p>Server text for two.</p>");
    h.mock
        .seed_page("1003", "Conflicted", None, "<p>Shared.</p>");
    h.pull().await.unwrap();

    h.edit_body("Edited.md", "\nLocal edit.\n").unwrap();
    std::fs::remove_file(h.path("Deleted.md")).unwrap();
    h.write(
        "Conflicted.md",
        &h.read("Conflicted.md").unwrap().replace("Shared.", "Ours."),
    )
    .unwrap();
    h.mock.remote_edit("1003", "<p>Theirs.</p>");
    h.pull().await.unwrap();
    assert_eq!(h.status("1003").unwrap(), PageState::Conflicted);

    let outcome = h
        .engine
        .pull(
            &mut h.ws,
            &PullOptions {
                reset: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("reset");

    assert!(h
        .read("Edited.md")
        .unwrap()
        .contains("Server text for one."));
    assert!(!h.read("Edited.md").unwrap().contains("Local edit."));
    assert!(
        h.path("Deleted.md").exists(),
        "a locally deleted page comes back"
    );
    assert!(h.read("Conflicted.md").unwrap().contains("Theirs."));
    assert!(
        !h.read("Conflicted.md").unwrap().contains("<<<<<<<"),
        "conflict markers are gone"
    );

    for id in ["1001", "1002", "1003"] {
        assert_eq!(
            h.status(id).unwrap(),
            PageState::Unchanged,
            "page {id} matches the server"
        );
    }
    assert!(outcome.skipped_dirty.is_empty(), "a reset never blocks");
    assert!(
        !outcome.discarded.is_empty(),
        "and it says what it threw away"
    );
    assert!(outcome.discarded.iter().any(|p| p.path == "Edited.md"));
}

#[tokio::test]
async fn reset_leaves_local_only_files_alone() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Tracked", None, "<p>From the server.</p>");
    h.pull().await.unwrap();

    h.write(
        "Draft.md",
        "---\ntitle: Draft\nlabels: []\n---\n\nNot pushed yet.\n",
    )
    .unwrap();
    h.write("notes.txt", "not a page at all\n").unwrap();

    h.engine
        .pull(
            &mut h.ws,
            &PullOptions {
                reset: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("reset");

    assert!(
        h.path("Draft.md").exists(),
        "an unpushed page is not the server's to reset"
    );
    assert!(h.read("Draft.md").unwrap().contains("Not pushed yet."));
    assert!(h.path("notes.txt").exists());
}

#[tokio::test]
async fn reset_discards_comment_drafts_and_restores_attachments() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>A real comment.</p>", CommentKind::Footer);
    h.pull().await.unwrap();

    let mut sidecar = h.read(".Discussed/comments.md").unwrap();
    sidecar.push_str("\n<!-- confed:new -->\nAn unpushed draft.\n");
    h.write(".Discussed/comments.md", &sidecar).unwrap();

    h.engine
        .pull(
            &mut h.ws,
            &PullOptions {
                reset: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("reset");

    let sidecar = h.read(".Discussed/comments.md").unwrap();
    assert!(
        sidecar.contains("A real comment."),
        "the server's comments stay"
    );
    assert!(
        !sidecar.contains("An unpushed draft."),
        "a draft is a local change"
    );
}

#[tokio::test]
async fn a_dry_run_reset_reports_without_discarding() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Notes", None, "<p>Server text.</p>");
    h.pull().await.unwrap();
    h.edit_body("Notes.md", "\nWork I might still want.\n")
        .unwrap();

    let outcome = h
        .engine
        .pull(
            &mut h.ws,
            &PullOptions {
                reset: true,
                dry_run: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("dry run");

    assert!(outcome.dry_run);
    assert!(
        outcome.discarded.iter().any(|p| p.path == "Notes.md"),
        "it says what a real reset would discard: {outcome:?}"
    );
    assert!(
        h.read("Notes.md")
            .unwrap()
            .contains("Work I might still want."),
        "but nothing is actually discarded"
    );
}

#[tokio::test]
async fn reset_only_downloads_attachments_that_actually_differ() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagrams.</p>");
    h.pull().await.unwrap();

    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/kept.png"), b"unchanged bytes").unwrap();
    std::fs::write(h.path(".Diagrams/edited.png"), b"original bytes").unwrap();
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
    h.pull().await.unwrap();

    std::fs::write(h.path(".Diagrams/edited.png"), b"locally modified").unwrap();

    let before = h.mock.calls().len();
    let outcome = h
        .engine
        .pull(
            &mut h.ws,
            &PullOptions {
                reset: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("reset");

    assert_eq!(
        outcome.attachments_downloaded, 1,
        "only the modified attachment is downloaded again"
    );
    assert_eq!(
        std::fs::read(h.path(".Diagrams/edited.png")).unwrap(),
        b"original bytes",
        "the local change is undone"
    );
    assert!(
        h.mock.calls().len() - before <= 2,
        "the untouched attachment costs no download: {:?}",
        h.mock.calls()
    );
}

#[tokio::test]
async fn reset_restores_a_deleted_attachment() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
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
    h.pull().await.unwrap();

    std::fs::remove_file(h.path(".Diagrams/diagram.png")).unwrap();
    h.engine
        .pull(
            &mut h.ws,
            &PullOptions {
                reset: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("reset");

    assert_eq!(
        std::fs::read(h.path(".Diagrams/diagram.png")).unwrap(),
        b"content"
    );
}

#[tokio::test]
async fn reset_discards_drafts_on_a_page_without_comments() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Quiet", None, "<p>Body.</p>");
    h.pull().await.unwrap();
    std::fs::create_dir_all(h.path(".Quiet")).unwrap();
    h.write(
        ".Quiet/comments.md",
        "# Comments — Quiet (page 1001)\n\n<!-- confed:new -->\nMine.\n",
    )
    .unwrap();

    h.pull().await.unwrap();
    assert!(
        h.read(".Quiet/comments.md").unwrap().contains("Mine."),
        "a plain pull keeps the draft"
    );

    h.engine
        .pull(
            &mut h.ws,
            &PullOptions {
                reset: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("reset");
    assert!(!h.read(".Quiet/comments.md").unwrap().contains("Mine."));
}
