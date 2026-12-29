use crate::workspace_harness::{both_flavors, Harness};
use confed_api::Flavor;
use confed_core::sync::PushOptions;
use confed_core::worktree::{self, PageState};

both_flavors!(
    a_child_waits_for_a_parent_that_failed_to_be_created,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Home", None, "<p>Home.</p>");
        h.pull().await.unwrap();
        std::fs::create_dir_all(h.path("Home/Guide")).unwrap();
        h.write(
            "Home/Guide.md",
            "---\ntitle: Guide\nlabels: []\n---\n\n```confluence\n<p>open\n",
        )
        .unwrap();
        h.write(
            "Home/Guide/Chapter.md",
            "---\ntitle: Chapter\nlabels: []\n---\n\nChapter one.\n",
        )
        .unwrap();

        let outcome = h.push().await.unwrap();
        assert!(outcome.created.is_empty(), "{outcome:?}");
        assert_eq!(outcome.failed.len(), 2, "{outcome:?}");
        let chapter = outcome
            .failed
            .iter()
            .find(|f| f.title == "Chapter")
            .expect("chapter failed");
        assert!(chapter.error.contains("parent"), "{}", chapter.error);
        assert!(
            !h.mock
                .mutating_calls()
                .iter()
                .any(|c| c.starts_with("create_page")),
            "nothing was created: {:?}",
            h.mock.mutating_calls()
        );
    }
);

both_flavors!(
    a_new_local_file_is_created_on_the_server,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Parent", None, "<p>Parent page.</p>");
        h.pull().await.unwrap();

        std::fs::create_dir_all(h.path("Parent")).unwrap();
        h.write(
            "Parent/Child.md",
            "---\ntitle: Child\nlabels: []\n---\n\n# Child\n\nBrand new content.\n",
        )
        .unwrap();
        assert_eq!(
            worktree::scan(&h.ws)
                .unwrap()
                .find_path("Parent/Child.md")
                .unwrap()
                .state,
            PageState::LocalNew
        );

        let dry = h
            .engine
            .push(
                &mut h.ws,
                &PushOptions {
                    dry_run: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let parent = dry.created[0].parent.as_ref().expect("a parent is named");
        assert_eq!(parent.parent_id.as_deref(), Some("1001"));
        assert_eq!(parent.parent_title.as_deref(), Some("Parent"));

        let outcome = h.push().await.unwrap();
        assert_eq!(outcome.created.len(), 1);
        assert!(
            outcome.created[0].parent.is_none(),
            "only the dry run names it"
        );
        let page_id = &outcome.created[0].page_id;
        assert!(h.mock.page_exists(page_id));
        assert!(h
            .mock
            .page_body(page_id)
            .unwrap()
            .contains("Brand new content"));

        let written = h.read("Parent/Child.md").unwrap();
        assert!(written.contains(&format!("page_id: '{page_id}'")) || written.contains(page_id));
        assert_eq!(h.status(page_id).unwrap(), PageState::Unchanged);
    }
);

both_flavors!(
    a_create_whose_answer_was_lost_is_not_made_twice,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Parent", None, "<p>Parent page.</p>");
        h.pull().await.unwrap();
        std::fs::create_dir_all(h.path("Parent")).unwrap();
        h.write(
            "Parent/Child.md",
            "---\ntitle: Child\nlabels: []\n---\n\nBrand new content.\n",
        )
        .unwrap();

        h.mock.lose_create_answers(true);
        let first = h
            .engine
            .push(&mut h.ws, &PushOptions::default())
            .await
            .map_or(0, |o| o.created.len());
        assert_eq!(first, 0, "the create was not confirmed");
        assert!(
            !h.read("Parent/Child.md").unwrap().contains("page_id"),
            "no id to write down"
        );

        h.mock.lose_create_answers(false);
        let outcome = h.push().await.unwrap();
        assert_eq!(outcome.created.len(), 1, "{outcome:?}");
        let creates = h
            .mock
            .calls()
            .iter()
            .filter(|c| c.starts_with("create_page:"))
            .count();
        assert_eq!(
            creates,
            1,
            "the page was created once: {:?}",
            h.mock.calls()
        );

        let page_id = &outcome.created[0].page_id;
        assert_eq!(h.mock.page_parent(page_id).as_deref(), Some("1001"));
        assert!(h
            .read("Parent/Child.md")
            .unwrap()
            .contains(page_id.as_str()));
        assert_eq!(h.status(page_id).unwrap(), PageState::Unchanged);
        assert!(h
            .ws
            .state()
            .all_meta()
            .unwrap()
            .iter()
            .all(|(k, _)| !k.starts_with("pending_create:")));
    }
);

both_flavors!(
    a_lost_create_does_not_adopt_somebody_elses_page,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Parent", None, "<p>Parent page.</p>");
        h.pull().await.unwrap();
        std::fs::create_dir_all(h.path("Parent")).unwrap();
        h.write(
            "Parent/Child.md",
            "---\ntitle: Child\nlabels: []\n---\n\nOur words.\n",
        )
        .unwrap();

        h.mock.drop_creates(true);
        let _ = h.engine.push(&mut h.ws, &PushOptions::default()).await;
        h.mock.drop_creates(false);
        h.mock
            .seed_page("1500", "Child", Some("1001"), "<p>Their words.</p>");
        h.mock.remote_edit("1500", "<p>Their words, edited.</p>");

        let outcome = h.push().await.unwrap();
        assert!(
            outcome.created.is_empty(),
            "their page was not taken over: {outcome:?}"
        );
        assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
        assert!(
            outcome.failed[0].error.contains("already exists"),
            "{:?}",
            outcome.failed
        );
        assert!(h
            .mock
            .page_body("1500")
            .unwrap()
            .contains("Their words, edited"));
        assert!(
            h.read("Parent/Child.md").unwrap().contains("Our words"),
            "our file is as it was"
        );
        assert!(!h.read("Parent/Child.md").unwrap().contains("1500"));
    }
);

