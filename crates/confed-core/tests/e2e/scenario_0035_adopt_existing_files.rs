use crate::workspace_harness::{both_flavors, Harness};
use confed_api::Flavor;
use confed_core::sync::{PullOptions, PushOptions};
use confed_core::worktree::{self, PageState};

#[tokio::test]
async fn pull_adopts_files_after_the_state_database_is_rebuilt() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Notes", None, "<p>Server text.</p>");
    h.mock
        .seed_page("1002", "Other", None, "<p>Other text.</p>");
    h.mock
        .seed_page("1003", "Moved on", None, "<p>Old text.</p>");
    h.pull().await.unwrap();
    h.mock.remote_edit("1003", "<p>New text.</p>");

    h.edit_body("Notes.md", "\nUnpushed local work.\n").unwrap();
    for id in ["1001", "1002", "1003"] {
        h.ws.state().delete_page(id).unwrap();
    }
    assert_eq!(h.status("1001").unwrap(), PageState::Untracked);

    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.adopted.len(), 3, "{outcome:?}");
    assert!(
        h.read("Notes.md").unwrap().contains("Unpushed local work."),
        "the edit is kept"
    );
    assert_eq!(h.status("1001").unwrap(), PageState::Modified);
    assert_eq!(h.status("1002").unwrap(), PageState::Unchanged);
    assert!(
        h.read("Moved on.md").unwrap().contains("New text."),
        "{}",
        h.read("Moved on.md").unwrap()
    );
    assert_eq!(h.status("1003").unwrap(), PageState::Unchanged);

    assert_eq!(h.push().await.unwrap().pushed.len(), 1);
}

#[tokio::test]
async fn pull_refuses_to_overwrite_a_page_it_cannot_adopt() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Notes", None, "<p>Server text.</p>");
    h.pull().await.unwrap();
    h.edit_body("Notes.md", "\nUnpushed local work.\n").unwrap();
    h.ws.state().delete_page("1001").unwrap();
    h.write(
        "Notes.md",
        &h.read("Notes.md")
            .unwrap()
            .replace("version: 1", "version: 42"),
    )
    .unwrap();

    let err = h
        .engine
        .pull(&mut h.ws, &PullOptions::everything())
        .await
        .expect_err("pull must stop rather than overwrite work it cannot compare");
    assert_eq!(err.exit_code(), confed_core::ExitCode::State);
    assert!(h.read("Notes.md").unwrap().contains("Unpushed local work."));

    h.engine
        .pull(
            &mut h.ws,
            &PullOptions {
                force: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("forced pull");
    assert!(!h.read("Notes.md").unwrap().contains("Unpushed local work."));
    assert!(h.read("Notes.md").unwrap().contains("Server text."));
}

#[tokio::test]
async fn a_new_remote_page_has_its_future_path_in_status() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Parent", None, "<p>p</p>");
    h.pull().await.unwrap();
    h.mock
        .seed_page("1002", "CH-200.7", Some("1001"), "<p>new</p>");
    h.fetch().await.unwrap();

    let status = worktree::scan(&h.ws).unwrap();
    let page = status.find("1002").expect("listed");
    assert_eq!(page.state, PageState::RemoteNew);
    assert_eq!(page.path, "Parent/CH-200.7.md");
}

both_flavors!(
    a_rebuilt_state_lists_each_page_once,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.pull().await.unwrap();
        h.ws.state().delete_page("1001").unwrap();
        h.fetch().await.unwrap();
        let scan = confed_core::worktree::scan(&h.ws).unwrap();
        let listed: Vec<_> = scan
            .pages
            .iter()
            .filter(|p| p.page_id.as_deref() == Some("1001"))
            .map(|p| (p.path.clone(), p.state))
            .collect();
        assert_eq!(
            listed,
            [("Doc.md".to_string(), PageState::Untracked)],
            "{listed:?}"
        );
    }
);

both_flavors!(
    a_hand_edited_page_id_is_tampering_not_a_deletion,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.pull().await.unwrap();
        h.write(
            "Doc.md",
            &h.read("Doc.md")
                .unwrap()
                .replace("page_id: '1001'", "page_id: '9999'"),
        )
        .unwrap();
        let scan = confed_core::worktree::scan(&h.ws).unwrap();
        let page = scan.pages.iter().find(|p| p.path == "Doc.md").unwrap();
        assert_ne!(page.state, PageState::LocalDeleted, "{page:?}");
        assert!(
            page.tampering.iter().any(|t| t.field == "page_id"),
            "{page:?}"
        );

        let opts = PushOptions {
            allow_delete: true,
            ..Default::default()
        };
        let outcome = h.engine.push(&mut h.ws, &opts).await.expect("push");
        assert!(outcome.deleted.is_empty(), "{outcome:?}");
        assert!(h.mock.page_exists("1001"));
        assert!(
            outcome.skipped.iter().any(|s| s.reason.contains("page_id")),
            "{outcome:?}"
        );
    }
);

both_flavors!(
    an_interrupted_fetch_resumes_where_it_stopped,
    |mut h: Harness| async move {
        for i in 0..5 {
            h.mock.seed_page(
                &format!("100{i}"),
                &format!("Page {i}"),
                None,
                "<p>Body.</p>",
            );
        }
        h.ws.state().enqueue_fetch("1000", &["body"]).unwrap();
        h.ws.state().enqueue_fetch("1001", &["body"]).unwrap();
        h.ws.state().mark_fetch_done("1000").unwrap();

        let outcome = h.fetch().await.unwrap();
        assert!(
            outcome.resumed,
            "an outstanding queue means this run is a resume"
        );
        assert_eq!(outcome.failed.len(), 0);
        assert_eq!(
            h.ws.state().pending_fetches().unwrap().len(),
            0,
            "the queue drains"
        );
    }
);

