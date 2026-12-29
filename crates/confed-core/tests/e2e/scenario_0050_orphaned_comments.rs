use crate::workspace_harness::{both_flavors, Harness};
use confed_api::{CommentKind, InlineAnchor};
use confed_core::sync::{PullOptions, PushOptions};
use confed_core::worktree::PageState;

both_flavors!(
    deleting_the_text_of_an_open_comment_warns_that_it_will_be_orphaned,
    |mut h: Harness| async move {
        h.mock.seed_page(
        "1001",
        "Onboarding",
        None,
        "<p>Read this during your first week checklist and then ask questions.</p><p>Other.</p>",
    );
        h.mock
            .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
        h.pull().await.unwrap();

        let file = h.read("Onboarding.md").unwrap();
        let kept: String = file
            .split_inclusive('\n')
            .filter(|l| !l.contains("first week"))
            .collect();
        h.write("Onboarding.md", &kept).unwrap();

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
        assert!(
            dry.warnings.iter().any(|w| w.contains("will be orphaned")),
            "{:?}",
            dry.warnings
        );
        let push = h.push().await.unwrap();
        assert!(
            push.warnings.iter().any(|w| w.contains("will be orphaned")),
            "{:?}",
            push.warnings
        );

        h.mock.seed_page(
            "1002",
            "Kept",
            None,
            "<p>Read this during your first week checklist.</p><p>B.</p>",
        );
        h.mock
            .seed_comment("1002", "<p>Link the template?</p>", CommentKind::Inline);
        h.pull().await.unwrap();
        h.write(
            "Kept.md",
            &h.read("Kept.md").unwrap().replace("B.", "B, edited."),
        )
        .unwrap();
        let push = h.push().await.unwrap();
        assert!(push.warnings.is_empty(), "{:?}", push.warnings);
    }
);

both_flavors!(
    a_push_keeps_a_marker_added_on_the_server_since_the_pull,
    |mut h: Harness| async move {
        let storage = "<h5>Heading five</h5><p>Other paragraph.</p>";
        h.mock.seed_page("1001", "Notes", None, storage);
        h.pull().await.unwrap();
        let comment = h.mock.remote_inline_comment("1001", "Heading five", 0);
        let marker = format!("ac:ref=\"marker-{comment}\"");

        h.write(
            "Notes.md",
            &h.read("Notes.md")
                .unwrap()
                .replace("Other paragraph.", "Edited paragraph."),
        )
        .unwrap();
        let outcome = h.push().await.unwrap();
        assert_eq!(outcome.pushed.len(), 1, "{outcome:?}");
        let body = h.mock.page_body("1001").unwrap();
        assert!(body.contains("Edited paragraph."), "{body}");
        assert!(
            body.contains(&marker),
            "the other person's marker is kept: {body}"
        );
    }
);

both_flavors!(
    a_pull_takes_in_a_marker_added_without_a_new_version,
    |mut h: Harness| async move {
        let storage = "<h5>Heading five</h5><p>Other paragraph.</p>";
        h.mock.seed_page("1001", "Notes", None, storage);
        h.pull().await.unwrap();
        let comment = h.mock.remote_inline_comment("1001", "Heading five", 0);
        let marker = format!("ac:ref=\"marker-{comment}\"");
        h.pull().await.unwrap();
        let base = h.ws.state().get_page("1001").unwrap().unwrap();
        assert!(
            base.storage_body.contains(&marker),
            "the base has the marker: {}",
            base.storage_body
        );
        assert!(h.read(".Notes/storage.xml").unwrap().contains(&marker));
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);

        h.write(
            "Notes.md",
            &h.read("Notes.md")
                .unwrap()
                .replace("Other paragraph.", "Edited paragraph."),
        )
        .unwrap();
        h.push().await.unwrap();
        let body = h.mock.page_body("1001").unwrap();
        assert!(
            body.contains(&marker),
            "the other person's marker is kept: {body}"
        );
    }
);

both_flavors!(
    an_edit_keeps_a_marker_the_file_does_not_show,
    |h: Harness| async move {
        let storage = "<p>First paragraph has a commented phrase here.</p><p>Second.</p>";
        for no_comments_pull in [false, true] {
            let mut h = Harness::new(h.mock.flavor()).unwrap();
            h.mock.seed_page("1001", "Notes", None, storage);
            let comment = h.mock.remote_inline_comment("1001", "commented phrase", 0);
            let marker = format!("<ac:inline-comment-marker ac:ref=\"marker-{comment}\">");
            h.pull().await.unwrap();
            if no_comments_pull {
                let opts = PullOptions {
                    with_attachments: true,
                    ..Default::default()
                };
                h.engine.pull(&mut h.ws, &opts).await.expect("pull");
            } else {
                h.ws.state()
                    .set_meta(confed_core::sync::MARKS_MODE_KEY, "off")
                    .unwrap();
                h.pull().await.unwrap();
            }
            if !no_comments_pull {
                assert!(
                    !h.read("Notes.md").unwrap().contains("<!--c"),
                    "no marks in the file"
                );
            }

            h.write(
                "Notes.md",
                &h.read("Notes.md")
                    .unwrap()
                    .replace("First paragraph", "Opening paragraph"),
            )
            .unwrap();
            h.push().await.unwrap();
            let body = h.mock.page_body("1001").unwrap();
            assert!(body.contains("Opening paragraph"), "{body}");
            assert!(
                body.contains(&format!(
                    "{marker}commented phrase</ac:inline-comment-marker>"
                )),
                "no_comments_pull={no_comments_pull}: the marker is kept: {body}"
            );

            let file: Vec<String> = h
                .read("Notes.md")
                .unwrap()
                .lines()
                .map(|l| {
                    if l.starts_with("Opening") {
                        "Opening has nothing.".into()
                    } else {
                        l.into()
                    }
                })
                .collect();
            h.write("Notes.md", &(file.join("\n") + "\n")).unwrap();
            let outcome = h.push().await.unwrap();
            let body = h.mock.page_body("1001").unwrap();
            assert!(!body.contains(&marker), "{body}");
            assert!(
                outcome
                    .warnings
                    .iter()
                    .any(|w| w.contains("orphaned") && w.contains(comment.as_str())),
                "{outcome:?}"
            );
        }
    }
);

