use crate::workspace_harness::{both_flavors, Harness, COMMENTED};
use confed_api::{CommentKind, ConfluenceClient, Flavor, PageId};

both_flavors!(
    comments_are_written_to_the_sidecar,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.mock.seed_comment(
            "1001",
            "<p>Should this mention the VPN?</p>",
            CommentKind::Footer,
        );
        h.pull().await.unwrap();

        let sidecar = h.read(".Discussed/comments.md").unwrap();
        assert!(sidecar.contains("# Comments — Discussed"));
        assert!(sidecar.contains("Should this mention the VPN?"));
        assert!(sidecar.contains("confed:comment"));
    }
);

both_flavors!(
    a_comment_draft_is_posted_on_push,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.mock
            .seed_comment("1001", "<p>Existing thread.</p>", CommentKind::Footer);
        h.pull().await.unwrap();

        let mut sidecar = h.read(".Discussed/comments.md").unwrap();
        sidecar.push_str("\n<!-- confed:new -->\nReviewed for Q3.\n");
        h.write(".Discussed/comments.md", &sidecar).unwrap();

        let outcome = h.push().await.unwrap();
        assert_eq!(outcome.comments_added.len(), 1, "the draft is posted");

        let posted = h
            .engine
            .client()
            .list_comments(&PageId::new("1001"))
            .await
            .unwrap();
        assert!(posted
            .iter()
            .any(|c| c.body_storage.contains("Reviewed for Q3")));
    }
);

both_flavors!(
    a_failing_comment_draft_does_not_hide_what_was_pushed,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Edited", None, "<p>Body.</p>");
        h.mock.seed_page("1002", "Discussed", None, "<p>Body.</p>");
        h.pull().await.unwrap();
        h.write(
            "Edited.md",
            &h.read("Edited.md")
                .unwrap()
                .replace("Body.", "Body, edited."),
        )
        .unwrap();
        std::fs::create_dir_all(h.path(".Discussed")).unwrap();
        h.write(
        ".Discussed/comments.md",
        "# Comments — Discussed\n\n<!-- confed:new anchor=\"text that is not on the page\" -->\nA note.\n",
    ).unwrap();

        let outcome = h.push().await.unwrap();
        assert_eq!(outcome.pushed.len(), 1, "{outcome:?}");
        assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
        assert_eq!(outcome.failed[0].page_id, "1002");
        assert!(h.mock.page_body("1001").unwrap().contains("Body, edited."));
    }
);

both_flavors!(
    a_comment_whose_answer_was_lost_is_not_posted_twice,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.mock
            .seed_comment("1001", "<p>Existing thread.</p>", CommentKind::Footer);
        h.pull().await.unwrap();
        let mut sidecar = h.read(".Discussed/comments.md").unwrap();
        sidecar.push_str("\n<!-- confed:new -->\nReviewed for Q3.\n");
        h.write(".Discussed/comments.md", &sidecar).unwrap();

        h.mock.lose_comment_answers(true);
        let first = h.push().await.unwrap();
        assert_eq!(first.failed.len(), 1, "{first:?}");
        h.mock.lose_comment_answers(false);

        let second = h.push().await.unwrap();
        assert_eq!(
            second.comments_added.len(),
            1,
            "the lost post is found: {second:?}"
        );
        let posted = h
            .engine
            .client()
            .list_comments(&PageId::new("1001"))
            .await
            .unwrap();
        let copies = posted
            .iter()
            .filter(|c| c.body_storage.contains("Reviewed for Q3"))
            .count();
        assert_eq!(copies, 1, "posted once, not twice");
        assert!(
            !h.read(".Discussed/comments.md")
                .unwrap()
                .contains("confed:new"),
            "the draft is gone"
        );
    }
);

both_flavors!(
    a_refused_draft_is_one_failure_not_the_whole_push,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Teams", None, "<p>The platform team owns it.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Other.</p>");
        h.pull().await.unwrap();
        let file = h.read("Teams.md").unwrap().replace(
            "The platform team owns it.",
            "The <!--c new Still right?-->platform team<!--/c new--> owns it.",
        );
        h.write("Teams.md", &file).unwrap();
        h.edit_body("Other.md", "\nAn edit.\n").unwrap();
        h.mock.refuse_inline_comments(true);

        let outcome = h.push().await.unwrap();
        assert_eq!(outcome.pushed.len(), 1, "the edit still went: {outcome:?}");
        assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
        assert_eq!(outcome.failed[0].page_id, "1001");
        assert!(
            h.read("Teams.md").unwrap().contains("<!--c new"),
            "the draft is kept"
        );
    }
);