both_flavors!(
    an_edit_after_a_lost_create_is_still_pushed,
    |mut h: Harness| async move {
        h.write(
            "Draft.md",
            "---\ntitle: Draft\nlabels: []\n---\n\nFirst words.\n",
        )
        .unwrap();
        h.mock.lose_create_answers(true);
        let _ = h.engine.push(&mut h.ws, &PushOptions::default()).await;
        h.mock.lose_create_answers(false);
        h.edit_body("Draft.md", "\nSecond words.\n").unwrap();

        let outcome = h.push().await.unwrap();
        let page_id = outcome.created[0].page_id.clone();
        assert!(!h.mock.page_body(&page_id).unwrap().contains("Second words"));
        assert_eq!(h.status(&page_id).unwrap(), PageState::Modified);

        h.push().await.unwrap();
        assert!(h.mock.page_body(&page_id).unwrap().contains("Second words"));
        assert_eq!(h.status(&page_id).unwrap(), PageState::Unchanged);
    }
);

both_flavors!(
    a_title_taken_in_the_space_is_refused_by_the_server,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Taken", None, "<p>One.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Two.</p>");
        h.pull().await.unwrap();
        h.write(
            "Other.md",
            &h.read("Other.md")
                .unwrap()
                .replace("title: Other", "title: taken"),
        )
        .unwrap();
        let push = h.push().await.unwrap();
        assert_eq!(push.failed.len(), 1, "{push:?}");
        assert!(
            push.failed[0].error.contains("already exists"),
            "{:?}",
            push.failed
        );
        assert_eq!(h.mock.page_title("1002").as_deref(), Some("Other"));
    }
);

both_flavors!(
    new_pages_linking_each_other_keep_their_links,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Home", None, "<p>Home.</p>");
        h.pull().await.unwrap();
        h.write(
            "Pair A.md",
            "---\ntitle: Pair A\nlabels: []\n---\n\nSee [B](<Pair B.md>).\n",
        )
        .unwrap();
        h.write(
            "Pair B.md",
            "---\ntitle: Pair B\nlabels: []\n---\n\nSee [A](<Pair A.md>) and [gone](Missing.md).\n",
        )
        .unwrap();

        let dry = PushOptions {
            dry_run: true,
            with_comments: true,
            ..Default::default()
        };
        let planned = h.engine.push(&mut h.ws, &dry).await.expect("dry run");
        assert!(
            planned
                .warnings
                .iter()
                .any(|w| w.contains("Pair B.md") && w.contains("Missing.md")),
            "{planned:?}"
        );
        assert!(
            !planned.warnings.iter().any(|w| w.contains("Pair A.md:")),
            "{planned:?}"
        );

        let outcome = h.push().await.unwrap();
        assert_eq!(outcome.created.len(), 2, "{outcome:?}");
        assert!(
            outcome.warnings.iter().any(|w| w.contains("Missing.md")),
            "{outcome:?}"
        );
        for path in ["Pair A.md", "Pair B.md"] {
            let id =
                h.ws.state()
                    .get_page_by_path(path)
                    .unwrap()
                    .unwrap()
                    .page_id;
            let body = h.mock.page_body(&id).unwrap();
            assert!(
                body.contains("<ri:page ri:content-title=\"Pair"),
                "{path}: {body}"
            );
            assert!(!body.contains("href=\"Pair"), "{path}: {body}");
        }
        assert!(
            h.pull().await.unwrap().is_empty(),
            "nothing left to bring in"
        );
    }
);

#[tokio::test]
async fn what_a_push_creates_on_cloud_names_its_author() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Notes", None, "<p>Some text here.</p>");
    h.pull().await.unwrap();
    h.write(
        "Fresh.md",
        "---\ntitle: Fresh\nlabels: []\n---\n\nNew page.\n",
    )
    .unwrap();
    let body = h
        .read("Notes.md")
        .unwrap()
        .replace("text here", "<!--c new A remark.-->text<!--/c new--> here");
    h.write("Notes.md", &body).unwrap();

    let pushed = h.push().await.unwrap();
    assert_eq!(pushed.created.len(), 1, "{pushed:?}");
    assert_eq!(pushed.comments_added.len(), 1, "{pushed:?}");
    let fresh = h.read("Fresh.md").unwrap();
    assert!(fresh.contains("author: Test User"), "{fresh}");
    let notes = h.read("Notes.md").unwrap();
    assert!(notes.contains("Test User: A remark."), "{notes}");
    assert!(
        !fresh.contains("acc-1") && !notes.contains("acc-1"),
        "no account id shown"
    );

    h.pull().await.unwrap();
    let notes = h.read("Notes.md").unwrap();
    assert!(
        notes.contains("Test User: A remark.") && !notes.contains("acc-1"),
        "pulled: {notes}"
    );
    h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap();
    let notes = h.read("Notes.md").unwrap();
    assert!(
        notes.contains("Test User: A remark.") && !notes.contains("acc-1"),
        "refreshed: {notes}"
    );
}

#[tokio::test]
async fn a_cloud_author_is_named_in_the_file() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_user("557058:aaaa", "alice", "Alice Ng");
    h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
    h.mock.set_page_author("1001", "557058:aaaa");
    h.pull().await.unwrap();
    let file = h.read("Doc.md").unwrap();
    assert!(file.contains("author: Alice Ng"), "{file}");
    assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
}