both_flavors!(
    deleting_the_commented_occurrence_orphans_the_comment,
    |mut h: Harness| async move {
        h.mock.seed_page(
            "1001",
            "Notes",
            None,
            "<p>Alpha has Gamma delta one, said the first paragraph.</p>\
         <p>Then much later on, Gamma delta two, says the other.</p>",
        );
        let comment = h.mock.remote_inline_comment("1001", "Gamma delta", 1);
        h.pull().await.unwrap();
        assert!(h
            .read("Notes.md")
            .unwrap()
            .contains(&format!("<!--c {comment}")));

        let file = h.read("Notes.md").unwrap();
        let file: Vec<&str> = file
            .lines()
            .filter(|l| !l.starts_with("Then much later"))
            .collect();
        h.write("Notes.md", &(file.join("\n") + "\n")).unwrap();
        let outcome = h.push().await.unwrap();
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains("orphaned") && w.contains(comment.as_str())),
            "{outcome:?}"
        );
        let body = h.mock.page_body("1001").unwrap();
        assert!(!body.contains("inline-comment-marker"), "{body}");

        h.pull().await.unwrap();
        assert!(
            !h.read("Notes.md").unwrap().contains("<!--c"),
            "not placed on the first one"
        );
        h.write(
            "Notes.md",
            &h.read("Notes.md")
                .unwrap()
                .replace("said the first", "says the first"),
        )
        .unwrap();
        h.push().await.unwrap();
        let body = h.mock.page_body("1001").unwrap();
        assert!(!body.contains("inline-comment-marker"), "{body}");
    }
);

both_flavors!(
    a_refresh_does_not_place_a_comment_whose_marker_is_gone,
    |mut h: Harness| async move {
        h.mock.seed_page(
            "1001",
            "Notes",
            None,
            "<p>Repeated words.</p><p>Repeated words.</p>",
        );
        let comment = h.mock.remote_inline_comment("1001", "Repeated words.", 1);
        h.pull().await.unwrap();
        let file = h.read("Notes.md").unwrap();
        assert!(file.contains(&format!("<!--c {comment}")), "{file}");
        let kept: String = file
            .split_inclusive('\n')
            .filter(|l| !l.contains("<!--c"))
            .collect();
        h.write("Notes.md", &kept).unwrap();
        h.push().await.unwrap();
        assert!(!h
            .mock
            .page_body("1001")
            .unwrap()
            .contains("inline-comment-marker"));

        h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap();
        let file = h.read("Notes.md").unwrap();
        assert!(
            !file.contains("<!--c"),
            "not placed on the other occurrence:\n{file}"
        );
        h.write(
            "Notes.md",
            &file.replace("Repeated words.", "Repeated words, edited."),
        )
        .unwrap();
        h.push().await.unwrap();
        let body = h.mock.page_body("1001").unwrap();
        assert!(!body.contains("inline-comment-marker"), "{body}");
    }
);

both_flavors!(
    a_posted_comment_whose_text_is_deleted_stays_off_the_page,
    |mut h: Harness| async move {
        h.mock.seed_page(
        "1001",
        "Notes",
        None,
        "<p>One sentence opens.</p><p>Another sentence ends.</p><p>Repeated words.</p><p>Repeated words.</p>",
    );
        h.pull().await.unwrap();
        let file = h.read("Notes.md").unwrap();
        let at = file.rfind("Repeated words.").unwrap();
        let mut drafted = file.clone();
        drafted.replace_range(
            at..at + "Repeated words.".len(),
            "R<!--c new On the last words.-->epeated words.<!--/c new-->",
        );
        h.write("Notes.md", &drafted).unwrap();
        let pushed = h.push().await.unwrap();
        assert_eq!(pushed.comments_added.len(), 1, "{pushed:?}");
        h.pull().await.unwrap();

        let file = h.read("Notes.md").unwrap();
        let kept: String = file
            .split_inclusive('\n')
            .filter(|l| !l.contains("<!--c"))
            .collect();
        assert_ne!(kept, file, "the mark was there:\n{file}");
        h.write("Notes.md", &kept).unwrap();
        let pushed = h.push().await.unwrap();
        assert!(
            pushed.warnings.iter().any(|w| w.contains("orphaned")),
            "{pushed:?}"
        );
        h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap();
        let file = h.read("Notes.md").unwrap();
        assert!(!file.contains("<!--c"), "not placed by a refresh:\n{file}");
        let records = h.ws.state().page_comments("1001").unwrap();
        let anchor: InlineAnchor =
            serde_json::from_str(records[0].anchor.as_deref().unwrap()).unwrap();
        assert!(
            anchor.orphaned,
            "known to be orphaned, though the server still says open"
        );
        h.write(
            "Notes.md",
            &file.replace("Repeated words.", "Repeated words, edited."),
        )
        .unwrap();
        h.push().await.unwrap();
        let body = h.mock.page_body("1001").unwrap();
        assert!(
            !body.contains("inline-comment-marker"),
            "never on the other occurrence: {body}"
        );
    }
);
