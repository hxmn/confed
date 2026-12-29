use crate::workspace_harness::{both_flavors, push_attachments, Harness};
use confed_core::sync::PushOptions;
use confed_core::worktree::PageState;

both_flavors!(
    a_local_edit_pushes_and_advances_the_version,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Runbook", None, "<p>Original text.</p>");
        h.pull().await.unwrap();
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);

        h.edit_body("Runbook.md", "\nA new paragraph.\n").unwrap();
        assert_eq!(h.status("1001").unwrap(), PageState::Modified);

        let outcome = h.push().await.unwrap();
        assert_eq!(outcome.pushed.len(), 1);
        assert_eq!(outcome.pushed[0].to_version, Some(2));

        let body = h.mock.page_body("1001").expect("page still exists");
        assert!(
            body.contains("A new paragraph"),
            "the edit reached the server: {body}"
        );
        assert!(
            body.contains("Original text"),
            "untouched content survives: {body}"
        );

        assert!(h.read("Runbook.md").unwrap().contains("version: 2"));
        assert_eq!(
            h.status("1001").unwrap(),
            PageState::Unchanged,
            "push leaves the page clean"
        );
    }
);

both_flavors!(
    untouched_blocks_are_byte_identical_after_a_push,
    |mut h: Harness| async move {
        let macro_block = "<ac:structured-macro ac:name=\"jira\" ac:macro-id=\"abc-123\">\
                       <ac:parameter ac:name=\"key\">PROJ-142</ac:parameter>\
                       </ac:structured-macro>";
        let original = format!("<p>Intro paragraph.</p>{macro_block}<p>Closing paragraph.</p>");
        h.mock.seed_page("1001", "Page", None, &original);
        h.pull().await.unwrap();

        let file = h.read("Page.md").unwrap();
        assert!(
            file.contains("```confluence"),
            "unknown macros are preserved in a fence"
        );

        let edited = file.replace("Intro paragraph.", "Intro paragraph, revised.");
        assert_ne!(edited, file, "the test edit must actually apply");
        h.write("Page.md", &edited).unwrap();
        h.push().await.unwrap();

        let body = h.mock.page_body("1001").unwrap();
        assert!(
            body.contains(macro_block),
            "the untouched macro is re-emitted byte for byte: {body}"
        );
        assert!(body.contains("Intro paragraph, revised."));
        assert!(
            body.contains("<p>Closing paragraph.</p>"),
            "the untouched paragraph is unchanged"
        );
    }
);

both_flavors!(
    crlf_line_endings_are_not_a_change,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>First.</p><p>Second.</p>");
        h.pull().await.unwrap();
        let before = h.mock.page_body("1001").unwrap();
        h.write("Doc.md", &h.read("Doc.md").unwrap().replace('\n', "\r\n"))
            .unwrap();

        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
        let push = h.push().await.unwrap();
        assert!(push.pushed.is_empty(), "{push:?}");
        assert_eq!(h.mock.page_body("1001").unwrap(), before);

        h.write(
            "Doc.md",
            &h.read("Doc.md")
                .unwrap()
                .replace("Second.", "Second, edited."),
        )
        .unwrap();
        assert_eq!(h.push().await.unwrap().pushed.len(), 1);
        let body = h.mock.page_body("1001").unwrap();
        assert!(!body.contains('\r'), "{body:?}");
        assert!(body.contains("<p>First.</p>"), "{body}");
    }
);

