use crate::workspace_harness::{both_flavors, Harness, COMMENTED};
use confed_api::{CommentKind, Flavor, PageId};
use confed_core::state::SyncState;
use confed_core::sync::{PullOptions, PushOptions};
use confed_core::worktree::PageState;

both_flavors!(
    inline_comments_are_shown_as_marks_in_the_body,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
        let id = h
            .mock
            .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
        h.pull().await.unwrap();

        let file = h.read("Onboarding.md").unwrap();
        let expected = format!(
        "Read this during your <!--c {id} Alice Ng: Link the template?-->first week checklist<!--/c {id}--> and then ask questions."
    );
        assert!(file.contains(&expected), "{file}");
        assert_eq!(
            h.status("1001").unwrap(),
            PageState::Unchanged,
            "a mark is not a local change"
        );
        assert_eq!(h.comment_drafts("1001").unwrap(), 0);

        let again = h.pull().await.unwrap();
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(
            h.read("Onboarding.md").unwrap(),
            file,
            "a second pull is byte-for-byte stable"
        );

        h.mock.resolve_seeded(&id);
        h.mock.remote_edit("1001", COMMENTED);
        h.pull().await.unwrap();
        let file = h.read("Onboarding.md").unwrap();
        assert!(
            !file.contains("<!--c"),
            "resolved threads are not shown: {file}"
        );
        assert!(
            file.contains("first week checklist"),
            "the text itself stays"
        );
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
    }
);

both_flavors!(
    marks_mode_controls_what_is_written,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
        let id = h
            .mock
            .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);

        h.ws.state()
            .set_meta(confed_core::sync::MARKS_MODE_KEY, "ids")
            .unwrap();
        h.pull().await.unwrap();
        assert!(h
            .read("Onboarding.md")
            .unwrap()
            .contains(&format!("<!--c {id}-->first week checklist<!--/c {id}-->")));

        h.ws.state()
            .set_meta(confed_core::sync::MARKS_MODE_KEY, "off")
            .unwrap();
        h.pull().await.unwrap();
        assert!(
            !h.read("Onboarding.md").unwrap().contains("<!--c"),
            "off means no marks at all"
        );
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
    }
);

#[tokio::test]
async fn a_new_mark_pushes_as_an_inline_comment() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page(
        "1001",
        "Teams",
        None,
        "<p>The platform team owns it.</p><p>The platform team is small.</p>",
    );
    h.pull().await.unwrap();

    let file = h.read("Teams.md").unwrap().replace(
        "The platform team is small.",
        "The <!--c new Still the right team?-->platform team<!--/c new--> is small.",
    );
    h.write("Teams.md", &file).unwrap();
    assert_eq!(
        h.status("1001").unwrap(),
        PageState::Unchanged,
        "a draft is comment work, not page work"
    );
    assert_eq!(h.comment_drafts("1001").unwrap(), 1);

    let plan = h
        .engine
        .plan_push(
            &h.ws,
            &PushOptions {
                with_comments: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(plan.comment_ops.len(), 1, "{plan:?}");
    assert!(plan.comment_ops[0].contains("platform team"));

    let outcome = h.push().await.unwrap();
    assert_eq!(outcome.comments_added.len(), 1);
    let id = &outcome.comments_added[0];

    let file = h.read("Teams.md").unwrap();
    assert!(
        !file.contains("<!--c new"),
        "the draft was rewritten: {file}"
    );
    assert!(
        file.contains(&format!("<!--c {id} ")),
        "…with its id: {file}"
    );
    assert!(
        file.contains(&format!("platform team<!--/c {id}--> is small")),
        "{file}"
    );
    assert_eq!(h.comment_drafts("1001").unwrap(), 0);
    assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);

    let comments = h
        .engine
        .client()
        .list_comments(&PageId::new("1001"))
        .await
        .unwrap();
    let anchor = comments[0].anchor.as_ref().expect("inline anchor");
    assert_eq!(anchor.text, "platform team");

    let marker = format!("<ac:inline-comment-marker ac:ref=\"marker-{id}\">platform team</ac:inline-comment-marker> is small");
    assert!(h.mock.page_body("1001").unwrap().contains(&marker));
    let base = h.ws.state().get_page("1001").unwrap().unwrap();
    assert!(
        base.storage_body.contains(&marker),
        "the base carries the marker: {}",
        base.storage_body
    );
    assert!(h.read(".Teams/storage.xml").unwrap().contains(&marker));

    h.edit_body("Teams.md", "\nAn unrelated paragraph.\n")
        .unwrap();
    h.push().await.unwrap();
    let body = h.mock.page_body("1001").unwrap();
    assert!(
        body.contains(&marker),
        "the marker survived an unrelated push: {body}"
    );
    assert!(body.contains("An unrelated paragraph"));

    let again = h.push().await.unwrap();
    assert!(again.comments_added.is_empty(), "posted once");
}