#[tokio::test]
async fn a_page_is_not_written_before_its_body_arrives() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Ready", None, "<p>Here.</p>");
    h.mock.seed_page("1002", "Late", None, "<p>Eventually.</p>");
    h.mock.break_page_fetch("1002", true);

    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.created.len(), 1, "{outcome:?}");
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert!(!h.path("Late.md").exists(), "no empty stand-in is written");

    let opts = PullOptions {
        no_fetch: true,
        ..PullOptions::everything()
    };
    let offline = h.engine.pull(&mut h.ws, &opts).await.expect("pull");
    assert!(
        offline.warnings[0].contains("has not been fetched yet"),
        "{offline:?}"
    );
    assert!(!h.path("Late.md").exists());

    h.mock.break_page_fetch("1002", false);
    let outcome = h.pull().await.unwrap();
    assert_eq!(outcome.created.len(), 1, "{outcome:?}");
    assert!(h.read("Late.md").unwrap().contains("Eventually."));
}

#[tokio::test]
async fn pull_re_renders_pages_left_by_an_older_converter() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_user("key-1", "alice.ng", "Alice Ng");
    h.mock.seed_page("1001", "Notes", None, "<p>Body.</p>");
    h.pull().await.unwrap();

    h.write(
        "Notes.md",
        &h.read("Notes.md")
            .unwrap()
            .replace("Body.", "STALE RENDERING"),
    )
    .unwrap();
    let mut record = h.ws.state().get_page("1001").unwrap().unwrap();
    record.render_key = "rendered-by-an-older-confed".into();
    record.markdown_hash =
        confed_core::frontmatter::parse(&h.read("Notes.md").unwrap(), "Notes.md")
            .unwrap()
            .content_hash();
    h.ws.state().upsert_page(&record).unwrap();
    assert_eq!(
        h.status("1001").unwrap(),
        PageState::Unchanged,
        "neither side has changed"
    );

    let outcome = h.pull().await.unwrap();
    assert_eq!(
        outcome.updated.len(),
        1,
        "the page is re-rendered: {outcome:?}"
    );
    assert!(
        h.read("Notes.md").unwrap().contains("Body."),
        "it now matches the current rules"
    );
    assert_ne!(
        h.ws.state().get_page("1001").unwrap().unwrap().render_key,
        "rendered-by-an-older-confed",
        "the fingerprint is refreshed, so it does not re-render forever"
    );

    assert!(
        h.pull().await.unwrap().is_empty(),
        "a page at the current version is left alone"
    );
}

#[tokio::test]
async fn a_stale_rendering_is_not_re_rendered_over_local_edits() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Notes", None, "<p>Body.</p>");
    h.pull().await.unwrap();

    h.edit_body("Notes.md", "\nWork I have not pushed.\n")
        .unwrap();
    let mut record = h.ws.state().get_page("1001").unwrap().unwrap();
    record.render_key = "rendered-by-an-older-confed".into();
    h.ws.state().upsert_page(&record).unwrap();
    assert_eq!(h.status("1001").unwrap(), PageState::Modified);

    h.pull().await.unwrap();
    assert!(
        h.read("Notes.md")
            .unwrap()
            .contains("Work I have not pushed."),
        "a modified page keeps its edits, stale rendering or not"
    );
}

#[tokio::test]
async fn the_base_re_renders_to_exactly_what_is_on_disk() {
    for flavor in [Flavor::Cloud, Flavor::DataCenter] {
        let mut h = Harness::new(flavor).unwrap();
        h.mock.seed_user("key-1", "alice.ng", "Alice Ng");
        h.mock
            .seed_page("1001", "Target", None, "<p>The target page.</p>");
        h.mock.seed_page(
            "1002",
            "Source",
            None,
            "<p>Ask <ac:link><ri:user ri:userkey=\"key-1\"/></ac:link> about \
             <ac:link><ri:page ri:content-title=\"Target\"/></ac:link>.</p>",
        );
        h.pull().await.unwrap();

        for page_id in ["1001", "1002"] {
            let record = h.ws.state().get_page(page_id).unwrap().unwrap();
            let on_disk = confed_core::frontmatter::parse(
                &h.read(&record.local_path).unwrap(),
                &record.local_path,
            )
            .unwrap();

            let options =
                confed_core::sync::page_convert_options(&h.ws, &record.local_path).unwrap();
            let rendered = confed_converter::storage_to_markdown(&record.storage_body, &options)
                .unwrap()
                .markdown;

            assert_eq!(
                rendered.trim_end(),
                on_disk.body.trim_end(),
                "{flavor}: re-rendering {} differs from the file confed wrote, \
                 which would show as a phantom diff",
                record.local_path
            );
        }

        let source = h
            .read(&h.ws.state().get_page("1002").unwrap().unwrap().local_path)
            .unwrap();
        assert!(
            source.contains("[@Alice Ng]"),
            "{flavor}: the mention resolved: {source}"
        );
        assert!(
            !source.contains("```confluence"),
            "{flavor}: nothing fell back to raw markup"
        );
    }
}