both_flavors!(table_padding_is_not_a_change, |mut h: Harness| async move {
    let table = "<table><tbody><tr><th>Name</th><th>Note</th></tr>\
                 <tr><td>A</td><td>short</td></tr></tbody></table>";
    h.mock.seed_page(
        "1001",
        "Doc",
        None,
        &format!("<p>First.</p>{table}<p>Last.</p>"),
    );
    h.pull().await.unwrap();
    let file = h.read("Doc.md").unwrap();
    let row = file
        .lines()
        .find(|l| l.contains("short"))
        .expect("a table row")
        .to_string();

    let repadded = row.replace(" | ", "     |     ");
    h.write("Doc.md", &file.replace(&row, &repadded)).unwrap();
    assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
    assert!(h.push().await.unwrap().pushed.is_empty());

    let before = h.mock.page_body("1001").unwrap();
    h.write(
        "Doc.md",
        &h.read("Doc.md").unwrap().replace("Last.", "Last, edited."),
    )
    .unwrap();
    assert_eq!(h.push().await.unwrap().pushed.len(), 1);
    let after = h.mock.page_body("1001").unwrap();
    let table_of =
        |body: &str| body[body.find("<table").unwrap()..body.find("</table>").unwrap()].to_string();
    assert_eq!(table_of(&after), table_of(&before), "{after}");
    assert!(after.contains("Last, edited."));
});

both_flavors!(
    a_stale_block_map_still_patches_only_the_edited_block,
    |mut h: Harness| async move {
        let body = "<p>First <span style=\"color: red\">styled</span> paragraph.</p><p>Second.</p><p>Third.</p>";
        h.mock.seed_page("1001", "Doc", None, body);
        h.pull().await.unwrap();
        let mut record = h.ws.state().get_page("1001").unwrap().unwrap();
        let mut map: confed_converter::BlockMap =
            serde_json::from_str(record.block_map.as_deref().unwrap()).unwrap();
        for block in &mut map.blocks {
            block.hash = "stale".into();
        }
        record.block_map = Some(serde_json::to_string(&map).unwrap());
        h.ws.state().upsert_page(&record).unwrap();

        h.write(
            "Doc.md",
            &h.read("Doc.md")
                .unwrap()
                .replace("Third.", "Third, edited."),
        )
        .unwrap();
        let push = h.push().await.unwrap();
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        let after = h.mock.page_body("1001").unwrap();
        assert!(
            after.starts_with(
                r#"<p>First <span style="color: red">styled</span> paragraph.</p><p>Second.</p>"#
            ),
            "{after}"
        );
        assert!(after.contains("Third, edited."));
        assert!(
            push.warnings.is_empty(),
            "patched, so nothing to warn about: {:?}",
            push.warnings
        );
    }
);

both_flavors!(
    a_title_change_renames_the_page,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Old Title", None, "<p>Body.</p>");
        h.pull().await.unwrap();

        let file = h
            .read("Old Title.md")
            .unwrap()
            .replace("title: Old Title", "title: New Title");
        h.write("Old Title.md", &file).unwrap();

        let outcome = h.push().await.unwrap();
        assert_eq!(outcome.pushed.len(), 1);
        assert!(outcome.pushed[0].ops.iter().any(|o| o == "title"));
        assert_eq!(h.mock.page_title("1001").as_deref(), Some("New Title"));
    }
);

both_flavors!(dry_run_uploads_nothing, |mut h: Harness| async move {
    h.mock.seed_page("1001", "Doc", None, "<p>Text.</p>");
    h.pull().await.unwrap();
    h.edit_body("Doc.md", "\nAn edit that should stay local.\n")
        .unwrap();

    let before = h.mock.page_body("1001").unwrap();
    let outcome = h
        .engine
        .push(
            &mut h.ws,
            &PushOptions {
                dry_run: true,
                ..Default::default()
            },
        )
        .await
        .expect("push");

    assert!(outcome.dry_run);
    assert_eq!(
        outcome.pushed.len(),
        1,
        "the plan still reports what would happen"
    );
    assert_eq!(h.mock.page_body("1001").unwrap(), before);
    assert!(
        !h.mock
            .mutating_calls()
            .iter()
            .any(|c| c.starts_with("update_page")),
        "a dry run must make no mutating calls: {:?}",
        h.mock.mutating_calls()
    );
    assert_eq!(
        h.status("1001").unwrap(),
        PageState::Modified,
        "the page is still pending"
    );
});

