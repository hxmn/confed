use crate::workspace_harness::{both_flavors, pull_page, Harness};
use confed_api::{ConfluenceClient, Flavor, PageId};
use confed_core::worktree::PageState;

both_flavors!(
    a_link_to_a_page_not_pulled_goes_back_as_a_page_link,
    |mut h: Harness| async move {
        h.mock.seed_page(
            "1001",
            "A",
            None,
            r#"<p>Read <ac:link><ri:page ri:content-title="B" /></ac:link> first.</p>"#,
        );
        h.mock.seed_page("1002", "B", None, "<p>B.</p>");
        pull_page(&mut h, "1001").await.unwrap();
        let file = h.read("A.md").unwrap();
        assert!(file.contains("(B.md)"), "{file}");
        assert!(!h.path("B.md").exists(), "B is not pulled");

        h.write("A.md", &file.replace("first.", "before anything else."))
            .unwrap();
        assert_eq!(h.push().await.unwrap().pushed.len(), 1);
        let body = h.mock.page_body("1001").unwrap();
        assert!(
            !body.contains("href=\"B.md\""),
            "a dead link went up: {body}"
        );
        assert!(body.contains("<ac:link"), "{body}");
    }
);

#[tokio::test]
async fn mentions_render_as_named_profile_links() {
    for flavor in [Flavor::Cloud, Flavor::DataCenter] {
        let mut h = Harness::new(flavor).unwrap();
        h.mock
            .seed_user("6cb6d404f61e0043d34f805b8eca16d6", "alice.ng", "Alice Ng");
        h.mock.seed_page(
            "1001",
            "Onboarding",
            None,
            "<p>Ask <ac:link><ri:user ri:userkey=\"6cb6d404f61e0043d34f805b8eca16d6\"/>\
             </ac:link> about it.</p>",
        );
        h.pull().await.unwrap();

        let body = h.read("Onboarding.md").unwrap();
        assert!(body.contains("[@Alice Ng]"), "{flavor}: got {body}");
        assert!(
            !body.contains("[6cb6d404"),
            "{flavor}: the reader sees a name, not the opaque key: {body}"
        );

        match flavor {
            Flavor::DataCenter => assert!(
                body.contains("/display/~alice.ng"),
                "{flavor}: expected a tilde-username profile URL, got {body}"
            ),
            Flavor::Cloud => assert!(
                body.contains("/people/6cb6d404f61e0043d34f805b8eca16d6"),
                "{flavor}: expected an account-id profile URL, got {body}"
            ),
        }
    }
}

#[tokio::test]
async fn an_unresolvable_mention_keeps_its_markup_and_heals_later() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page(
        "1001",
        "Onboarding",
        None,
        "<p>Ask <ac:link><ri:user ri:userkey=\"unknown-key\"/></ac:link> about it.</p>",
    );
    h.pull().await.unwrap();

    let body = h.read("Onboarding.md").unwrap();
    assert!(
        body.contains("```confluence"),
        "the block is preserved: {body}"
    );
    assert!(body.contains("ri:userkey=\"unknown-key\""));
    assert!(
        !body.contains("display/~unknown-key"),
        "no link to a profile that does not exist"
    );

    h.mock.seed_user("unknown-key", "bob.kaur", "Bob Kaur");
    h.pull().await.unwrap();

    let body = h.read("Onboarding.md").unwrap();
    assert!(
        body.contains("[@Bob Kaur](https://wiki.mock.test/display/~bob.kaur)"),
        "got {body}"
    );
    assert!(!body.contains("```confluence"));
}

#[tokio::test]
async fn an_edited_mention_survives_the_round_trip() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_user("key-1", "alice.ng", "Alice Ng");
    h.mock.seed_page(
        "1001",
        "Notes",
        None,
        "<p>Ask <ac:link><ri:user ri:userkey=\"key-1\"/></ac:link> about it.</p>",
    );
    h.pull().await.unwrap();

    let edited = h
        .read("Notes.md")
        .unwrap()
        .replace("about it.", "about the rollout.");
    h.write("Notes.md", &edited).unwrap();
    h.push().await.unwrap();

    let body = h.mock.page_body("1001").unwrap();
    assert!(
        body.contains(r#"<ri:user ri:userkey="key-1""#),
        "the mention is intact: {body}"
    );
    assert!(body.contains("about the rollout"));
}

#[tokio::test]
async fn page_links_are_written_the_way_each_server_reads_them() {
    let target_title = "Модель: Разделы (с учетом всех примечаний)";
    for flavor in [Flavor::DataCenter, Flavor::Cloud] {
        let mut h = Harness::new(flavor).unwrap();
        h.mock
            .seed_page("1002", target_title, None, "<p>Target.</p>");
        h.mock.seed_page(
            "1001",
            "Source",
            None,
            &format!(
                "<p>See <ac:link><ri:page ri:content-title=\"{target_title}\" /></ac:link> first.</p>\
                 <p>Other paragraph.</p>"
            ),
        );
        h.pull().await.unwrap();
        let target_file = h.ws.state().get_page("1002").unwrap().unwrap().local_path;
        assert_ne!(
            target_file,
            format!("{target_title}.md"),
            "the file name is sanitized"
        );
        let source = h.read("Source.md").unwrap();
        assert!(
            source.contains(&format!("({target_file})"))
                || source.contains(&format!("(<{target_file}>)")),
            "{flavor}: a relative link to the local file: {source}"
        );
        assert_eq!(
            h.status("1001").unwrap(),
            PageState::Unchanged,
            "{flavor}: no phantom change"
        );

        h.write("Source.md", &source.replace(" first.", " before anything."))
            .unwrap();
        let sidecar = ".Source/comments.md";
        let existing = std::fs::read_to_string(h.path(sidecar)).unwrap_or_default();
        h.write(
            sidecar,
            &format!("{existing}\n<!-- confed:new -->\nAlso [the model](<{target_file}>).\n"),
        )
        .unwrap();
        h.push().await.unwrap();

        let body = h.mock.page_body("1001").unwrap();
        let comment = h.mock.list_comments(&PageId::new("1001")).await.unwrap();
        let comment = &comment.last().unwrap().body_storage;
        for stored in [&body, comment] {
            assert!(
                stored.contains(&format!("ri:content-title=\"{target_title}\"")),
                "{flavor}: {stored}"
            );
            assert!(
                !stored.contains("<ri:page />"),
                "{flavor}: a link to nothing: {stored}"
            );
        }
    }
}