#[tokio::test]
async fn comment_bodies_carry_mentions_and_page_links() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Test", None, "<p>Фраза 3.</p>");
    h.mock.seed_page("1002", "Glossary", None, "<p>g</p>");
    h.pull().await.unwrap();
    let sidecar = ".Test/comments.md";
    let existing = std::fs::read_to_string(h.path(sidecar)).unwrap_or_default();
    h.write(
        sidecar,
        &format!(
            "{existing}\n<!-- confed:new anchor=\"Фраза 3.\" -->\n\
             [@Danny](user:8a8b81), see [Glossary](Glossary.md).\n"
        ),
    )
    .unwrap();
    let outcome = h.push().await.unwrap();
    assert_eq!(outcome.comments_added.len(), 1, "{outcome:?}");
    let posted = h.mock.list_comments(&PageId::new("1001")).await.unwrap();
    let body = &posted.last().unwrap().body_storage;
    assert!(
        body.contains(r#"<ri:user ri:userkey="8a8b81" />"#),
        "{body}"
    );
    assert!(
        body.contains(r#"<ri:page ri:content-id="1002" />"#)
            || body.contains(r#"ri:content-title="Glossary""#),
        "{body}"
    );
}

both_flavors!(
    comment_bodies_are_converted_with_the_pages_context,
    |mut h: Harness| async move {
        h.mock.seed_user("8a8b81", "dana", "Dana");
        h.mock.seed_page("1001", "Notes", None, "<p>Body.</p>");
        h.mock.seed_page("1002", "Glossary", None, "<p>Terms.</p>");
        h.mock.seed_comment(
            "1001",
            "<p>Ask <ac:link><ri:user ri:userkey=\"8a8b81\" /></ac:link>, see \
         <ac:link><ri:page ri:content-title=\"Glossary\" /></ac:link>.</p>",
            CommentKind::Footer,
        );
        h.pull().await.unwrap();
        let sidecar = h.read(".Notes/comments.md").unwrap();
        assert!(!sidecar.contains("```confluence"), "{sidecar}");
        assert!(sidecar.contains("Glossary.md"), "{sidecar}");
        assert!(sidecar.contains("Dana"), "{sidecar}");
    }
);

#[tokio::test]
async fn a_queued_resolve_survives_a_pull() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
    let id = h
        .mock
        .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
    h.pull().await.unwrap();

    let request = format!("<!-- confed:resolve id={id} -->");
    let sidecar = h.read(".Onboarding/comments.md").unwrap() + &format!("\n{request}\n");
    h.write(".Onboarding/comments.md", &sidecar).unwrap();

    let outcome = h.pull().await.unwrap();
    assert!(
        outcome.is_empty(),
        "a request is not a change on the server: {outcome:?}"
    );
    assert!(
        h.read(".Onboarding/comments.md")
            .unwrap()
            .contains(&request),
        "the request is kept"
    );
    assert_eq!(
        confed_core::sync::pending_comment_work(&h.ws, "Onboarding.md"),
        1
    );

    h.mock.resolve_seeded(&id);
    h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap();
    let sidecar = h.read(".Onboarding/comments.md").unwrap();
    assert!(sidecar.contains("resolved=true"), "{sidecar}");
    assert!(
        !sidecar.contains(&request),
        "nothing left to resolve: {sidecar}"
    );
}

#[tokio::test]
async fn a_renamed_page_keeps_its_comment_drafts() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Before", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    h.pull().await.unwrap();
    let mut sidecar = h.read(".Before/comments.md").unwrap();
    sidecar.push_str("\n<!-- confed:new -->\nA draft of mine.\n");
    h.write(".Before/comments.md", &sidecar).unwrap();

    h.mock.rename_page("1001", "After");
    h.pull().await.unwrap();
    let sidecar = h.read(".After/comments.md").unwrap();
    assert!(sidecar.contains("A comment."), "{sidecar}");
    assert!(sidecar.contains("A draft of mine."), "{sidecar}");
    assert!(!h.path(".Before").exists());
}