both_flavors!(a_push_reports_each_page_once, |mut h: Harness| async move {
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await.unwrap();
    h.write(
        "Diagrams.md",
        &h.read("Diagrams.md").unwrap().replace("See", "Look at"),
    )
    .unwrap();
    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/diagram.png"), b"png").unwrap();
    h.write("New.md", "---\ntitle: New\n---\n\nNew.\n").unwrap();

    let push = h.engine.push(&mut h.ws, &push_attachments()).await.unwrap();
    assert_eq!(push.pages.len(), 2, "{:?}", push.pages);
    let diagrams = push.pages.iter().find(|p| p.path == "Diagrams.md").unwrap();
    assert_eq!(diagrams.page_id, "1001");
    assert_eq!(diagrams.ops, ["body"]);
    assert_eq!(diagrams.attachments.uploaded, ["diagram.png"]);
    let new = push.pages.iter().find(|p| p.path == "New.md").unwrap();
    assert_eq!(new.ops, ["create"]);
});

both_flavors!(
    one_refused_update_leaves_the_rest_of_the_push_done,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "A", None, "<p>A.</p>");
        h.mock.seed_page("1002", "B", None, "<p>B.</p>");
        h.pull().await.unwrap();
        h.write("A.md", &h.read("A.md").unwrap().replace("A.", "A, edited."))
            .unwrap();
        h.write("B.md", &h.read("B.md").unwrap().replace("B.", "B, edited."))
            .unwrap();
        h.mock.break_update("1001", true);

        let push = h.push().await.unwrap();
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        assert_eq!(push.failed.len(), 1, "{push:?}");
        assert_eq!(push.failed[0].page_id, "1001");
        assert_eq!(
            h.status("1001").unwrap(),
            PageState::Modified,
            "the refused edit is still owed"
        );
        assert_eq!(h.status("1002").unwrap(), PageState::Unchanged);

        h.mock.break_update("1001", false);
        assert_eq!(
            h.push().await.unwrap().pushed.len(),
            1,
            "the next push sends it"
        );
    }
);

both_flavors!(
    a_macro_the_server_reorders_is_not_sent_again,
    |mut h: Harness| async move {
        h.mock.seed_page(
        "1001",
        "Doc",
        None,
        "<ac:structured-macro ac:name=\"jira\" ac:macro-id=\"m-1\"><ac:parameter ac:name=\"key\">ENG-1</ac:parameter><ac:parameter ac:name=\"server\">System</ac:parameter></ac:structured-macro><p>Text.</p>",
    );
        h.pull().await.unwrap();
        h.mock.reorder_macro_parameters(true);
        h.write(
            "Doc.md",
            &h.read("Doc.md").unwrap().replace("Text.", "Edited text."),
        )
        .unwrap();
        h.push().await.unwrap();
        assert!(h
            .mock
            .page_body("1001")
            .unwrap()
            .contains("\"server\">System</ac:parameter><ac:parameter ac:name=\"key\""));
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
        let calls = h.mock.calls().len();
        h.push().await.unwrap();
        assert_eq!(
            h.mock.calls().len(),
            calls,
            "nothing to send: {:?}",
            h.mock.calls()
        );

        h.mock.reorder_macro_parameters(false);
        let before = h.mock.page_body("1001").unwrap();
        let macro_end = before.find("<p>").unwrap();
        h.write(
            "Doc.md",
            &h.read("Doc.md")
                .unwrap()
                .replace("Edited text.", "Edited again."),
        )
        .unwrap();
        h.push().await.unwrap();
        let after = h.mock.page_body("1001").unwrap();
        assert_eq!(
            &after[..macro_end],
            &before[..macro_end],
            "the macro is copied, not rewritten"
        );
    }
);

both_flavors!(
    an_edit_after_a_blank_line_leaves_the_page_clean,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Empty", None, "");
        h.pull().await.unwrap();
        h.edit_body("Empty.md", "\nFirst words on an empty page.\n")
            .unwrap();
        let pushed = h.push().await.unwrap();
        assert_eq!(pushed.pushed.len(), 1, "{pushed:?}");
        assert_eq!(
            h.status("1001").unwrap(),
            PageState::Unchanged,
            "{}",
            h.read("Empty.md").unwrap()
        );
    }
);