both_flavors!(
    an_edited_commented_paragraph_keeps_its_marker,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
        let id = h
            .mock
            .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
        h.pull().await.unwrap();

        let file = h
            .read("Onboarding.md")
            .unwrap()
            .replace("ask questions", "ask many questions");
        h.write("Onboarding.md", &file).unwrap();
        assert_eq!(h.status("1001").unwrap(), PageState::Modified);
        h.push().await.unwrap();

        let body = h.mock.page_body("1001").unwrap();
        assert!(body.contains("ask many questions"), "{body}");
        assert!(
        body.contains("<ac:inline-comment-marker ac:ref=\"marker-1\">first week checklist</ac:inline-comment-marker>"),
        "the regenerated paragraph still carries the marker: {body}"
    );
        let file = h.read("Onboarding.md").unwrap();
        assert!(
            file.contains(&format!("<!--c {id} ")),
            "the mark stays after push: {file}"
        );
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
    }
);

both_flavors!(
    a_deleted_mark_is_re_placed_without_touching_edits,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
        let id = h
            .mock
            .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
        h.pull().await.unwrap();

        let raw = h.read("Onboarding.md").unwrap();
        let stripped = confed_converter::marks::strip(&raw).body + "\nA local addition.\n";
        h.write("Onboarding.md", &stripped).unwrap();
        assert!(!h.read("Onboarding.md").unwrap().contains("<!--c"));

        h.engine
            .pull(
                &mut h.ws,
                &PullOptions {
                    no_fetch: true,
                    ..PullOptions::everything()
                },
            )
            .await
            .expect("pull");
        let file = h.read("Onboarding.md").unwrap();
        assert!(
            file.contains(&format!("<!--c {id} ")),
            "re-placed by text search: {file}"
        );
        assert!(file.contains("A local addition."), "edits kept: {file}");
        assert_eq!(h.status("1001").unwrap(), PageState::Modified);
    }
);

#[tokio::test]
async fn a_conflicted_page_keeps_drafts_but_no_marks() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    let body = format!("<p>Shared.</p>{COMMENTED}");
    h.mock.seed_page("1001", "Doc", None, &body);
    let id = h
        .mock
        .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
    h.pull().await.unwrap();

    let file = h
        .read("Doc.md")
        .unwrap()
        .replace("Shared.", "Ours.")
        .replace(
            "ask questions",
            "ask <!--c new Who?-->questions<!--/c new-->",
        );
    h.write("Doc.md", &file).unwrap();
    h.mock
        .remote_edit("1001", &body.replace("Shared.", "Theirs."));
    h.pull().await.unwrap();
    assert_eq!(h.status("1001").unwrap(), PageState::Conflicted);

    let file = h.read("Doc.md").unwrap();
    assert!(
        !file.contains(&format!("<!--c {id}")),
        "no marks in a conflicted file: {file}"
    );
    assert!(
        file.contains("<!--c new Who?-->"),
        "the draft is kept: {file}"
    );

    let resolved = confed_core::merge::has_conflict_markers(&file);
    assert!(resolved, "sanity: the file had conflict hunks");
    let fixed: Vec<&str> = file
        .lines()
        .filter(|l| {
            !l.starts_with("<<<<<<<")
                && !l.starts_with("|||||||")
                && !l.starts_with("=======")
                && !l.starts_with(">>>>>>>")
        })
        .filter(|l| *l != "Shared." && *l != "Theirs.")
        .collect();
    h.write("Doc.md", &(fixed.join("\n") + "\n")).unwrap();
    h.ws.state()
        .set_sync_state("1001", SyncState::Clean)
        .unwrap();
    h.engine
        .pull(
            &mut h.ws,
            &PullOptions {
                no_fetch: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("pull");
    let file = h.read("Doc.md").unwrap();
    assert!(
        file.contains(&format!("<!--c {id} ")),
        "marks are back: {file}"
    );
    assert!(file.contains("<!--c new Who?-->"), "{file}");
}

both_flavors!(
    a_comment_inside_a_raw_block_never_marks_the_fence,
    |mut h: Harness| async move {
        let storage = "<p>Intro.</p><ac:structured-macro ac:name=\"mystery\"><ac:parameter ac:name=\"x\">(<ac:inline-comment-marker ac:ref=\"marker-1\">first week checklist</ac:inline-comment-marker>)</ac:parameter></ac:structured-macro>";
        h.mock.seed_page("1001", "Raw", None, storage);
        h.mock
            .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
        h.pull().await.unwrap();

        let file = h.read("Raw.md").unwrap();
        assert!(
            file.contains("```confluence"),
            "the macro is kept raw: {file}"
        );
        assert!(
            !file.contains("<!--c"),
            "no mark inside the raw block: {file}"
        );
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);

        for _ in 0..2 {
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
            assert_eq!(h.read("Raw.md").unwrap(), file, "a reset converges");
            assert_eq!(
                h.status("1001").unwrap(),
                PageState::Unchanged,
                "a reset leaves the page clean"
            );
        }
    }
);

