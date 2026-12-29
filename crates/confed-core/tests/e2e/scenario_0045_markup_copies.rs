use crate::workspace_harness::Harness;
use confed_api::{Flavor, PageId};
use confed_core::sync::{PullOptions, PushOptions};

#[tokio::test]
async fn pull_saves_the_confluence_markup_beside_each_page() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    let body = "<p>Intro.</p><ac:structured-macro ac:name=\"jira\"><ac:parameter \
                ac:name=\"key\">PROJ-1</ac:parameter></ac:structured-macro>";
    h.mock.seed_page("1001", "Onboarding", None, body);
    h.mock
        .seed_page("1002", "Nested", Some("1001"), "<p>Child.</p>");
    h.pull().await.unwrap();

    let on_disk = h.read(".Onboarding/storage.xml").unwrap();
    assert_eq!(
        on_disk,
        concat!(
            "<p>Intro.</p>\n",
            "<ac:structured-macro ac:name=\"jira\">\n",
            "  <ac:parameter ac:name=\"key\">PROJ-1</ac:parameter>\n",
            "</ac:structured-macro>\n"
        )
    );
    assert_eq!(
        confed_converter::pretty::minify(&on_disk),
        confed_converter::pretty::minify(body),
        "the copy is the server's markup, not a re-serialization of it"
    );
    assert_eq!(
        h.read("Onboarding/.Nested/storage.xml").unwrap(),
        "<p>Child.</p>\n"
    );
}

#[tokio::test]
async fn the_markup_copy_follows_the_page_and_is_not_an_attachment() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Notes", None, "<p>First.</p>");
    h.pull().await.unwrap();
    assert_eq!(h.read(".Notes/storage.xml").unwrap(), "<p>First.</p>\n");

    h.mock
        .remote_edit("1001", "<p>Second, from the server.</p>");
    h.pull().await.unwrap();
    assert_eq!(
        h.read(".Notes/storage.xml").unwrap(),
        "<p>Second, from the server.</p>\n"
    );

    h.edit_body("Notes.md", "\nA local addition.\n").unwrap();
    let outcome = h
        .engine
        .push(
            &mut h.ws,
            &PushOptions {
                with_attachments: true,
                ..Default::default()
            },
        )
        .await
        .expect("push");
    assert_eq!(outcome.pushed.len(), 1);
    assert!(
        outcome.attachments_uploaded.is_empty(),
        "the copy is not an attachment"
    );

    let on_disk = h.read(".Notes/storage.xml").unwrap();
    assert_eq!(
        confed_converter::pretty::minify(&on_disk),
        confed_converter::pretty::minify(&h.mock.page_body("1001").unwrap()),
        "it matches what the server now has"
    );
    assert!(on_disk.contains("A local addition"));

    let remote_attachments = h
        .engine
        .client()
        .list_attachments(&PageId::new("1001"))
        .await
        .unwrap();
    assert!(
        remote_attachments.is_empty(),
        "nothing was uploaded to Confluence"
    );
}

#[tokio::test]
async fn the_markup_copy_is_removed_with_its_page() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Doomed", None, "<p>Body.</p>");
    h.pull().await.unwrap();
    assert!(h.path(".Doomed/storage.xml").exists());

    h.mock.delete_page_directly("1001");
    h.pull().await.unwrap();
    assert!(
        !h.path(".Doomed").exists(),
        "no orphaned sidecar is left behind"
    );
}

#[tokio::test]
async fn pull_backfills_the_markup_copy_for_unchanged_pages() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Alpha", None, "<p>One.</p>");
    h.mock.seed_page("1002", "Beta", None, "<p>Two.</p>");
    h.pull().await.unwrap();

    std::fs::remove_file(h.path(".Alpha/storage.xml")).unwrap();
    std::fs::remove_file(h.path(".Beta/storage.xml")).unwrap();

    let outcome = h.pull().await.unwrap();
    assert!(outcome.is_empty(), "no page needed rewriting: {outcome:?}");

    assert_eq!(h.read(".Alpha/storage.xml").unwrap(), "<p>One.</p>\n");
    assert_eq!(h.read(".Beta/storage.xml").unwrap(), "<p>Two.</p>\n");
}

#[tokio::test]
async fn the_markup_copy_is_repaired_but_not_needlessly_rewritten() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Notes", None, "<p>Body.</p>");
    h.pull().await.unwrap();

    std::fs::write(h.path(".Notes/storage.xml"), "<p>Someone edited this.</p>").unwrap();
    h.pull().await.unwrap();
    assert_eq!(
        h.read(".Notes/storage.xml").unwrap(),
        "<p>Body.</p>\n",
        "the copy mirrors the server, so a hand edit is corrected"
    );

    let before = std::fs::metadata(h.path(".Notes/storage.xml"))
        .unwrap()
        .modified()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    h.pull().await.unwrap();
    let after = std::fs::metadata(h.path(".Notes/storage.xml"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(before, after, "an up-to-date copy is not rewritten");
}

#[tokio::test]
async fn backfilling_respects_the_pull_scope() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Wanted", None, "<p>One.</p>");
    h.mock.seed_page("1002", "Untouched", None, "<p>Two.</p>");
    h.pull().await.unwrap();

    std::fs::remove_file(h.path(".Wanted/storage.xml")).unwrap();
    std::fs::remove_file(h.path(".Untouched/storage.xml")).unwrap();

    h.engine
        .pull(
            &mut h.ws,
            &PullOptions {
                scope: vec!["Wanted.md".into()],
                ..PullOptions::everything()
            },
        )
        .await
        .expect("pull");

    assert!(
        h.path(".Wanted/storage.xml").exists(),
        "the page in scope is backfilled"
    );
    assert!(
        !h.path(".Untouched/storage.xml").exists(),
        "the page out of scope is left alone"
    );
}