both_flavors!(
    the_base_and_the_file_agree_with_marks_present,
    |mut h: Harness| async move {
        let storage = "<ol><li><ac:inline-comment-marker ac:ref=\"marker-1\">first week checklist</ac:inline-comment-marker>: <strong>not set</strong></li></ol><p>See <ac:inline-comment-marker ac:ref=\"marker-1\">(</ac:inline-comment-marker><code><ac:inline-comment-marker ac:ref=\"marker-1\">init time</ac:inline-comment-marker></code>) here.</p>";
        h.mock.seed_page("1001", "Split", None, storage);
        h.mock
            .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
        h.pull().await.unwrap();
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);

        let record = h.ws.state().get_page("1001").unwrap().unwrap();
        let on_disk = confed_core::frontmatter::parse(
            &h.read(&record.local_path).unwrap(),
            &record.local_path,
        )
        .unwrap();
        let options = confed_core::sync::page_convert_options(&h.ws, &record.local_path).unwrap();
        let rendered =
            confed_core::sync::comparable_markdown(&record.storage_body, &options).unwrap();
        assert_eq!(
            rendered.trim_end(),
            on_disk.body.trim_end(),
            "stripped base and file must agree, or diff reports a phantom change"
        );
        assert_eq!(
            h.read(&record.local_path).unwrap().matches("<!--c").count(),
            2,
            "one mark per block"
        );
    }
);

both_flavors!(
    mark_lines_count_from_the_top_of_the_file,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>First.</p><p>Second.</p>");
        h.pull().await.unwrap();
        let file = h
            .read("Doc.md")
            .unwrap()
            .replace("Second.", "Sec<!--c new-->ond<!--/c new-->.");
        let line = file.lines().position(|l| l.contains("<!--c new")).unwrap() + 1;
        h.write("Doc.md", &file).unwrap();
        let opts = PushOptions {
            with_comments: true,
            ..Default::default()
        };
        let err = h
            .engine
            .push(&mut h.ws, &opts)
            .await
            .expect_err("an empty draft is refused");
        assert!(
            err.to_string().contains(&format!("line {line}:")),
            "line {line}: {err}"
        );
    }
);

both_flavors!(
    a_comment_across_formatting_survives_a_pull_without_comments,
    |mut h: Harness| async move {
        h.mock.seed_page(
        "1001",
        "Notes",
        None,
        "<p>This has <ac:inline-comment-marker ac:ref=\"m-9\">bold </ac:inline-comment-marker>\
         <strong><ac:inline-comment-marker ac:ref=\"m-9\">words inside</ac:inline-comment-marker></strong>\
         <ac:inline-comment-marker ac:ref=\"m-9\"> and more</ac:inline-comment-marker> text.</p>",
    );
        let id = h
            .mock
            .seed_comment("1001", "<p>Why bold?</p>", CommentKind::Inline);
        h.mock
            .set_comment_anchor(&id, "bold words inside and more", "m-9");
        h.pull().await.unwrap();
        assert!(
            h.read("Notes.md").unwrap().contains(&format!("<!--c {id}")),
            "{}",
            h.read("Notes.md").unwrap()
        );

        let without = PullOptions {
            with_attachments: true,
            ..Default::default()
        };
        h.engine.pull(&mut h.ws, &without).await.expect("pull");
        h.pull().await.unwrap();
        let file = h.read("Notes.md").unwrap();
        assert!(
            file.contains(&format!("<!--c {id}")),
            "placed again: {file}"
        );
    }
);

#[tokio::test]
async fn a_malformed_draft_is_refused_with_its_line() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Teams", None, "<p>One.</p><p>Two.</p>");
    h.pull().await.unwrap();
    h.write(
        "Teams.md",
        &h.read("Teams.md")
            .unwrap()
            .replace("Two.", "<!--c new-->Two.<!--/c new-->"),
    )
    .unwrap();

    let err = h
        .engine
        .push(
            &mut h.ws,
            &PushOptions {
                with_comments: true,
                ..Default::default()
            },
        )
        .await
        .expect_err("an empty draft body");
    assert_eq!(
        err.exit_code(),
        confed_core::error::ExitCode::State,
        "{err}"
    );
    assert!(err.to_string().contains("no comment text"), "{err}");

    h.write(
        "Teams.md",
        &h.read("Teams.md")
            .unwrap()
            .replace("<!--c new-->Two.<!--/c new-->", "<!--c new Why?-->Two."),
    )
    .unwrap();
    let err = h
        .engine
        .push(
            &mut h.ws,
            &PushOptions {
                with_comments: true,
                ..Default::default()
            },
        )
        .await
        .expect_err("an unterminated draft");
    assert!(err.to_string().contains("never closed"), "{err}");
    assert!(
        h.mock.page_body("1001").unwrap().contains("<p>Two.</p>"),
        "nothing was uploaded"
    );
}
