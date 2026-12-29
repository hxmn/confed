//! End-to-end sync scenarios against the stateful mock server.
//!
//! Each scenario runs against both Confluence flavors, because the whole point
//! of the client abstraction is that the sync engine cannot tell them apart.

use confed_api::{Flavor, MockClient, SpaceId};
use confed_core::state::SyncState;
use confed_core::sync::{PullOptions, PushOptions, SyncEngine};
use confed_core::workspace::Workspace;
use confed_core::worktree::{self, PageState};
use std::sync::Arc;

struct Harness {
    _dir: tempfile::TempDir,
    ws: Workspace,
    mock: Arc<MockClient>,
    engine: SyncEngine,
}

impl Harness {
    fn new(flavor: Flavor) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let ws = Workspace::create(dir.path()).expect("workspace");
        ws.state().set_meta("space_key", "DOCS").unwrap();
        ws.state()
            .set_meta("base_url", "https://mock.test")
            .unwrap();
        ws.state().set_meta("flavor", flavor.as_str()).unwrap();

        let mock = Arc::new(MockClient::new(flavor));
        let engine = SyncEngine::new(
            mock.clone() as Arc<dyn confed_api::ConfluenceClient>,
            SpaceId {
                key: "DOCS".into(),
                numeric: Some("1001".into()),
            },
            2,
        );
        Self {
            _dir: dir,
            ws,
            mock,
            engine,
        }
    }

    fn path(&self, relative: &str) -> std::path::PathBuf {
        self.ws.root().join(relative)
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.path(relative))
            .unwrap_or_else(|e| panic!("reading {relative}: {e}"))
    }

    fn write(&self, relative: &str, content: &str) {
        std::fs::write(self.path(relative), content).expect("writing file");
    }

    /// Edit a page's body while leaving its frontmatter alone.
    fn edit_body(&self, relative: &str, addition: &str) {
        let mut content = self.read(relative);
        if !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(addition);
        self.write(relative, &content);
    }

    fn comment_drafts(&self, page_id: &str) -> usize {
        worktree::scan(&self.ws)
            .expect("scan")
            .find(page_id)
            .expect("status")
            .comment_drafts
    }

    fn status(&self, page_id: &str) -> PageState {
        worktree::scan(&self.ws)
            .expect("scan")
            .find(page_id)
            .unwrap_or_else(|| panic!("no status for page {page_id}"))
            .state
    }

    async fn pull(&mut self) -> confed_core::sync::PullOutcome {
        self.engine
            .pull(&mut self.ws, &PullOptions::everything())
            .await
            .expect("pull")
    }

    async fn push(&mut self) -> confed_core::sync::PushOutcome {
        self.engine
            .push(
                &mut self.ws,
                &PushOptions {
                    with_comments: true,
                    ..Default::default()
                },
            )
            .await
            .expect("push")
    }
}

/// Run a scenario against Cloud and Data Center.
macro_rules! both_flavors {
    ($name:ident, $body:expr) => {
        #[tokio::test]
        async fn $name() {
            for flavor in [Flavor::Cloud, Flavor::DataCenter] {
                let test: fn(Harness) -> _ = $body;
                test(Harness::new(flavor)).await;
            }
        }
    };
}

both_flavors!(
    pull_materializes_the_hierarchy,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Team Handbook", None, "<p>Welcome to the team.</p>");
        h.mock.seed_page(
            "1002",
            "Onboarding",
            Some("1001"),
            "<p>First week checklist.</p>",
        );
        h.mock
            .seed_page("1003", "Week One", Some("1002"), "<p>Day by day.</p>");

        let outcome = h.pull().await;
        assert_eq!(outcome.created.len(), 3, "every page becomes a file");

        // Children live in a directory named after their parent.
        assert!(h.path("Team Handbook.md").exists());
        assert!(h.path("Team Handbook/Onboarding.md").exists());
        assert!(h.path("Team Handbook/Onboarding/Week One.md").exists());

        let file = h.read("Team Handbook/Onboarding.md");
        assert!(file.contains("title: Onboarding"));
        assert!(file.contains("page_id: '1002'") || file.contains("page_id: \"1002\""));
        assert!(file.contains("First week checklist"));

        // A second pull with no server changes is a no-op.
        let again = h.pull().await;
        assert!(
            again.is_empty(),
            "re-pulling should change nothing: {again:?}"
        );
        assert_eq!(h.status("1002"), PageState::Unchanged);
    }
);

both_flavors!(
    a_local_edit_pushes_and_advances_the_version,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Runbook", None, "<p>Original text.</p>");
        h.pull().await;
        assert_eq!(h.status("1001"), PageState::Unchanged);

        h.edit_body("Runbook.md", "\nA new paragraph.\n");
        assert_eq!(h.status("1001"), PageState::Modified);

        let outcome = h.push().await;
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

        // The file's managed frontmatter now records the new base version.
        assert!(h.read("Runbook.md").contains("version: 2"));
        assert_eq!(
            h.status("1001"),
            PageState::Unchanged,
            "push leaves the page clean"
        );
    }
);

both_flavors!(
    untouched_blocks_are_byte_identical_after_a_push,
    |mut h: Harness| async move {
        // The macro is something confed cannot model, so it must survive verbatim.
        let macro_block = "<ac:structured-macro ac:name=\"jira\" ac:macro-id=\"abc-123\">\
                       <ac:parameter ac:name=\"key\">PROJ-142</ac:parameter>\
                       </ac:structured-macro>";
        let original = format!("<p>Intro paragraph.</p>{macro_block}<p>Closing paragraph.</p>");
        h.mock.seed_page("1001", "Page", None, &original);
        h.pull().await;

        let file = h.read("Page.md");
        assert!(
            file.contains("```confluence"),
            "unknown macros are preserved in a fence"
        );

        // Edit only the first paragraph.
        let edited = file.replace("Intro paragraph.", "Intro paragraph, revised.");
        assert_ne!(edited, file, "the test edit must actually apply");
        h.write("Page.md", &edited);
        h.push().await;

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
    a_remote_edit_leaves_the_page_behind_until_pulled,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Notes", None, "<p>One.</p>");
        h.pull().await;

        h.mock
            .remote_edit("1001", "<p>One.</p><p>Two, added on the server.</p>");
        h.engine
            .fetch(&mut h.ws, &Default::default())
            .await
            .expect("fetch");
        assert_eq!(h.status("1001"), PageState::Behind);

        let outcome = h.pull().await;
        assert!(h.read("Notes.md").contains("Two, added on the server"));
        assert_eq!(h.status("1001"), PageState::Unchanged);
        // The outcome says where the page came from, not only where it went.
        let change = &outcome.updated[0];
        assert_eq!(
            (change.from_version, change.to_version),
            (Some(1), Some(2)),
            "{change:?}"
        );
    }
);

both_flavors!(
    edits_on_both_sides_merge_when_they_do_not_overlap,
    |mut h: Harness| async move {
        h.mock.seed_page(
            "1001",
            "Doc",
            None,
            "<p>First.</p><p>Second.</p><p>Third.</p>",
        );
        h.pull().await;

        // We change the last paragraph; the server changes the first.
        let file = h.read("Doc.md").replace("Third.", "Third, edited locally.");
        h.write("Doc.md", &file);
        h.mock.remote_edit(
            "1001",
            "<p>First, edited on the server.</p><p>Second.</p><p>Third.</p>",
        );

        h.engine
            .fetch(&mut h.ws, &Default::default())
            .await
            .expect("fetch");
        assert_eq!(h.status("1001"), PageState::Diverged);

        let outcome = h.pull().await;
        assert_eq!(
            outcome.merged.len(),
            1,
            "a non-overlapping divergence merges cleanly"
        );
        assert!(outcome.conflicted.is_empty());

        let merged = h.read("Doc.md");
        assert!(
            merged.contains("Third, edited locally."),
            "our edit survives"
        );
        assert!(
            merged.contains("First, edited on the server."),
            "their edit is taken"
        );
        assert!(!merged.contains("<<<<<<<"), "no conflict markers: {merged}");

        // The local half of the merge is still a local edit: it must be pushed,
        // not recorded as the base and left on disk.
        assert_eq!(h.status("1001"), PageState::Modified);
        assert_eq!(h.push().await.pushed.len(), 1, "the merge is pushed");
        let body = h.mock.page_body("1001").expect("page");
        assert!(body.contains("Third, edited locally."), "{body}");
        assert!(body.contains("First, edited on the server."), "{body}");

        // A later remote change must not overwrite it.
        h.mock
            .remote_edit("1001", &body.replace("Second.", "Second, again."));
        h.pull().await;
        let file = h.read("Doc.md");
        assert!(file.contains("Third, edited locally."), "{file}");
        assert!(file.contains("Second, again."), "{file}");
    }
);

both_flavors!(
    markers_in_a_clean_page_are_not_pushed,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>Shared sentence.</p>");
        h.pull().await;
        let before = h.mock.page_body("1001").unwrap();

        // Recorded clean, but a hand edit left a whole conflict hunk in the body.
        let file = h.read("Doc.md").replace(
        "Shared sentence.",
        "<<<<<<< local\nOurs.\n||||||| base\nShared sentence.\n=======\nTheirs.\n>>>>>>> remote (v2)",
    );
        h.write("Doc.md", &file);
        assert_eq!(h.status("1001"), PageState::Modified);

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
            .expect("dry run");
        assert!(dry.pushed.is_empty());
        assert_eq!(dry.skipped.len(), 1);
        assert!(
            dry.skipped[0].reason.contains("conflict"),
            "{}",
            dry.skipped[0].reason
        );

        let push = h.push().await;
        assert!(push.pushed.is_empty(), "markers are never uploaded");
        assert_eq!(push.skipped.len(), 1);
        assert!(push.skipped[0].reason.contains("conflict"));
        assert_eq!(
            h.mock.page_body("1001").unwrap(),
            before,
            "nothing was sent"
        );
    }
);

both_flavors!(
    an_orphan_and_a_top_level_page_with_one_slug_get_two_files,
    |mut h: Harness| async move {
        h.mock.seed_page("1002", "Notes?", None, "<p>One.</p>");
        h.mock.seed_page(
            "1003",
            "Notes:",
            Some("9999"),
            "<p>Two, its parent is not listed.</p>",
        );
        h.pull().await;
        assert_eq!(h.status("1002"), PageState::Unchanged);
        assert_eq!(h.status("1003"), PageState::Unchanged);
    }
);

both_flavors!(
    a_page_deleted_on_the_server_keeps_files_confed_did_not_write,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Doc.</p>");
        h.mock
            .attach_directly("1001", "known.txt", b"from the server");
        h.pull().await;
        assert!(h.path(".Doc/known.txt").exists());
        std::fs::write(h.path(".Doc/new.png"), b"dropped in, never pushed").unwrap();

        h.mock.delete_page_directly("1001");
        let outcome = h.pull().await;
        assert_eq!(outcome.deleted.len(), 1);
        assert!(!h.path("Doc.md").exists());
        assert!(!h.path(".Doc/known.txt").exists(), "confed's own copy goes");
        assert_eq!(
            std::fs::read(h.path(".Doc/new.png")).unwrap(),
            b"dropped in, never pushed"
        );
        assert!(
            outcome.warnings.iter().any(|w| w.contains(".Doc/new.png")),
            "{:?}",
            outcome.warnings
        );
    }
);

both_flavors!(
    a_page_moved_on_the_server_moves_locally,
    |mut h: Harness| async move {
        use confed_api::{ConfluenceClient, PageId, Position};
        h.mock.seed_page("1001", "A", None, "<p>A.</p>");
        h.mock.seed_page("1002", "B", None, "<p>B.</p>");
        h.mock
            .seed_page("1003", "Child", Some("1001"), "<p>Child.</p>");
        h.pull().await;
        assert!(h.path("A/Child.md").exists());
        h.mock
            .move_page(&PageId::new("1003"), &PageId::new("1002"), Position::Append)
            .await
            .unwrap();

        let pull = h.pull().await;
        assert!(!h.path("A/Child.md").exists(), "{pull:?}");
        let file = h.read("B/Child.md");
        assert!(file.contains("parent_id: '1002'"), "{file}");
        assert_eq!(h.status("1003"), PageState::Unchanged);

        // A later edit pushes the body only, and leaves the page where the server put it.
        h.write("B/Child.md", &file.replace("Child.", "Child, edited."));
        let push = h.push().await;
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        assert!(
            !push.pushed[0].ops.iter().any(|o| o == "parent"),
            "{push:?}"
        );
        assert_eq!(h.mock.page_parent("1003").as_deref(), Some("1002"));
    }
);

// The same move, of a page with local edits: Cloud moves a page without a
// new version, so the page is only `modified` — but where it sits is remote
// work. The file follows it with the edit kept, and the push that sends the
// edit leaves the page where the server put it, rather than moving it back.
both_flavors!(
    a_page_moved_on_the_server_with_local_edits_follows_it,
    |mut h: Harness| async move {
        use confed_api::{ConfluenceClient, PageId, Position};
        h.mock.seed_page("1001", "A", None, "<p>A.</p>");
        h.mock.seed_page("1002", "B", None, "<p>B.</p>");
        h.mock
            .seed_page("1003", "Child", Some("1001"), "<p>Child.</p>");
        h.pull().await;
        h.edit_body("A/Child.md", "\nA local line.\n");
        h.mock
            .move_page(&PageId::new("1003"), &PageId::new("1002"), Position::Append)
            .await
            .unwrap();

        let pull = h.pull().await;
        assert!(
            !h.path("A/Child.md").exists(),
            "the file follows the page: {pull:?}"
        );
        let file = h.read("B/Child.md");
        assert!(
            file.contains("parent_id: '1002'") && file.contains("A local line."),
            "{file}"
        );
        assert_eq!(
            h.status("1003"),
            PageState::Modified,
            "the edit is still to push"
        );

        let push = h.push().await;
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        assert_eq!(
            h.mock.page_parent("1003").as_deref(),
            Some("1002"),
            "not moved back"
        );
        assert_eq!(h.status("1003"), PageState::Unchanged);
    }
);

both_flavors!(
    removing_parent_id_makes_the_page_top_level,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Home", None, "<p>Home.</p>");
        h.mock
            .seed_page("1002", "Child", Some("1001"), "<p>Child.</p>");
        h.pull().await;
        let file = h.read("Home/Child.md");
        let without: String = file
            .lines()
            .filter(|l| !l.starts_with("parent_id:"))
            .map(|l| format!("{l}\n"))
            .collect();
        h.write("Home/Child.md", &without);

        let push = h.push().await;
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        assert_eq!(h.mock.page_parent("1002"), None);
        assert_eq!(h.status("1002"), PageState::Unchanged);
        let again = h.push().await;
        assert!(again.pushed.is_empty(), "nothing is owed: {again:?}");
        h.pull().await;
        assert_eq!(h.status("1002"), PageState::Unchanged);
        assert_eq!(h.mock.page_parent("1002"), None);
    }
);

both_flavors!(
    a_local_parent_change_survives_a_merge,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "A", None, "<p>A.</p>");
        h.mock.seed_page("1002", "B", None, "<p>B.</p>");
        h.mock
            .seed_page("1003", "Child", Some("1001"), "<p>First.</p><p>Second.</p>");
        h.pull().await;

        let file = h
            .read("A/Child.md")
            .replace("parent_id: '1001'", "parent_id: '1002'");
        assert!(file.contains("parent_id: '1002'"), "{file}");
        h.write("A/Child.md", &file);
        h.mock
            .remote_edit("1003", "<p>First, edited on the server.</p><p>Second.</p>");

        let outcome = h.pull().await;
        assert_eq!(outcome.merged.len(), 1, "{outcome:?}");
        let merged = h.read("A/Child.md");
        assert!(
            merged.contains("parent_id: '1002'"),
            "the local parent is kept: {merged}"
        );
        assert!(merged.contains("First, edited on the server."), "{merged}");
        assert_eq!(h.status("1003"), PageState::Modified);
    }
);

both_flavors!(
    crlf_line_endings_are_not_a_change,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>First.</p><p>Second.</p>");
        h.pull().await;
        let before = h.mock.page_body("1001").unwrap();
        h.write("Doc.md", &h.read("Doc.md").replace('\n', "\r\n"));

        assert_eq!(h.status("1001"), PageState::Unchanged);
        let push = h.push().await;
        assert!(push.pushed.is_empty(), "{push:?}");
        assert_eq!(h.mock.page_body("1001").unwrap(), before);

        // An edit to a CRLF file goes up without carriage returns.
        h.write(
            "Doc.md",
            &h.read("Doc.md").replace("Second.", "Second, edited."),
        );
        assert_eq!(h.push().await.pushed.len(), 1);
        let body = h.mock.page_body("1001").unwrap();
        assert!(!body.contains('\r'), "{body:?}");
        assert!(body.contains("<p>First.</p>"), "{body}");
    }
);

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
        pull_page(&mut h, "1001").await;
        let file = h.read("A.md");
        assert!(file.contains("(B.md)"), "{file}");
        assert!(!h.path("B.md").exists(), "B is not pulled");

        h.write("A.md", &file.replace("first.", "before anything else."));
        assert_eq!(h.push().await.pushed.len(), 1);
        let body = h.mock.page_body("1001").unwrap();
        assert!(
            !body.contains("href=\"B.md\""),
            "a dead link went up: {body}"
        );
        assert!(body.contains("<ac:link"), "{body}");
    }
);

both_flavors!(
    a_page_one_listing_skipped_is_not_taken_for_deleted,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Kept", None, "<p>Kept.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Other.</p>");
        h.pull().await;

        h.mock.skip_in_listing("1001", true);
        let fetch = h
            .engine
            .fetch(&mut h.ws, &Default::default())
            .await
            .expect("fetch");
        assert!(
            fetch.deleted_on_remote.is_empty(),
            "{:?}",
            fetch.deleted_on_remote
        );
        let pull = h.pull().await;
        assert!(pull.deleted.is_empty(), "{pull:?}");
        assert!(h.path("Kept.md").exists());

        // Deleted for real, it goes.
        h.mock.skip_in_listing("1001", false);
        h.mock.delete_page_directly("1001");
        let pull = h.pull().await;
        assert_eq!(pull.deleted.len(), 1, "{pull:?}");
    }
);

both_flavors!(
    labels_survive_a_listing_that_carries_none,
    |mut h: Harness| async move {
        use confed_api::{ConfluenceClient, PageId};
        h.mock.seed_page("1001", "Guide", None, "<p>Guide.</p>");
        for label in ["guide", "team"] {
            h.mock.add_label(&PageId::new("1001"), label).await.unwrap();
        }
        h.mock.remote_edit("1001", "<p>Guide, edited.</p>");
        h.pull().await;
        for _ in 0..2 {
            h.engine
                .fetch(&mut h.ws, &Default::default())
                .await
                .expect("fetch");
        }
        h.pull().await;
        let file = h.read("Guide.md");
        assert!(file.contains("guide") && file.contains("team"), "{file}");
        let mut stored = h.ws.state().get_remote("1001").unwrap().unwrap().labels;
        stored.sort();
        assert_eq!(stored, ["guide", "team"]);
    }
);

both_flavors!(
    a_parent_renamed_on_the_server_takes_its_children_along,
    |mut h: Harness| async move {
        h.mock.seed_page(
            "1001",
            "Model A",
            None,
            "<p>See <ac:link><ri:page ri:content-title=\"Child\" /></ac:link>.</p>",
        );
        h.mock
            .seed_page("1002", "Child", Some("1001"), "<p>Child.</p>");
        h.mock
            .seed_page("1003", "Grandchild", Some("1002"), "<p>Grandchild.</p>");
        h.pull().await;
        assert!(h.path("Model A/Child.md").exists());

        h.mock.rename_page("1001", "X / A");
        let pull = h.pull().await;
        assert!(h.path("X - A.md").exists(), "{pull:?}");
        assert!(h.path("X - A/Child.md").exists(), "{pull:?}");
        assert!(h.path("X - A/Child/Grandchild.md").exists(), "{pull:?}");
        assert!(!h.path("Model A").exists(), "the old folder is gone");
        assert!(
            h.read("X - A.md").contains("(<X - A/Child.md>)"),
            "{}",
            h.read("X - A.md")
        );
        for id in ["1001", "1002", "1003"] {
            assert_eq!(h.status(id), PageState::Unchanged, "{id}");
        }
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
    h.pull().await;
    let file = h.read("Doc.md");
    let row = file
        .lines()
        .find(|l| l.contains("short"))
        .expect("a table row")
        .to_string();

    // Padding only: the same table.
    let repadded = row.replace(" | ", "     |     ");
    h.write("Doc.md", &file.replace(&row, &repadded));
    assert_eq!(h.status("1001"), PageState::Unchanged);
    assert!(h.push().await.pushed.is_empty());

    // An edit elsewhere patches its own block; the table goes up as it was.
    let before = h.mock.page_body("1001").unwrap();
    h.write(
        "Doc.md",
        &h.read("Doc.md").replace("Last.", "Last, edited."),
    );
    assert_eq!(h.push().await.pushed.len(), 1);
    let after = h.mock.page_body("1001").unwrap();
    let table_of =
        |body: &str| body[body.find("<table").unwrap()..body.find("</table>").unwrap()].to_string();
    assert_eq!(table_of(&after), table_of(&before), "{after}");
    assert!(after.contains("Last, edited."));
});

both_flavors!(
    a_label_that_only_changes_case_is_no_change,
    |mut h: Harness| async move {
        use confed_api::{ConfluenceClient, PageId};
        h.mock.seed_page("1001", "Guide", None, "<p>Guide.</p>");
        h.mock
            .add_label(&PageId::new("1001"), "guide")
            .await
            .unwrap();
        h.mock.remote_edit("1001", "<p>Guide.</p>");
        h.pull().await;
        let file = h.read("Guide.md");
        assert!(file.contains("- guide"), "{file}");
        h.write("Guide.md", &file.replace("- guide", "- Guide"));

        assert_eq!(h.status("1001"), PageState::Unchanged);
        let calls = h.mock.mutating_calls().len();
        assert!(h.push().await.pushed.is_empty());
        assert_eq!(h.mock.mutating_calls().len(), calls, "nothing was sent");
    }
);

both_flavors!(
    a_stale_block_map_still_patches_only_the_edited_block,
    |mut h: Harness| async move {
        let body = "<p>First <span style=\"color: red\">styled</span> paragraph.</p><p>Second.</p><p>Third.</p>";
        h.mock.seed_page("1001", "Doc", None, body);
        h.pull().await;
        // A map that no longer fits the base: every hash wrong.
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
            &h.read("Doc.md").replace("Third.", "Third, edited."),
        );
        let push = h.push().await;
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
    a_file_saved_while_push_runs_is_kept,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>First.</p><p>Second.</p>");
        h.pull().await;
        h.write(
            "Doc.md",
            &h.read("Doc.md").replace("First.", "First, pushed."),
        );
        // Saved by an editor while the update is out.
        let path = h.path("Doc.md");
        h.mock.on_call("update_page:1001", move || {
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, text.replace("Second.", "Second, saved meanwhile.")).unwrap();
        });
        assert_eq!(h.push().await.pushed.len(), 1);
        let file = h.read("Doc.md");
        assert!(file.contains("Second, saved meanwhile."), "{file}");
        assert!(
            file.contains("version: 2"),
            "the managed block follows the push: {file}"
        );
        assert_eq!(
            h.status("1001"),
            PageState::Modified,
            "the newer edit is still owed"
        );
    }
);

both_flavors!(
    a_file_saved_while_pull_runs_is_not_overwritten,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Doc.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Other.</p>");
        h.pull().await;
        h.mock
            .remote_edit("1001", "<p>Doc, edited on the server.</p>");
        h.mock
            .remote_edit("1002", "<p>Other, edited on the server.</p>");
        // Something for the pull to download after writing each page.
        h.mock.attach_directly("1001", "a.txt", b"a");
        h.mock.attach_directly("1002", "b.txt", b"b");
        // Saved once the pull has written the first page and is reading its
        // attachments — after the scan, before the second page is written.
        let paths = [h.path("Doc.md"), h.path("Other.md")];
        let hook_paths = paths.clone();
        h.mock.on_call("download_attachment:", move || {
            let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap_or_default();
            for (a, b) in [(0, 1), (1, 0)] {
                let (done, open) = (read(&hook_paths[a]), read(&hook_paths[b]));
                if done.contains("server")
                    && !open.contains("server")
                    && !open.contains("meanwhile")
                {
                    let saved = open.replacen(".\n", ", saved meanwhile.\n", 1);
                    let _ = std::fs::write(&hook_paths[b], saved);
                }
            }
        });
        let pull = h.pull().await;
        let saved: Vec<String> = paths
            .iter()
            .map(|p| std::fs::read_to_string(p).unwrap())
            .filter(|t| t.contains("saved meanwhile"))
            .collect();
        assert_eq!(
            saved.len(),
            1,
            "one file was saved during the pull and kept"
        );
        assert!(!saved[0].contains("server"), "{}", saved[0]);
        assert_eq!(pull.warnings.len(), 1, "{:?}", pull.warnings);
    }
);

both_flavors!(
    a_comment_mark_pasted_from_another_page_is_reported_and_left_out,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1002", "B", None, "<p>First.</p><p>Second.</p>");
        h.pull().await;
        // Text moved here from another page, with the mark of that page's comment.
        let pasted =
            "First, with <!--c 77120 Alice: hi-->pasted text<!--/c 77120--> from elsewhere.";
        h.write("B.md", &h.read("B.md").replace("First.", pasted));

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
            dry.warnings.iter().any(|w| w.contains("c 77120")),
            "{:?}",
            dry.warnings
        );

        let push = h.push().await;
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        assert!(
            push.warnings.iter().any(|w| w.contains("c 77120")),
            "{:?}",
            push.warnings
        );
        let body = h.mock.page_body("1002").unwrap();
        assert!(
            !body.contains("77120") && body.contains("pasted text"),
            "{body}"
        );
    }
);

both_flavors!(
    a_fetch_that_would_empty_the_space_is_refused,
    |mut h: Harness| async move {
        for i in 0..8 {
            h.mock.seed_page(
                &format!("100{i}"),
                &format!("Page {i}"),
                None,
                "<p>Body.</p>",
            );
        }
        h.pull().await;
        for i in 1..8 {
            h.mock.delete_page_directly(&format!("100{i}"));
        }
        let err = h
            .engine
            .fetch(&mut h.ws, &Default::default())
            .await
            .unwrap_err();
        assert_eq!(err.kind(), Some("mass_delete"), "{err:?}");
        assert!(
            h.ws.state()
                .all_remote()
                .unwrap()
                .iter()
                .all(|r| !r.deleted),
            "nothing marked"
        );
        assert!(h.path("Page 3.md").exists());

        let opts = confed_core::sync::FetchOptions {
            allow_mass_delete: true,
            ..Default::default()
        };
        let fetch = h.engine.fetch(&mut h.ws, &opts).await.expect("allowed");
        assert_eq!(fetch.deleted_on_remote.len(), 7);
    }
);

both_flavors!(
    deleting_the_text_of_an_open_comment_warns_that_it_will_be_orphaned,
    |mut h: Harness| async move {
        h.mock.seed_page(
        "1001",
        "Onboarding",
        None,
        "<p>Read this during your first week checklist and then ask questions.</p><p>Other.</p>",
    );
        // The mock seeds an inline anchor on "first week checklist".
        h.mock.seed_comment(
            "1001",
            "<p>Link the template?</p>",
            confed_api::CommentKind::Inline,
        );
        h.pull().await;

        // The paragraph moves to another page: its text leaves this one.
        let file = h.read("Onboarding.md");
        let kept: String = file
            .lines()
            .filter(|l| !l.contains("first week"))
            .map(|l| format!("{l}\n"))
            .collect();
        h.write("Onboarding.md", &kept);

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
        let push = h.push().await;
        assert!(
            push.warnings.iter().any(|w| w.contains("will be orphaned")),
            "{:?}",
            push.warnings
        );

        // An edit that keeps the text says nothing.
        h.mock.seed_page(
            "1002",
            "Kept",
            None,
            "<p>Read this during your first week checklist.</p><p>B.</p>",
        );
        h.mock.seed_comment(
            "1002",
            "<p>Link the template?</p>",
            confed_api::CommentKind::Inline,
        );
        h.pull().await;
        h.write("Kept.md", &h.read("Kept.md").replace("B.", "B, edited."));
        let push = h.push().await;
        assert!(push.warnings.is_empty(), "{:?}", push.warnings);
    }
);

both_flavors!(
    a_title_changed_on_both_sides_is_a_warning,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>First.</p><p>Second.</p>");
        h.pull().await;
        h.write(
            "Doc.md",
            &h.read("Doc.md")
                .replace("title: Doc", "title: Ours")
                .replace("Second.", "Second, ours."),
        );
        h.mock.rename_page("1001", "Theirs");
        h.mock
            .remote_edit("1001", "<p>First, theirs.</p><p>Second.</p>");
        let pull = h.pull().await;
        assert_eq!(pull.merged.len(), 1, "{pull:?}");
        assert!(
            pull.warnings
                .iter()
                .any(|w| w.contains("\"Ours\"") && w.contains("\"Theirs\"")),
            "{:?}",
            pull.warnings
        );
    }
);

both_flavors!(
    a_dry_run_names_what_an_edit_will_lose,
    |mut h: Harness| async move {
        h.mock.seed_page(
            "1001",
            "Doc",
            None,
            r#"<p>A <span style="color: red">coloured</span> word.</p><p>Plain.</p>"#,
        );
        h.pull().await;
        h.write(
            "Doc.md",
            &h.read("Doc.md").replace("word.", "word, edited."),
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
        assert_eq!(dry.losses.len(), 1, "{:?}", dry.losses);
        assert_eq!(dry.losses[0].what, ["text colour or font"]);
        let line = h
            .read("Doc.md")
            .lines()
            .position(|l| l.contains("edited"))
            .unwrap()
            + 1;
        assert_eq!(dry.losses[0].line, line);

        // An edit to the plain paragraph loses nothing.
        h.write(
            "Doc.md",
            &h.read("Doc.md")
                .replace("word, edited.", "word.")
                .replace("Plain.", "Plain, edited."),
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
        assert!(dry.losses.is_empty(), "{:?}", dry.losses);
    }
);

both_flavors!(
    one_refused_update_leaves_the_rest_of_the_push_done,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "A", None, "<p>A.</p>");
        h.mock.seed_page("1002", "B", None, "<p>B.</p>");
        h.pull().await;
        h.write("A.md", &h.read("A.md").replace("A.", "A, edited."));
        h.write("B.md", &h.read("B.md").replace("B.", "B, edited."));
        h.mock.break_update("1001", true);

        let push = h.push().await;
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        assert_eq!(push.failed.len(), 1, "{push:?}");
        assert_eq!(push.failed[0].page_id, "1001");
        assert_eq!(
            h.status("1001"),
            PageState::Modified,
            "the refused edit is still owed"
        );
        assert_eq!(h.status("1002"), PageState::Unchanged);

        h.mock.break_update("1001", false);
        assert_eq!(h.push().await.pushed.len(), 1, "the next push sends it");
    }
);

both_flavors!(
    a_title_taken_in_the_space_is_refused_by_the_server,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Taken", None, "<p>One.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Two.</p>");
        h.pull().await;
        h.write(
            "Other.md",
            &h.read("Other.md").replace("title: Other", "title: taken"),
        );
        let push = h.push().await;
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
    overlapping_edits_conflict_and_block_push,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>Shared sentence.</p>");
        h.pull().await;

        let file = h
            .read("Doc.md")
            .replace("Shared sentence.", "Our version of the sentence.");
        h.write("Doc.md", &file);
        h.mock
            .remote_edit("1001", "<p>Their version of the sentence.</p>");

        h.engine
            .fetch(&mut h.ws, &Default::default())
            .await
            .expect("fetch");
        let outcome = h.pull().await;
        assert_eq!(outcome.conflicted.len(), 1, "an overlapping edit conflicts");

        let conflicted = h.read("Doc.md");
        assert!(conflicted.contains("<<<<<<< local"), "{conflicted}");
        assert!(conflicted.contains("||||||| base"));
        assert!(conflicted.contains(">>>>>>> remote"));
        assert_eq!(h.status("1001"), PageState::Conflicted);

        // push must refuse a conflicted page rather than upload markers.
        let before = h.mock.page_body("1001").unwrap();
        let push = h.push().await;
        assert!(
            push.pushed.is_empty(),
            "nothing is uploaded while conflicted"
        );
        assert_eq!(push.skipped.len(), 1);
        assert!(push.skipped[0].reason.contains("conflict"));
        assert_eq!(
            h.mock.page_body("1001").unwrap(),
            before,
            "the server is untouched"
        );

        // A second pull, with the server where it was, must not merge over the
        // markers and call the result clean.
        let again = h.pull().await;
        assert!(
            again.merged.is_empty(),
            "nothing to merge: {:?}",
            again.merged
        );
        assert_eq!(h.status("1001"), PageState::Conflicted);
        assert!(h.read("Doc.md").contains("<<<<<<< local"));
        let push = h.push().await;
        assert!(push.pushed.is_empty(), "still refused after a second pull");
        assert_eq!(h.mock.page_body("1001").unwrap(), before);

        // Nor when the server moves on: the conflict is still the user's to resolve.
        h.mock
            .remote_edit("1001", "<p>Their version of the sentence, again.</p>");
        let third = h.pull().await;
        assert!(third.merged.is_empty());
        assert_eq!(h.status("1001"), PageState::Conflicted);
        assert!(h.read("Doc.md").contains("<<<<<<< local"));
    }
);

both_flavors!(
    a_stale_base_is_refused_until_the_page_is_pulled,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Text.</p>");
        h.pull().await;

        // Edit locally, then let the server move ahead without pulling.
        h.edit_body("Doc.md", "\nLocal addition.\n");
        h.mock.remote_edit("1001", "<p>Text changed elsewhere.</p>");
        h.engine
            .fetch(&mut h.ws, &Default::default())
            .await
            .expect("fetch");

        let push = h.push().await;
        assert!(
            push.pushed.is_empty(),
            "a stale base must not overwrite newer content"
        );
        assert_eq!(push.skipped.len(), 1);
        assert!(
            push.skipped[0].reason.contains("version"),
            "the reason names the version gap: {}",
            push.skipped[0].reason
        );
        assert_eq!(push.skipped[0].kind, confed_core::sync::Blocked::Stale);
        assert!(
            push.skipped[0].kind.is_conflict(),
            "exit 4: pull, then push"
        );
        assert!(h
            .mock
            .page_body("1001")
            .unwrap()
            .contains("changed elsewhere"));
    }
);

both_flavors!(
    a_child_waits_for_a_parent_that_failed_to_be_created,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Home", None, "<p>Home.</p>");
        h.pull().await;
        std::fs::create_dir_all(h.path("Home/Guide")).unwrap();
        // An unclosed `confluence` fence does not convert.
        h.write(
            "Home/Guide.md",
            "---\ntitle: Guide\nlabels: []\n---\n\n```confluence\n<p>open\n",
        );
        h.write(
            "Home/Guide/Chapter.md",
            "---\ntitle: Chapter\nlabels: []\n---\n\nChapter one.\n",
        );

        let outcome = h.push().await;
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
        h.pull().await;

        // A child of the pulled page: parent comes from the directory.
        std::fs::create_dir_all(h.path("Parent")).unwrap();
        h.write(
            "Parent/Child.md",
            "---\ntitle: Child\nlabels: []\n---\n\n# Child\n\nBrand new content.\n",
        );
        assert_eq!(
            worktree::scan(&h.ws)
                .unwrap()
                .find_path("Parent/Child.md")
                .unwrap()
                .state,
            PageState::LocalNew
        );

        // The dry run says where it goes.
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

        let outcome = h.push().await;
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

        // The file gains its managed block, so it is no longer "new".
        let written = h.read("Parent/Child.md");
        assert!(written.contains(&format!("page_id: '{page_id}'")) || written.contains(page_id));
        assert_eq!(h.status(page_id), PageState::Unchanged);
    }
);

// The server took the create but its answer never came — a gateway timeout,
// or confed killed before the id reached the file. The next push must find
// that page, not make a second one.
both_flavors!(
    a_create_whose_answer_was_lost_is_not_made_twice,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Parent", None, "<p>Parent page.</p>");
        h.pull().await;
        std::fs::create_dir_all(h.path("Parent")).unwrap();
        h.write(
            "Parent/Child.md",
            "---\ntitle: Child\nlabels: []\n---\n\nBrand new content.\n",
        );

        h.mock.lose_create_answers(true);
        let first = h
            .engine
            .push(&mut h.ws, &PushOptions::default())
            .await
            .map(|o| o.created.len())
            .unwrap_or(0);
        assert_eq!(first, 0, "the create was not confirmed");
        assert!(
            !h.read("Parent/Child.md").contains("page_id"),
            "no id to write down"
        );

        h.mock.lose_create_answers(false);
        let outcome = h.push().await;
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
        assert!(h.read("Parent/Child.md").contains(page_id.as_str()));
        assert_eq!(h.status(page_id), PageState::Unchanged);
        assert!(h
            .ws
            .state()
            .all_meta()
            .unwrap()
            .iter()
            .all(|(k, _)| !k.starts_with("pending_create:")));
    }
);

// The create never reached the server, and somebody else's page with the
// same title sits where it would have gone. It is not taken for ours, and it
// is left alone: the server refuses a second page of that title, and the push
// says so.
both_flavors!(
    a_lost_create_does_not_adopt_somebody_elses_page,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Parent", None, "<p>Parent page.</p>");
        h.pull().await;
        std::fs::create_dir_all(h.path("Parent")).unwrap();
        h.write(
            "Parent/Child.md",
            "---\ntitle: Child\nlabels: []\n---\n\nOur words.\n",
        );

        h.mock.drop_creates(true);
        let _ = h.engine.push(&mut h.ws, &PushOptions::default()).await;
        h.mock.drop_creates(false);
        // Meanwhile, in the browser.
        h.mock
            .seed_page("1500", "Child", Some("1001"), "<p>Their words.</p>");
        h.mock.remote_edit("1500", "<p>Their words, edited.</p>");

        let outcome = h.push().await;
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
            h.read("Parent/Child.md").contains("Our words"),
            "our file is as it was"
        );
        assert!(!h.read("Parent/Child.md").contains("1500"));
    }
);

// The same, with the file edited before the push that finds the page: the
// edit is not taken for what was sent, and goes up with the next push.
both_flavors!(
    an_edit_after_a_lost_create_is_still_pushed,
    |mut h: Harness| async move {
        h.write(
            "Draft.md",
            "---\ntitle: Draft\nlabels: []\n---\n\nFirst words.\n",
        );
        h.mock.lose_create_answers(true);
        let _ = h.engine.push(&mut h.ws, &PushOptions::default()).await;
        h.mock.lose_create_answers(false);
        h.edit_body("Draft.md", "\nSecond words.\n");

        let outcome = h.push().await;
        let page_id = outcome.created[0].page_id.clone();
        assert!(!h.mock.page_body(&page_id).unwrap().contains("Second words"));
        assert_eq!(h.status(&page_id), PageState::Modified);

        h.push().await;
        assert!(h.mock.page_body(&page_id).unwrap().contains("Second words"));
        assert_eq!(h.status(&page_id), PageState::Unchanged);
    }
);

both_flavors!(
    a_title_change_renames_the_page,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Old Title", None, "<p>Body.</p>");
        h.pull().await;

        let file = h
            .read("Old Title.md")
            .replace("title: Old Title", "title: New Title");
        h.write("Old Title.md", &file);

        let outcome = h.push().await;
        assert_eq!(outcome.pushed.len(), 1);
        assert!(outcome.pushed[0].ops.iter().any(|o| o == "title"));
        assert_eq!(h.mock.page_title("1001").as_deref(), Some("New Title"));
    }
);

both_flavors!(
    deletions_need_an_explicit_opt_in,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doomed", None, "<p>Body.</p>");
        h.pull().await;
        std::fs::remove_file(h.path("Doomed.md")).unwrap();
        assert_eq!(h.status("1001"), PageState::LocalDeleted);

        // Without --allow-delete the page is reported, not deleted: an accidental
        // `rm -rf` must not take a Confluence subtree with it.
        let guarded = h.push().await;
        assert!(guarded.deleted.is_empty());
        assert_eq!(guarded.skipped.len(), 1);
        assert!(guarded.skipped[0].reason.contains("--allow-delete"));
        assert!(h.mock.page_exists("1001"), "the page survives a plain push");

        let outcome = h
            .engine
            .push(
                &mut h.ws,
                &PushOptions {
                    allow_delete: true,
                    ..Default::default()
                },
            )
            .await
            .expect("push");
        assert_eq!(outcome.deleted.len(), 1);
        assert!(!h.mock.page_exists("1001"));
    }
);

both_flavors!(dry_run_uploads_nothing, |mut h: Harness| async move {
    h.mock.seed_page("1001", "Doc", None, "<p>Text.</p>");
    h.pull().await;
    h.edit_body("Doc.md", "\nAn edit that should stay local.\n");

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
        h.status("1001"),
        PageState::Modified,
        "the page is still pending"
    );
});

both_flavors!(
    a_page_deleted_on_the_server_is_removed_locally,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Keeper", None, "<p>Stays.</p>");
        h.mock.seed_page("1002", "Goner", None, "<p>Goes away.</p>");
        h.pull().await;
        assert!(h.path("Goner.md").exists());

        h.mock.delete_page_directly("1002");
        let outcome = h.pull().await;

        assert_eq!(outcome.deleted.len(), 1);
        assert!(!h.path("Goner.md").exists(), "the file follows the server");
        assert!(h.path("Keeper.md").exists());
    }
);

both_flavors!(
    pull_refuses_to_clobber_a_locally_edited_deleted_page,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Contested", None, "<p>Body.</p>");
        h.pull().await;
        h.edit_body("Contested.md", "\nWork I have not pushed.\n");
        h.mock.delete_page_directly("1001");

        let err = h
            .engine
            .pull(&mut h.ws, &PullOptions::everything())
            .await
            .expect_err("pull must stop rather than discard local work");
        assert_eq!(err.exit_code(), confed_core::ExitCode::State);
        assert!(
            h.path("Contested.md").exists(),
            "nothing is deleted while we refuse"
        );
        assert!(h.read("Contested.md").contains("Work I have not pushed"));

        // --force is the explicit way through.
        let forced = h
            .engine
            .pull(
                &mut h.ws,
                &PullOptions {
                    force: true,
                    ..PullOptions::everything()
                },
            )
            .await
            .expect("forced pull");
        assert_eq!(forced.deleted.len(), 1);
        assert!(!h.path("Contested.md").exists());
    }
);

// The update went through and the labels did not: the base follows the
// page to its new version — the next push is not refused as stale against a
// version it made itself — and the labels are still owed, and go up next time.
both_flavors!(
    a_label_failure_after_an_update_keeps_the_base_in_step,
    |mut h: Harness| async move {
        let id = h.mock.seed_page("1001", "Labelled", None, "<p>Body.</p>");
        h.pull().await;
        let file = h
            .read("Labelled.md")
            .replace("labels: []", "labels:\n- added");
        h.write("Labelled.md", &format!("{file}\nФраза 1.\n"));

        h.mock.refuse_labels(true);
        let outcome = h.push().await;
        assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
        assert!(
            outcome.failed[0]
                .error
                .contains("labels could not be changed"),
            "{outcome:?}"
        );
        assert!(
            h.mock.page_body("1001").unwrap().contains("Фраза 1."),
            "the body went up"
        );
        let base = h.ws.state().get_page("1001").unwrap().unwrap();
        assert_eq!(
            base.version,
            h.mock.page_version("1001").unwrap(),
            "the base followed the page"
        );
        assert_eq!(
            h.status("1001"),
            PageState::Modified,
            "the labels are still to send"
        );

        h.mock.refuse_labels(false);
        let outcome = h.push().await;
        assert!(outcome.failed.is_empty(), "{outcome:?}");
        assert!(h
            .engine
            .client()
            .get_labels(&id)
            .await
            .unwrap()
            .contains(&"added".to_string()));
        assert_eq!(h.status("1001"), PageState::Unchanged);
    }
);

both_flavors!(
    labels_sync_in_both_directions,
    |mut h: Harness| async move {
        let id = h.mock.seed_page("1001", "Labelled", None, "<p>Body.</p>");
        h.engine.client().add_label(&id, "existing").await.unwrap();
        h.pull().await;
        assert!(h.read("Labelled.md").contains("existing"));

        let file = h
            .read("Labelled.md")
            .replace("- existing", "- existing\n- added");
        h.write("Labelled.md", &file);

        let outcome = h.push().await;
        assert!(outcome.pushed[0].ops.iter().any(|o| o == "labels"));
        let labels = h.engine.client().get_labels(&id).await.unwrap();
        assert!(labels.contains(&"added".to_string()), "got {labels:?}");
        assert!(labels.contains(&"existing".to_string()));
    }
);

both_flavors!(
    comments_are_written_to_the_sidecar,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.mock.seed_comment(
            "1001",
            "<p>Should this mention the VPN?</p>",
            confed_api::CommentKind::Footer,
        );
        h.pull().await;

        let sidecar = h.read(".Discussed/comments.md");
        assert!(sidecar.contains("# Comments — Discussed"));
        assert!(sidecar.contains("Should this mention the VPN?"));
        assert!(sidecar.contains("confed:comment"));
    }
);

both_flavors!(
    a_comment_draft_is_posted_on_push,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.mock.seed_comment(
            "1001",
            "<p>Existing thread.</p>",
            confed_api::CommentKind::Footer,
        );
        h.pull().await;

        let mut sidecar = h.read(".Discussed/comments.md");
        sidecar.push_str("\n<!-- confed:new -->\nReviewed for Q3.\n");
        h.write(".Discussed/comments.md", &sidecar);

        let outcome = h.push().await;
        assert_eq!(outcome.comments_added.len(), 1, "the draft is posted");

        let posted = h
            .engine
            .client()
            .list_comments(&confed_api::PageId::new("1001"))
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
        h.pull().await;
        h.write(
            "Edited.md",
            &h.read("Edited.md").replace("Body.", "Body, edited."),
        );
        std::fs::create_dir_all(h.path(".Discussed")).unwrap();
        h.write(
        ".Discussed/comments.md",
        "# Comments — Discussed\n\n<!-- confed:new anchor=\"text that is not on the page\" -->\nA note.\n",
    );

        let outcome = h.push().await;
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
        h.mock.seed_comment(
            "1001",
            "<p>Existing thread.</p>",
            confed_api::CommentKind::Footer,
        );
        h.pull().await;
        let mut sidecar = h.read(".Discussed/comments.md");
        sidecar.push_str("\n<!-- confed:new -->\nReviewed for Q3.\n");
        h.write(".Discussed/comments.md", &sidecar);

        // Posted, but the answer never comes back.
        h.mock.lose_comment_answers(true);
        let first = h.push().await;
        assert_eq!(first.failed.len(), 1, "{first:?}");
        h.mock.lose_comment_answers(false);

        let second = h.push().await;
        assert_eq!(
            second.comments_added.len(),
            1,
            "the lost post is found: {second:?}"
        );
        let posted = h
            .engine
            .client()
            .list_comments(&confed_api::PageId::new("1001"))
            .await
            .unwrap();
        let copies = posted
            .iter()
            .filter(|c| c.body_storage.contains("Reviewed for Q3"))
            .count();
        assert_eq!(copies, 1, "posted once, not twice");
        assert!(
            !h.read(".Discussed/comments.md").contains("confed:new"),
            "the draft is gone"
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
        // Simulate a fetch that listed everything but only stored some bodies.
        h.ws.state().enqueue_fetch("1000", &["body"]).unwrap();
        h.ws.state().enqueue_fetch("1001", &["body"]).unwrap();
        h.ws.state().mark_fetch_done("1000").unwrap();

        let outcome = h
            .engine
            .fetch(&mut h.ws, &Default::default())
            .await
            .expect("fetch");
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

/// Conflicts survive a restart, so a resolution is never silently lost.
#[tokio::test]
async fn a_conflicted_page_stays_conflicted_across_reopen() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Doc", None, "<p>Shared.</p>");
    h.pull().await;

    let file = h.read("Doc.md").replace("Shared.", "Ours.");
    h.write("Doc.md", &file);
    h.mock.remote_edit("1001", "<p>Theirs.</p>");
    h.engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .unwrap();
    h.pull().await;

    // Open a second handle to the same directory, as a fresh process would.
    let root = h.ws.root().to_path_buf();
    let reopened = Workspace::open(&root).expect("reopen");
    let record = reopened.state().get_page("1001").unwrap().unwrap();
    assert_eq!(record.sync_state, SyncState::Conflicted);
}

/// An inline comment's anchor is re-located after the page text moves, and
/// flagged rather than mis-attached when the text is gone.
#[tokio::test]
async fn inline_anchors_are_refreshed_when_the_body_changes() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page(
        "1001",
        "Onboarding",
        None,
        "<p>Read this during your first week checklist and then ask questions.</p>",
    );
    // The mock seeds an inline anchor on "first week checklist".
    h.mock.seed_comment(
        "1001",
        "<p>Link the template?</p>",
        confed_api::CommentKind::Inline,
    );
    // This scenario is about the text-search fallback, which is what the body
    // relies on when marks are switched off.
    h.ws.state()
        .set_meta(confed_core::sync::MARKS_MODE_KEY, "off")
        .unwrap();
    h.pull().await;

    let stored_anchor = |h: &Harness| -> confed_api::InlineAnchor {
        let record =
            h.ws.state()
                .page_comments("1001")
                .unwrap()
                .into_iter()
                .find(|c| c.kind == "inline")
                .expect("inline comment");
        serde_json::from_str(record.anchor.as_deref().expect("anchor")).expect("anchor json")
    };
    assert!(
        !stored_anchor(&h).orphaned,
        "the anchor starts out attached"
    );

    // Move the anchored text into a different paragraph: still findable.
    let moved = h.read("Onboarding.md").replace(
        "Read this during your first week checklist and then ask questions.",
        "A new opening line.\n\nLater: first week checklist.",
    );
    h.write("Onboarding.md", &moved);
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
    assert!(
        !stored_anchor(&h).orphaned,
        "moved text is re-anchored, not orphaned"
    );

    // Delete the anchored text entirely: flagged, never mis-attached.
    h.write(
        "Onboarding.md",
        &h.read("Onboarding.md")
            .replace("Later: first week checklist.", "Nothing relevant here."),
    );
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

    let anchor = stored_anchor(&h);
    assert!(anchor.orphaned, "a vanished anchor is flagged");
    assert_eq!(
        anchor.text, "first week checklist",
        "the original text is kept for a human"
    );
}

/// Attachments placed in a page's sidecar are uploaded, and re-uploaded when
/// their bytes change.
#[tokio::test]
async fn attachments_are_uploaded_from_the_sidecar() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await;

    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/diagram.png"), b"first version").unwrap();

    let opts = PushOptions {
        with_attachments: true,
        ..Default::default()
    };
    let outcome = h.engine.push(&mut h.ws, &opts).await.expect("push");
    assert_eq!(
        outcome.attachments_uploaded.len(),
        1,
        "the new file is uploaded"
    );

    let remote = h
        .engine
        .client()
        .list_attachments(&confed_api::PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(remote.len(), 1);
    assert_eq!(remote[0].filename, "diagram.png");
    let first_version = remote[0].version;

    // Pushing again with no change must not re-upload.
    let again = h.engine.push(&mut h.ws, &opts).await.expect("push");
    assert!(
        again.attachments_uploaded.is_empty(),
        "unchanged bytes are left alone"
    );

    // Changed bytes become a new version of the same attachment.
    std::fs::write(h.path(".Diagrams/diagram.png"), b"second version, longer").unwrap();
    let changed = h.engine.push(&mut h.ws, &opts).await.expect("push");
    assert_eq!(changed.attachments_uploaded.len(), 1);

    let remote = h
        .engine
        .client()
        .list_attachments(&confed_api::PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(remote.len(), 1, "still one attachment, not a duplicate");
    assert!(remote[0].version > first_version, "it gained a version");
}

// Files put into the sidecar of a page that does not exist yet go up with
// the push that creates it, and the dry run before says so.
both_flavors!(
    a_new_page_takes_its_sidecar_files_with_it,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Parent", None, "<p>Parent page.</p>");
        h.pull().await;

        std::fs::create_dir_all(h.path("Parent/.Child")).unwrap();
        h.write(
            "Parent/Child.md",
            "---\ntitle: Child\nlabels: []\n---\n\n![](.Child/a.png)\n\n![](.Child/b.png)\n",
        );
        let a = vec![7u8; 150_000];
        let b = vec![9u8; 107_000];
        std::fs::write(h.path("Parent/.Child/a.png"), &a).unwrap();
        std::fs::write(h.path("Parent/.Child/b.png"), &b).unwrap();

        let opts = PushOptions {
            with_attachments: true,
            ..Default::default()
        };
        let dry = h
            .engine
            .push(
                &mut h.ws,
                &PushOptions {
                    dry_run: true,
                    ..opts.clone()
                },
            )
            .await
            .expect("dry run");
        let mut listed = dry.attachments_uploaded.clone();
        listed.sort();
        assert_eq!(
            listed,
            ["Parent/.Child/a.png", "Parent/.Child/b.png"],
            "{dry:?}"
        );

        let outcome = h.engine.push(&mut h.ws, &opts).await.expect("push");
        assert_eq!(outcome.created.len(), 1, "{outcome:?}");
        assert_eq!(outcome.attachments_uploaded.len(), 2, "{outcome:?}");
        let page_id = &outcome.created[0].page_id;
        let mut remote: Vec<(String, Option<u64>)> = h
            .engine
            .client()
            .list_attachments(&confed_api::PageId::new(page_id))
            .await
            .unwrap()
            .into_iter()
            .map(|a| (a.filename, a.file_size))
            .collect();
        remote.sort();
        assert_eq!(
            remote,
            [
                ("a.png".to_string(), Some(150_000)),
                ("b.png".to_string(), Some(107_000))
            ]
        );
        assert_eq!(std::fs::read(h.path("Parent/.Child/a.png")).unwrap(), a);
        assert_eq!(std::fs::read(h.path("Parent/.Child/b.png")).unwrap(), b);

        let again = h.engine.push(&mut h.ws, &opts).await.expect("push");
        assert!(again.attachments_uploaded.is_empty(), "{again:?}");
    }
);

// One entry per page in `pages`, its files included.
both_flavors!(a_push_reports_each_page_once, |mut h: Harness| async move {
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await;
    h.write(
        "Diagrams.md",
        &h.read("Diagrams.md").replace("See", "Look at"),
    );
    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/diagram.png"), b"png").unwrap();
    h.write("New.md", "---\ntitle: New\n---\n\nNew.\n");

    let push = h.engine.push(&mut h.ws, &push_attachments()).await.unwrap();
    assert_eq!(push.pages.len(), 2, "{:?}", push.pages);
    let diagrams = push.pages.iter().find(|p| p.path == "Diagrams.md").unwrap();
    assert_eq!(diagrams.page_id, "1001");
    assert_eq!(diagrams.ops, ["body"]);
    assert_eq!(diagrams.attachments.uploaded, ["diagram.png"]);
    let new = push.pages.iter().find(|p| p.path == "New.md").unwrap();
    assert_eq!(new.ops, ["create"]);
});

// An emptied attachment is not uploaded over one that has content, unless
// asked: it is what a copy onto itself once produced, and almost never meant.
both_flavors!(
    an_empty_file_does_not_replace_an_attachment_with_content,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
        h.mock.attach_directly("1001", "diagram.png", b"real bytes");
        h.pull().await;
        std::fs::write(h.path(".Diagrams/diagram.png"), b"").unwrap();

        let dry = h
            .engine
            .push(
                &mut h.ws,
                &PushOptions {
                    dry_run: true,
                    ..push_attachments()
                },
            )
            .await
            .unwrap();
        assert!(dry.attachments_uploaded.is_empty(), "{dry:?}");
        assert!(
            dry.skipped
                .iter()
                .any(|s| s.reason.contains("--allow-empty")),
            "{dry:?}"
        );

        let push = h.engine.push(&mut h.ws, &push_attachments()).await.unwrap();
        assert!(push.attachments_uploaded.is_empty(), "{push:?}");
        let listed = h
            .engine
            .client()
            .list_attachments(&confed_api::PageId::new("1001"))
            .await
            .unwrap();
        assert_eq!(
            listed[0].file_size,
            Some(10),
            "the server's version is unchanged"
        );

        let forced = h
            .engine
            .push(
                &mut h.ws,
                &PushOptions {
                    allow_empty: true,
                    ..push_attachments()
                },
            )
            .await
            .unwrap();
        assert_eq!(forced.attachments_uploaded.len(), 1, "{forced:?}");
    }
);

/// Removing an attachment locally needs the same explicit opt-in as deleting a
/// page: it destroys content on the server.
#[tokio::test]
async fn deleting_an_attachment_requires_allow_delete() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await;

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

    std::fs::remove_file(h.path(".Diagrams/diagram.png")).unwrap();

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
    let still_there = h
        .engine
        .client()
        .list_attachments(&confed_api::PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(
        still_there.len(),
        1,
        "a plain push must not delete server content"
    );

    h.engine
        .push(
            &mut h.ws,
            &PushOptions {
                with_attachments: true,
                allow_delete: true,
                ..Default::default()
            },
        )
        .await
        .expect("push");
    let gone = h
        .engine
        .client()
        .list_attachments(&confed_api::PageId::new("1001"))
        .await
        .unwrap();
    assert!(gone.is_empty(), "with --allow-delete it is removed");
}

/// A pull that dies mid-download leaves a `*.confed-part` scratch file in the
/// sidecar. It is confed's own, not page content: push must not offer it, and a
/// dry run must not hide that it would.
#[tokio::test]
async fn a_partial_download_is_never_a_push_candidate() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the video.</p>");
    h.pull().await;

    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/video.webm"), b"the whole thing").unwrap();
    // Both namings: the hidden one confed writes now, and the bare one older
    // versions left behind and existing workspaces still hold.
    std::fs::write(h.path(".Diagrams/.video.webm.confed-part"), b"the whole").unwrap();
    std::fs::write(h.path(".Diagrams/video.webm.confed-part"), b"the whole").unwrap();

    let opts = PushOptions {
        with_attachments: true,
        ..Default::default()
    };

    let plan = h.engine.plan_push(&h.ws, &opts).expect("plan");
    let planned: Vec<String> = plan
        .attachment_ops
        .iter()
        .map(|op| op.file.clone())
        .collect();
    assert_eq!(
        planned,
        vec![".Diagrams/video.webm".to_string()],
        "--dry-run lists the real attachment and nothing else: {planned:?}"
    );

    let outcome = h.engine.push(&mut h.ws, &opts).await.expect("push");
    assert_eq!(
        outcome.attachments_uploaded,
        vec![".Diagrams/video.webm".to_string()]
    );

    let remote = h
        .engine
        .client()
        .list_attachments(&confed_api::PageId::new("1001"))
        .await
        .unwrap();
    let names: Vec<&str> = remote.iter().map(|a| a.filename.as_str()).collect();
    assert_eq!(
        names,
        vec!["video.webm"],
        "no scratch file reached Confluence"
    );
}

/// The partials themselves are swept on the next pull of the page, so an
/// interrupted download does not linger in a directory of user content.
#[tokio::test]
async fn pull_sweeps_partial_downloads_left_behind() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await;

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

    std::fs::write(h.path(".Diagrams/.diagram.png.confed-part"), b"conte").unwrap();
    std::fs::write(h.path(".Diagrams/video.webm.confed-part"), b"half a video").unwrap();

    h.mock.remote_edit("1001", "<p>See the diagram, again.</p>");
    h.pull().await;

    assert!(!h.path(".Diagrams/.diagram.png.confed-part").exists());
    assert!(!h.path(".Diagrams/video.webm.confed-part").exists());
    assert!(
        h.path(".Diagrams/diagram.png").exists(),
        "the real attachment is untouched"
    );
}

/// A dry run that says nothing about attachments reads as a promise that
/// nothing else will happen. It has to name the same work the push does.
#[tokio::test]
async fn a_dry_run_reports_the_attachment_work_it_would_do() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await;

    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/diagram.png"), b"content").unwrap();

    let dry = h
        .engine
        .push(
            &mut h.ws,
            &PushOptions {
                with_attachments: true,
                dry_run: true,
                ..Default::default()
            },
        )
        .await
        .expect("dry run");
    assert_eq!(
        dry.attachments_uploaded,
        vec![".Diagrams/diagram.png".to_string()]
    );
    assert!(
        h.engine
            .client()
            .list_attachments(&confed_api::PageId::new("1001"))
            .await
            .unwrap()
            .is_empty(),
        "a dry run uploads nothing"
    );

    let real = h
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
    assert_eq!(
        real.attachments_uploaded, dry.attachments_uploaded,
        "the plan was kept"
    );
}

/// Skipping a deletion for want of `--allow-delete` is a decision, not a
/// non-event: push says so, rather than exiting clean as if nothing was asked.
#[tokio::test]
async fn a_refused_attachment_deletion_is_reported_not_dropped() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await;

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

    std::fs::remove_file(h.path(".Diagrams/diagram.png")).unwrap();

    let refused = h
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
    assert!(
        refused.attachments_deleted.is_empty(),
        "nothing was deleted"
    );
    let blocked = refused
        .skipped
        .iter()
        .find(|s| s.path == ".Diagrams/diagram.png")
        .unwrap_or_else(|| panic!("the refusal is reported: {refused:?}"));
    assert!(
        blocked.reason.contains("--allow-delete"),
        "and it says what to do: {blocked:?}"
    );

    // The narrower opt-in deletes the attachment without licensing page deletes.
    let deleted = h
        .engine
        .push(
            &mut h.ws,
            &PushOptions {
                with_attachments: true,
                allow_attachment_delete: true,
                ..Default::default()
            },
        )
        .await
        .expect("push");
    assert_eq!(
        deleted.attachments_deleted,
        vec![".Diagrams/diagram.png".to_string()]
    );
    assert!(deleted
        .skipped
        .iter()
        .all(|s| s.path != ".Diagrams/diagram.png"));
    assert!(h
        .engine
        .client()
        .list_attachments(&confed_api::PageId::new("1001"))
        .await
        .unwrap()
        .is_empty());
}

/// Two pages swapping titles makes each want the path the other still holds.
#[tokio::test]
async fn pages_that_swap_titles_still_pull() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Alpha", None, "<p>First page.</p>");
    h.mock
        .seed_page("1002", "Beta", None, "<p>Second page.</p>");
    h.pull().await;
    assert!(h.path("Alpha.md").exists() && h.path("Beta.md").exists());

    h.mock.rename_page("1001", "Beta");
    h.mock.rename_page("1002", "Alpha");

    let outcome = h.pull().await;
    assert!(
        outcome.skipped_dirty.is_empty(),
        "nothing is blocked: {outcome:?}"
    );
    assert_eq!(
        outcome.moved.len(),
        2,
        "both files follow their page's new title"
    );

    // Whatever names they end up with, both pages exist exactly once and the
    // bodies followed their page ids rather than their filenames.
    let alpha = h.ws.state().get_page("1001").unwrap().unwrap();
    let beta = h.ws.state().get_page("1002").unwrap().unwrap();
    assert_ne!(
        alpha.local_path, beta.local_path,
        "two pages cannot share a file"
    );
    assert!(
        h.path(&alpha.local_path).exists(),
        "{} is missing",
        alpha.local_path
    );
    assert!(
        h.path(&beta.local_path).exists(),
        "{} is missing",
        beta.local_path
    );
    assert!(h.read(&alpha.local_path).contains("First page."));
    assert!(h.read(&beta.local_path).contains("Second page."));
}

/// A server-side rename moves the file, unless the user renamed it locally
/// first — in which case their choice of filename wins and only the title
/// changes.
#[tokio::test]
async fn a_locally_renamed_file_keeps_its_name_through_a_server_rename() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Original", None, "<p>Body.</p>");
    h.pull().await;

    // The user renames the file (not the title) — a local naming preference.
    std::fs::rename(h.path("Original.md"), h.path("My Preferred Name.md")).unwrap();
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
    // confed re-associates by page_id, so the record now points at the new file.
    let record = h.ws.state().get_page("1001").unwrap().unwrap();
    assert_eq!(record.local_path, "My Preferred Name.md");

    h.mock.rename_page("1001", "Renamed On Server");
    h.pull().await;

    assert!(
        h.path("My Preferred Name.md").exists(),
        "the chosen filename survives"
    );
    assert!(!h.path("Renamed On Server.md").exists());
    assert!(
        h.read("My Preferred Name.md")
            .contains("title: Renamed On Server"),
        "but the title follows the server"
    );
}

/// A page renamed on the server takes its attachments and comments with it.
#[tokio::test]
async fn a_renamed_page_brings_its_sidecar_along() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Before", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", confed_api::CommentKind::Footer);
    h.pull().await;
    assert!(h.path(".Before/comments.md").exists());

    h.mock.rename_page("1001", "After");
    h.pull().await;

    assert!(h.path("After.md").exists());
    assert!(!h.path("Before.md").exists(), "the old file is cleaned up");
    assert!(
        h.path(".After/comments.md").exists(),
        "the sidecar followed the page"
    );
    assert!(
        !h.path(".Before").exists(),
        "no orphaned sidecar is left behind"
    );
}

/// A file naming a page confed has no record of — the shape of a fresh git
/// clone, since `.state.db` is git-ignored — is taken back on the version it
/// names: an edit to it is a local change, kept, and nothing is overwritten.
#[tokio::test]
async fn pull_adopts_files_after_the_state_database_is_rebuilt() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Notes", None, "<p>Server text.</p>");
    h.mock
        .seed_page("1002", "Other", None, "<p>Other text.</p>");
    h.mock
        .seed_page("1003", "Moved on", None, "<p>Old text.</p>");
    h.pull().await;
    h.mock.remote_edit("1003", "<p>New text.</p>");

    // A rebuilt state database: the files and their page ids survive, the
    // base records do not.
    h.edit_body("Notes.md", "\nUnpushed local work.\n");
    for id in ["1001", "1002", "1003"] {
        h.ws.state().delete_page(id).unwrap();
    }
    assert_eq!(h.status("1001"), PageState::Untracked);

    let outcome = h.pull().await;
    assert_eq!(outcome.adopted.len(), 3, "{outcome:?}");
    assert!(
        h.read("Notes.md").contains("Unpushed local work."),
        "the edit is kept"
    );
    assert_eq!(h.status("1001"), PageState::Modified);
    assert_eq!(h.status("1002"), PageState::Unchanged);
    // Behind when adopted, so brought up to date by the same pull.
    assert!(
        h.read("Moved on.md").contains("New text."),
        "{}",
        h.read("Moved on.md")
    );
    assert_eq!(h.status("1003"), PageState::Unchanged);

    // And the edit pushes as any other.
    assert_eq!(h.push().await.pushed.len(), 1);
}

/// A file whose version cannot be read back is left alone, untracked, and the
/// pull says so; `--force` is the way through, taking the server's copy.
#[tokio::test]
async fn pull_refuses_to_overwrite_a_page_it_cannot_adopt() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Notes", None, "<p>Server text.</p>");
    h.pull().await;
    h.edit_body("Notes.md", "\nUnpushed local work.\n");
    h.ws.state().delete_page("1001").unwrap();
    // The file names a version the server never had.
    h.write(
        "Notes.md",
        &h.read("Notes.md").replace("version: 1", "version: 42"),
    );

    let err = h
        .engine
        .pull(&mut h.ws, &PullOptions::everything())
        .await
        .expect_err("pull must stop rather than overwrite work it cannot compare");
    assert_eq!(err.exit_code(), confed_core::ExitCode::State);
    assert!(h.read("Notes.md").contains("Unpushed local work."));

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
    assert!(!h.read("Notes.md").contains("Unpushed local work."));
    assert!(h.read("Notes.md").contains("Server text."));
}

/// The engine reports what it is doing, so a long pull is not a blank screen.
#[tokio::test]
async fn pull_reports_progress() {
    let recorder = std::sync::Arc::new(confed_core::progress::RecordingProgress::new());
    let mut h = Harness::new(Flavor::Cloud);
    h.engine = h
        .engine
        .with_progress(std::sync::Arc::clone(&recorder) as confed_core::progress::ProgressRef);

    h.mock.seed_page("1001", "Alpha", None, "<p>One.</p>");
    h.mock.seed_page("1002", "Beta", None, "<p>Two.</p>");
    h.mock
        .seed_page("1003", "Gamma", Some("1001"), "<p>Three.</p>");
    h.pull().await;

    let stages = recorder.stage_names();
    assert!(
        stages.contains(&"Listing pages".to_string()),
        "got {stages:?}"
    );
    assert!(stages.contains(&"Fetching".to_string()), "got {stages:?}");
    assert!(stages.contains(&"Writing".to_string()), "got {stages:?}");

    // The fetch stage knows its total up front; the listing stage cannot.
    let fetching = recorder
        .stages()
        .into_iter()
        .find(|(name, _)| name == "Fetching")
        .unwrap();
    assert_eq!(
        fetching.1,
        Some(3),
        "the page count is known before fetching bodies"
    );

    // Every page is reported once by the fetch and once by the write pass.
    let items = recorder.items();
    assert!(
        items.iter().any(|i| i == "Alpha"),
        "fetch reports titles: {items:?}"
    );
    assert!(
        items.iter().any(|i| i == "Alpha.md"),
        "writes report paths: {items:?}"
    );
    assert!(
        recorder.finish_count() >= 1,
        "the display is cleared when done"
    );
}

/// A dry run says so rather than claiming to write.
#[tokio::test]
async fn a_dry_run_reports_checking_rather_than_writing() {
    let recorder = std::sync::Arc::new(confed_core::progress::RecordingProgress::new());
    let mut h = Harness::new(Flavor::Cloud);
    h.engine = h
        .engine
        .with_progress(std::sync::Arc::clone(&recorder) as confed_core::progress::ProgressRef);

    h.mock.seed_page("1001", "Alpha", None, "<p>One.</p>");
    h.engine
        .pull(
            &mut h.ws,
            &PullOptions {
                dry_run: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("pull");

    let stages = recorder.stage_names();
    assert!(stages.contains(&"Checking".to_string()), "got {stages:?}");
    assert!(
        !stages.contains(&"Writing".to_string()),
        "nothing was written"
    );
}

/// Every page keeps a copy of its Confluence markup beside its Markdown, so the
/// source of a conversion is always inspectable without a round trip. Confluence
/// ships a body as one line, so the copy is laid out to be read — and that is
/// the only thing that changes about it.
#[tokio::test]
async fn pull_saves_the_confluence_markup_beside_each_page() {
    let mut h = Harness::new(Flavor::Cloud);
    let body = "<p>Intro.</p><ac:structured-macro ac:name=\"jira\"><ac:parameter \
                ac:name=\"key\">PROJ-1</ac:parameter></ac:structured-macro>";
    h.mock.seed_page("1001", "Onboarding", None, body);
    h.mock
        .seed_page("1002", "Nested", Some("1001"), "<p>Child.</p>");
    h.pull().await;

    let on_disk = h.read(".Onboarding/storage.xml");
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
    assert_eq!(h.read("Onboarding/.Nested/storage.xml"), "<p>Child.</p>\n");
}

/// The copy tracks the page: it is refreshed by pull, refreshed again by push,
/// and never uploaded back as an attachment.
#[tokio::test]
async fn the_markup_copy_follows_the_page_and_is_not_an_attachment() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Notes", None, "<p>First.</p>");
    h.pull().await;
    assert_eq!(h.read(".Notes/storage.xml"), "<p>First.</p>\n");

    // A remote edit refreshes it.
    h.mock
        .remote_edit("1001", "<p>Second, from the server.</p>");
    h.pull().await;
    assert_eq!(
        h.read(".Notes/storage.xml"),
        "<p>Second, from the server.</p>\n"
    );

    // So does a local edit that gets pushed.
    h.edit_body("Notes.md", "\nA local addition.\n");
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

    let on_disk = h.read(".Notes/storage.xml");
    assert_eq!(
        confed_converter::pretty::minify(&on_disk),
        confed_converter::pretty::minify(&h.mock.page_body("1001").unwrap()),
        "it matches what the server now has"
    );
    assert!(on_disk.contains("A local addition"));

    let remote_attachments = h
        .engine
        .client()
        .list_attachments(&confed_api::PageId::new("1001"))
        .await
        .unwrap();
    assert!(
        remote_attachments.is_empty(),
        "nothing was uploaded to Confluence"
    );
}

/// Deleting a page takes its markup copy with it.
#[tokio::test]
async fn the_markup_copy_is_removed_with_its_page() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Doomed", None, "<p>Body.</p>");
    h.pull().await;
    assert!(h.path(".Doomed/storage.xml").exists());

    h.mock.delete_page_directly("1001");
    h.pull().await;
    assert!(
        !h.path(".Doomed").exists(),
        "no orphaned sidecar is left behind"
    );
}

/// The markup copy appears for pages that are already up to date, so a
/// workspace pulled by an older confed is backfilled by the next pull rather
/// than only as each page happens to change.
#[tokio::test]
async fn pull_backfills_the_markup_copy_for_unchanged_pages() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Alpha", None, "<p>One.</p>");
    h.mock.seed_page("1002", "Beta", None, "<p>Two.</p>");
    h.pull().await;

    // Stand in for a workspace synced before confed kept the copy.
    std::fs::remove_file(h.path(".Alpha/storage.xml")).unwrap();
    std::fs::remove_file(h.path(".Beta/storage.xml")).unwrap();

    // Nothing has changed on either side, so pull writes no page files at all…
    let outcome = h.pull().await;
    assert!(outcome.is_empty(), "no page needed rewriting: {outcome:?}");

    // …and the copies come back anyway.
    assert_eq!(h.read(".Alpha/storage.xml"), "<p>One.</p>\n");
    assert_eq!(h.read(".Beta/storage.xml"), "<p>Two.</p>\n");
}

/// A stale or hand-edited copy is corrected, and an already-correct one is left
/// alone rather than rewritten on every pull.
#[tokio::test]
async fn the_markup_copy_is_repaired_but_not_needlessly_rewritten() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Notes", None, "<p>Body.</p>");
    h.pull().await;

    std::fs::write(h.path(".Notes/storage.xml"), "<p>Someone edited this.</p>").unwrap();
    h.pull().await;
    assert_eq!(
        h.read(".Notes/storage.xml"),
        "<p>Body.</p>\n",
        "the copy mirrors the server, so a hand edit is corrected"
    );

    let before = std::fs::metadata(h.path(".Notes/storage.xml"))
        .unwrap()
        .modified()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    h.pull().await;
    let after = std::fs::metadata(h.path(".Notes/storage.xml"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(before, after, "an up-to-date copy is not rewritten");
}

/// Scope still applies: pulling one subtree does not touch another's files.
#[tokio::test]
async fn backfilling_respects_the_pull_scope() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Wanted", None, "<p>One.</p>");
    h.mock.seed_page("1002", "Untouched", None, "<p>Two.</p>");
    h.pull().await;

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

/// A mention renders as the person's name linked to their profile, and the
/// opaque key Confluence uses never reaches the reader.
#[tokio::test]
async fn mentions_render_as_named_profile_links() {
    for flavor in [Flavor::Cloud, Flavor::DataCenter] {
        let mut h = Harness::new(flavor);
        h.mock
            .seed_user("6cb6d404f61e0043d34f805b8eca16d6", "alice.ng", "Alice Ng");
        h.mock.seed_page(
            "1001",
            "Onboarding",
            None,
            "<p>Ask <ac:link><ri:user ri:userkey=\"6cb6d404f61e0043d34f805b8eca16d6\"/>\
             </ac:link> about it.</p>",
        );
        h.pull().await;

        let body = h.read("Onboarding.md");
        assert!(body.contains("[@Alice Ng]"), "{flavor}: got {body}");
        assert!(
            !body.contains("[6cb6d404"),
            "{flavor}: the reader sees a name, not the opaque key: {body}"
        );

        match flavor {
            // Data Center profiles are keyed by username, not by the mention id.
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

/// Somebody confed cannot resolve is not linked to the wrong place: the block
/// keeps its original markup, and heals once the lookup succeeds.
#[tokio::test]
async fn an_unresolvable_mention_keeps_its_markup_and_heals_later() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page(
        "1001",
        "Onboarding",
        None,
        "<p>Ask <ac:link><ri:user ri:userkey=\"unknown-key\"/></ac:link> about it.</p>",
    );
    h.pull().await;

    let body = h.read("Onboarding.md");
    assert!(
        body.contains("```confluence"),
        "the block is preserved: {body}"
    );
    assert!(body.contains("ri:userkey=\"unknown-key\""));
    assert!(
        !body.contains("display/~unknown-key"),
        "no link to a profile that does not exist"
    );

    // The person becomes resolvable, and the next pull renders them properly.
    h.mock.seed_user("unknown-key", "bob.kaur", "Bob Kaur");
    h.pull().await;

    let body = h.read("Onboarding.md");
    assert!(
        body.contains("[@Bob Kaur](https://wiki.mock.test/display/~bob.kaur)"),
        "got {body}"
    );
    assert!(!body.contains("```confluence"));
}

/// Editing a paragraph that mentions somebody sends the mention back as a
/// mention, not as an ordinary link.
#[tokio::test]
async fn an_edited_mention_survives_the_round_trip() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_user("key-1", "alice.ng", "Alice Ng");
    h.mock.seed_page(
        "1001",
        "Notes",
        None,
        "<p>Ask <ac:link><ri:user ri:userkey=\"key-1\"/></ac:link> about it.</p>",
    );
    h.pull().await;

    let edited = h
        .read("Notes.md")
        .replace("about it.", "about the rollout.");
    h.write("Notes.md", &edited);
    h.push().await;

    let body = h.mock.page_body("1001").unwrap();
    assert!(
        body.contains(r#"<ri:user ri:userkey="key-1""#),
        "the mention is intact: {body}"
    );
    assert!(body.contains("about the rollout"));
}

/// An improved converter reaches pages that were already synced: pull
/// re-renders them instead of waiting for each page to change on the server.
#[tokio::test]
async fn pull_re_renders_pages_left_by_an_older_converter() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_user("key-1", "alice.ng", "Alice Ng");
    h.mock.seed_page("1001", "Notes", None, "<p>Body.</p>");
    h.pull().await;

    // Stand in for a file written before the rendering rules changed.
    h.write(
        "Notes.md",
        &h.read("Notes.md").replace("Body.", "STALE RENDERING"),
    );
    let mut record = h.ws.state().get_page("1001").unwrap().unwrap();
    record.render_key = "rendered-by-an-older-confed".into();
    record.markdown_hash = confed_core::frontmatter::parse(&h.read("Notes.md"), "Notes.md")
        .unwrap()
        .content_hash();
    h.ws.state().upsert_page(&record).unwrap();
    assert_eq!(
        h.status("1001"),
        PageState::Unchanged,
        "neither side has changed"
    );

    let outcome = h.pull().await;
    assert_eq!(
        outcome.updated.len(),
        1,
        "the page is re-rendered: {outcome:?}"
    );
    assert!(
        h.read("Notes.md").contains("Body."),
        "it now matches the current rules"
    );
    assert_ne!(
        h.ws.state().get_page("1001").unwrap().unwrap().render_key,
        "rendered-by-an-older-confed",
        "the fingerprint is refreshed, so it does not re-render forever"
    );

    // And it does not keep re-rendering every pull.
    assert!(
        h.pull().await.is_empty(),
        "a page at the current version is left alone"
    );
}

/// Re-rendering must never be an excuse to discard someone's edits.
#[tokio::test]
async fn a_stale_rendering_is_not_re_rendered_over_local_edits() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Notes", None, "<p>Body.</p>");
    h.pull().await;

    h.edit_body("Notes.md", "\nWork I have not pushed.\n");
    let mut record = h.ws.state().get_page("1001").unwrap().unwrap();
    record.render_key = "rendered-by-an-older-confed".into();
    h.ws.state().upsert_page(&record).unwrap();
    assert_eq!(h.status("1001"), PageState::Modified);

    h.pull().await;
    assert!(
        h.read("Notes.md").contains("Work I have not pushed."),
        "a modified page keeps its edits, stale rendering or not"
    );
}

/// `--reset` puts every tracked page back to what the server has, whatever
/// state it was in locally.
#[tokio::test]
async fn reset_restores_every_tracked_page_from_the_server() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Edited", None, "<p>Server text for one.</p>");
    h.mock
        .seed_page("1002", "Deleted", None, "<p>Server text for two.</p>");
    h.mock
        .seed_page("1003", "Conflicted", None, "<p>Shared.</p>");
    h.pull().await;

    // Three different kinds of local divergence.
    h.edit_body("Edited.md", "\nLocal edit.\n");
    std::fs::remove_file(h.path("Deleted.md")).unwrap();
    h.write(
        "Conflicted.md",
        &h.read("Conflicted.md").replace("Shared.", "Ours."),
    );
    h.mock.remote_edit("1003", "<p>Theirs.</p>");
    h.pull().await;
    assert_eq!(h.status("1003"), PageState::Conflicted);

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

    assert!(h.read("Edited.md").contains("Server text for one."));
    assert!(!h.read("Edited.md").contains("Local edit."));
    assert!(
        h.path("Deleted.md").exists(),
        "a locally deleted page comes back"
    );
    assert!(h.read("Conflicted.md").contains("Theirs."));
    assert!(
        !h.read("Conflicted.md").contains("<<<<<<<"),
        "conflict markers are gone"
    );

    for id in ["1001", "1002", "1003"] {
        assert_eq!(
            h.status(id),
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

/// A file that exists only locally is not a tracked page, so a reset leaves it
/// alone — the same line git draws between `reset --hard` and `clean`.
#[tokio::test]
async fn reset_leaves_local_only_files_alone() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Tracked", None, "<p>From the server.</p>");
    h.pull().await;

    h.write(
        "Draft.md",
        "---\ntitle: Draft\nlabels: []\n---\n\nNot pushed yet.\n",
    );
    h.write("notes.txt", "not a page at all\n");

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
    assert!(h.read("Draft.md").contains("Not pushed yet."));
    assert!(h.path("notes.txt").exists());
}

/// Comment drafts and attachments are local state too.
#[tokio::test]
async fn reset_discards_comment_drafts_and_restores_attachments() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock.seed_comment(
        "1001",
        "<p>A real comment.</p>",
        confed_api::CommentKind::Footer,
    );
    h.pull().await;

    let mut sidecar = h.read(".Discussed/comments.md");
    sidecar.push_str("\n<!-- confed:new -->\nAn unpushed draft.\n");
    h.write(".Discussed/comments.md", &sidecar);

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

    let sidecar = h.read(".Discussed/comments.md");
    assert!(
        sidecar.contains("A real comment."),
        "the server's comments stay"
    );
    assert!(
        !sidecar.contains("An unpushed draft."),
        "a draft is a local change"
    );
}

/// Nothing is written until the user asks for it.
#[tokio::test]
async fn a_dry_run_reset_reports_without_discarding() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Notes", None, "<p>Server text.</p>");
    h.pull().await;
    h.edit_body("Notes.md", "\nWork I might still want.\n");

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
        h.read("Notes.md").contains("Work I might still want."),
        "but nothing is actually discarded"
    );
}

/// A version already downloaded is never downloaded again: fetch asks which
/// versions exist and takes the rest from `.pages.db`.
#[tokio::test]
async fn a_version_already_seen_is_served_from_the_cache() {
    let mut h = Harness::new(Flavor::Cloud);
    for i in 0..3 {
        h.mock.seed_page(
            &format!("100{i}"),
            &format!("Page {i}"),
            None,
            "<p>Body.</p>",
        );
    }
    h.pull().await;
    assert!(
        h.path(".pages.db").exists(),
        "the cache is written next to the state"
    );

    // Throwing away the sync state is what a fresh clone looks like. The cache
    // survives it, so nothing has to be downloaded again.
    let before = h.mock.calls().len();
    h.ws.state()
        .conn()
        .execute("DELETE FROM remote_pages", [])
        .unwrap();
    h.ws.state().clear_fetch_queue().unwrap();

    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.fetched, 0, "nothing was downloaded");
    assert_eq!(outcome.from_cache, 3, "every page came from the cache");
    assert_eq!(h.mock.calls().len(), before, "and no extra call was made");

    // The restored state is complete enough to materialize from.
    for i in 0..3 {
        let remote =
            h.ws.state()
                .get_remote(&format!("100{i}"))
                .unwrap()
                .unwrap();
        assert_eq!(remote.storage_body.as_deref(), Some("<p>Body.</p>"));
    }
}

/// A new version is downloaded, and then cached in its turn.
#[tokio::test]
async fn a_new_version_is_fetched_once_and_then_cached() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Notes", None, "<p>One.</p>");
    h.pull().await;

    h.mock.remote_edit("1001", "<p>Two.</p>");
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.fetched, 1, "the new version is downloaded");
    assert_eq!(outcome.from_cache, 0);

    // Both versions are now cached, so a revert costs nothing either.
    let cache = h.ws.page_store().unwrap();
    assert_eq!(
        cache.body("1001", 1).unwrap().as_deref(),
        Some("<p>One.</p>")
    );
    assert_eq!(
        cache.body("1001", 2).unwrap().as_deref(),
        Some("<p>Two.</p>")
    );

    h.ws.state()
        .conn()
        .execute("DELETE FROM remote_pages", [])
        .unwrap();
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.fetched, 0);
    assert_eq!(outcome.from_cache, 1);
}

/// Losing the cache costs bandwidth, not correctness.
#[tokio::test]
async fn a_missing_cache_just_means_fetching_again() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Notes", None, "<p>Body.</p>");
    h.pull().await;

    h.ws.page_store().unwrap().clear().unwrap();
    h.ws.state()
        .conn()
        .execute("DELETE FROM remote_pages", [])
        .unwrap();

    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(
        outcome.fetched, 1,
        "with nothing cached it is downloaded again"
    );
    assert_eq!(
        h.ws.state()
            .get_remote("1001")
            .unwrap()
            .unwrap()
            .storage_body
            .as_deref(),
        Some("<p>Body.</p>")
    );
}

/// A reset restores an attachment that was changed or deleted locally, and
/// leaves one that already matches the server alone.
#[tokio::test]
async fn reset_only_downloads_attachments_that_actually_differ() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagrams.</p>");
    h.pull().await;

    // Two attachments, both uploaded from the sidecar and then pulled back.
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
    h.pull().await;

    // One is modified locally; the other is untouched.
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

/// A reset still restores an attachment somebody deleted.
#[tokio::test]
async fn reset_restores_a_deleted_attachment() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await;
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
    h.pull().await;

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

/// Re-rendering the base must reproduce the file on disk exactly.
///
/// confed compares those two renderings constantly — `diff` shows the result,
/// and push's block patcher decides what to upload from it — so any option that
/// one path passes and another forgets shows up as a change the user never made.
/// A mention and a page link are the two things that need context to render.
#[tokio::test]
async fn the_base_re_renders_to_exactly_what_is_on_disk() {
    for flavor in [Flavor::Cloud, Flavor::DataCenter] {
        let mut h = Harness::new(flavor);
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
        h.pull().await;

        for page_id in ["1001", "1002"] {
            let record = h.ws.state().get_page(page_id).unwrap().unwrap();
            let on_disk =
                confed_core::frontmatter::parse(&h.read(&record.local_path), &record.local_path)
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

        // And the page that needed context really did get it, rather than both
        // sides agreeing on an unresolved fallback.
        let source = h.read(&h.ws.state().get_page("1002").unwrap().unwrap().local_path);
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

// ------------------------------------------------------------ marks ----

const COMMENTED: &str = "<p>Read this during your <ac:inline-comment-marker ac:ref=\"marker-1\">first week checklist</ac:inline-comment-marker> and then ask questions.</p>";

// An open inline thread is shown at its span, and never counts as an edit.
both_flavors!(
    inline_comments_are_shown_as_marks_in_the_body,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
        let id = h.mock.seed_comment(
            "1001",
            "<p>Link the template?</p>",
            confed_api::CommentKind::Inline,
        );
        h.pull().await;

        let file = h.read("Onboarding.md");
        let expected = format!(
        "Read this during your <!--c {id} Alice Ng: Link the template?-->first week checklist<!--/c {id}--> and then ask questions."
    );
        assert!(file.contains(&expected), "{file}");
        assert_eq!(
            h.status("1001"),
            PageState::Unchanged,
            "a mark is not a local change"
        );
        assert_eq!(h.comment_drafts("1001"), 0);

        let again = h.pull().await;
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(
            h.read("Onboarding.md"),
            file,
            "a second pull is byte-for-byte stable"
        );

        // Resolved on the server: the mark leaves the body on the next pull.
        h.mock.resolve_seeded(&id);
        h.mock.remote_edit("1001", COMMENTED);
        h.pull().await;
        let file = h.read("Onboarding.md");
        assert!(
            !file.contains("<!--c"),
            "resolved threads are not shown: {file}"
        );
        assert!(
            file.contains("first week checklist"),
            "the text itself stays"
        );
        assert_eq!(h.status("1001"), PageState::Unchanged);
    }
);

// `ids` mode drops the preview; `off` restores the old behaviour.
both_flavors!(
    marks_mode_controls_what_is_written,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
        let id = h.mock.seed_comment(
            "1001",
            "<p>Link the template?</p>",
            confed_api::CommentKind::Inline,
        );

        h.ws.state()
            .set_meta(confed_core::sync::MARKS_MODE_KEY, "ids")
            .unwrap();
        h.pull().await;
        assert!(h
            .read("Onboarding.md")
            .contains(&format!("<!--c {id}-->first week checklist<!--/c {id}-->")));

        h.ws.state()
            .set_meta(confed_core::sync::MARKS_MODE_KEY, "off")
            .unwrap();
        h.pull().await;
        assert!(
            !h.read("Onboarding.md").contains("<!--c"),
            "off means no marks at all"
        );
        assert_eq!(h.status("1001"), PageState::Unchanged);
    }
);

/// A `new` mark becomes an inline comment on push, at the right occurrence of
/// repeated text, and the base learns about the marker the server added.
#[tokio::test]
async fn a_new_mark_pushes_as_an_inline_comment() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page(
        "1001",
        "Teams",
        None,
        "<p>The platform team owns it.</p><p>The platform team is small.</p>",
    );
    h.pull().await;

    // Comment on the *second* "platform team".
    let file = h.read("Teams.md").replace(
        "The platform team is small.",
        "The <!--c new Still the right team?-->platform team<!--/c new--> is small.",
    );
    h.write("Teams.md", &file);
    assert_eq!(
        h.status("1001"),
        PageState::Unchanged,
        "a draft is comment work, not page work"
    );
    assert_eq!(h.comment_drafts("1001"), 1);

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

    let outcome = h.push().await;
    assert_eq!(outcome.comments_added.len(), 1);
    let id = &outcome.comments_added[0];

    let file = h.read("Teams.md");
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
    assert_eq!(h.comment_drafts("1001"), 0);
    assert_eq!(h.status("1001"), PageState::Unchanged);

    let comments = h
        .engine
        .client()
        .list_comments(&confed_api::PageId::new("1001"))
        .await
        .unwrap();
    let anchor = comments[0].anchor.as_ref().expect("inline anchor");
    assert_eq!(anchor.text, "platform team");
    // Cloud's answer does not say which occurrence was asked for; the
    // marker below, on the second, does.

    // The server put a marker into the body without bumping the version, and
    // the base followed, so a later unrelated push does not wipe it out.
    let marker = format!("<ac:inline-comment-marker ac:ref=\"marker-{id}\">platform team</ac:inline-comment-marker> is small");
    assert!(h.mock.page_body("1001").unwrap().contains(&marker));
    let base = h.ws.state().get_page("1001").unwrap().unwrap();
    assert!(
        base.storage_body.contains(&marker),
        "the base carries the marker: {}",
        base.storage_body
    );
    assert!(h.read(".Teams/storage.xml").contains(&marker));

    h.edit_body("Teams.md", "\nAn unrelated paragraph.\n");
    h.push().await;
    let body = h.mock.page_body("1001").unwrap();
    assert!(
        body.contains(&marker),
        "the marker survived an unrelated push: {body}"
    );
    assert!(body.contains("An unrelated paragraph"));

    // Pushing again posts nothing twice.
    let again = h.push().await;
    assert!(again.comments_added.is_empty());
}

// Editing the paragraph a thread sits in keeps the thread attached.
both_flavors!(
    an_edited_commented_paragraph_keeps_its_marker,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
        let id = h.mock.seed_comment(
            "1001",
            "<p>Link the template?</p>",
            confed_api::CommentKind::Inline,
        );
        h.pull().await;

        let file = h
            .read("Onboarding.md")
            .replace("ask questions", "ask many questions");
        h.write("Onboarding.md", &file);
        assert_eq!(h.status("1001"), PageState::Modified);
        h.push().await;

        let body = h.mock.page_body("1001").unwrap();
        assert!(body.contains("ask many questions"), "{body}");
        assert!(
        body.contains("<ac:inline-comment-marker ac:ref=\"marker-1\">first week checklist</ac:inline-comment-marker>"),
        "the regenerated paragraph still carries the marker: {body}"
    );
        let file = h.read("Onboarding.md");
        assert!(
            file.contains(&format!("<!--c {id} ")),
            "the mark stays after push: {file}"
        );
        assert_eq!(h.status("1001"), PageState::Unchanged);
    }
);

// A mark an editor stripped comes back on the next pull; the user's edits do not
// get touched in the process.
both_flavors!(
    a_deleted_mark_is_re_placed_without_touching_edits,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
        let id = h.mock.seed_comment(
            "1001",
            "<p>Link the template?</p>",
            confed_api::CommentKind::Inline,
        );
        h.pull().await;

        let raw = h.read("Onboarding.md");
        let stripped = confed_converter::marks::strip(&raw).body + "\nA local addition.\n";
        h.write("Onboarding.md", &stripped);
        assert!(!h.read("Onboarding.md").contains("<!--c"));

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
        let file = h.read("Onboarding.md");
        assert!(
            file.contains(&format!("<!--c {id} ")),
            "re-placed by text search: {file}"
        );
        assert!(file.contains("A local addition."), "edits kept: {file}");
        assert_eq!(h.status("1001"), PageState::Modified);
    }
);

// ------------------------------------------------- Data Center inline ----
//
// Data Center creates inline comments through its private plugin API, and
// unlike Cloud each one saves a new page version. The mock does the same.

/// A Data Center that saves a page version for each inline comment, as some
/// releases do (9.5.4 does not; see `data_center_without_a_version_bump`).
fn dc_with_page(storage: &str) -> Harness {
    let h = Harness::new(Flavor::DataCenter);
    h.mock.inline_comments_bump_version(true);
    h.mock.seed_page("1001", "Onboarding", None, storage);
    h
}

/// DC 9.5.4 wraps the marker without a new page version: the base takes the
/// new storage, the version stays, and the page is unchanged.
#[tokio::test]
async fn data_center_without_a_version_bump() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
    h.pull().await;
    let file = h.read("Onboarding.md").replace(
        "ask questions",
        "ask <!--c new Who?-->questions<!--/c new-->",
    );
    h.write("Onboarding.md", &file);
    let outcome = h.push().await;
    assert_eq!(outcome.comments_added.len(), 1);
    let id = &outcome.comments_added[0];
    assert_eq!(h.mock.page_version("1001"), Some(1));
    let base = h.ws.state().get_page("1001").unwrap().unwrap();
    assert_eq!(base.version, 1);
    assert!(
        base.storage_body.contains(&format!("marker-{id}")),
        "the base has the marker"
    );
    assert_eq!(h.status("1001"), PageState::Unchanged);
    assert!(h
        .read("Onboarding.md")
        .contains(&format!("questions<!--/c {id}-->")));
}

fn dc_push_opts() -> PushOptions {
    PushOptions {
        with_comments: true,
        ..Default::default()
    }
}

/// A body draft posts on DC; the version the comment created is adopted, so
/// the page is unchanged afterwards and a push has nothing to upload.
#[tokio::test]
async fn data_center_posts_a_body_draft_and_adopts_the_new_version() {
    let mut h = dc_with_page(COMMENTED);
    h.pull().await;
    let file = h.read("Onboarding.md").replace(
        "ask questions",
        "ask <!--c new Who?-->questions<!--/c new-->",
    );
    h.write("Onboarding.md", &file);

    let outcome = h.push().await;
    assert_eq!(outcome.comments_added.len(), 1, "{outcome:?}");
    let id = &outcome.comments_added[0];
    assert_eq!(
        h.mock.page_version("1001"),
        Some(2),
        "DC saved a version for the comment"
    );

    let file = h.read("Onboarding.md");
    assert!(
        file.contains(&format!("<!--c {id} ")),
        "the draft became the comment: {file}"
    );
    assert!(file.contains(&format!("questions<!--/c {id}-->")), "{file}");
    assert!(
        file.contains("version: 2"),
        "the file names the adopted version: {file}"
    );
    assert_eq!(h.status("1001"), PageState::Unchanged);

    let base = h.ws.state().get_page("1001").unwrap().unwrap();
    assert_eq!(base.version, 2);
    assert!(
        base.storage_body
            .contains(&format!("ac:ref=\"marker-{id}\"")),
        "base has the marker"
    );

    let plan = h.engine.plan_push(&h.ws, &dc_push_opts()).unwrap();
    assert!(plan.ops.is_empty(), "nothing to upload: {:?}", plan.ops);
    let again = h.push().await;
    assert!(
        again.pushed.is_empty() && again.comments_added.is_empty(),
        "{again:?}"
    );
}

/// After a comment, an edit elsewhere on the page uploads the commented block
/// byte for byte, marker included.
#[tokio::test]
async fn data_center_keeps_the_new_marker_through_an_unrelated_edit() {
    let storage = format!("{COMMENTED}<p>Second paragraph.</p>");
    let mut h = dc_with_page(&storage);
    h.pull().await;
    let file = h.read("Onboarding.md").replace(
        "ask questions",
        "ask <!--c new Who?-->questions<!--/c new-->",
    );
    h.write("Onboarding.md", &file);
    h.push().await;
    let commented = h.mock.page_body("1001").unwrap();
    let block_end = commented.find("<p>Second").unwrap();

    h.write(
        "Onboarding.md",
        &h.read("Onboarding.md")
            .replace("Second paragraph.", "Edited."),
    );
    let outcome = h.push().await;
    assert_eq!(outcome.pushed.len(), 1, "{outcome:?}");
    let after = h.mock.page_body("1001").unwrap();
    assert_eq!(
        &after[..block_end],
        &commented[..block_end],
        "the commented block is untouched"
    );
    assert!(after.contains("<p>Edited.</p>"));
}

/// Text that is in the file but not on the server is an unpushed edit. When
/// the page itself cannot be pushed (the server moved on), the comment is
/// refused with exit 7 instead of letting the server reject the selection.
#[tokio::test]
async fn data_center_refuses_a_draft_on_an_unpushed_edit() {
    let mut h = dc_with_page(COMMENTED);
    h.pull().await;
    h.mock
        .remote_edit("1001", &format!("{COMMENTED}<p>Added elsewhere.</p>"));
    let file = h.read("Onboarding.md").replace(
        "and then ask questions.",
        "and then ask <!--c new Who?-->other questions<!--/c new-->.",
    );
    h.write("Onboarding.md", &file);

    let err = h
        .engine
        .push(&mut h.ws, &dc_push_opts())
        .await
        .expect_err("refused");
    assert_eq!(
        err.exit_code(),
        confed_core::error::ExitCode::State,
        "{err}"
    );
    assert!(err.to_string().contains("unpushed edits"), "{err}");
    assert!(h
        .mock
        .calls()
        .iter()
        .all(|c| !c.starts_with("add_inline_comment")));
}

/// With the edit pushed first, the same draft goes through in one push.
#[tokio::test]
async fn data_center_pushes_the_edit_then_the_comment_on_it() {
    let mut h = dc_with_page(COMMENTED);
    h.pull().await;
    let file = h.read("Onboarding.md").replace(
        "and then ask questions.",
        "and then ask <!--c new Who?-->other questions<!--/c new-->.",
    );
    h.write("Onboarding.md", &file);
    let outcome = h.push().await;
    assert_eq!(outcome.pushed.len(), 1);
    assert_eq!(outcome.comments_added.len(), 1);
    assert_eq!(
        h.mock.page_version("1001"),
        Some(3),
        "the edit, then the comment"
    );
    assert_eq!(h.status("1001"), PageState::Unchanged);
}

/// A sidecar draft takes an occurrence; replies to an inline thread go to the
/// inline API; resolving works; the sidecar does not post anything twice.
#[tokio::test]
async fn data_center_sidecar_drafts_replies_and_resolve() {
    let mut h = dc_with_page("<p>team one</p><p>team two</p>");
    let root = h
        .mock
        .seed_comment("1001", "<p>Root.</p>", confed_api::CommentKind::Inline);
    h.pull().await;

    let mut sidecar = h.read(".Onboarding/comments.md");
    sidecar.push_str(&format!(
        "\n<!-- confed:new anchor=\"team\" occurrence=2 -->\nSecond team?\n\
         \n<!-- confed:new reply-to={root} -->\nAgreed.\n\
         \n<!-- confed:resolve id={root} -->\n"
    ));
    h.write(".Onboarding/comments.md", &sidecar);

    let outcome = h.push().await;
    assert_eq!(
        outcome.comments_added.len(),
        1,
        "the inline comment: {outcome:?}"
    );
    assert_eq!(outcome.replies_added.len(), 1, "the reply: {outcome:?}");
    assert_eq!(
        outcome.comments_resolved,
        vec![root.0.clone()],
        "the resolve: {outcome:?}"
    );
    let calls = h.mock.calls();
    assert!(
        calls.iter().any(|c| c == "add_inline_comment:1001"),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|c| c == "add_inline_reply:1001"),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|c| c.starts_with("resolve_comment:")),
        "{calls:?}"
    );
    assert!(
        h.mock
            .page_body("1001")
            .unwrap()
            .contains("<p>team one</p><p><ac:inline-comment-marker"),
        "occurrence 2 is the one marked: {}",
        h.mock.page_body("1001").unwrap()
    );

    assert_eq!(
        h.comment_drafts("1001"),
        0,
        "posted drafts leave the sidecar"
    );
    let again = h.push().await;
    assert!(
        again.comments_added.is_empty(),
        "nothing is posted twice: {again:?}"
    );
    assert_eq!(h.status("1001"), PageState::Unchanged);
}

/// When somebody else edited the page too, the comment's version is not
/// adopted: that is a remote change for `pull` to merge.
#[tokio::test]
async fn data_center_does_not_adopt_a_version_with_other_changes() {
    let mut h = dc_with_page(COMMENTED);
    h.pull().await;
    h.mock
        .remote_edit("1001", &COMMENTED.replace("questions", "questions twice"));
    let file = h.read("Onboarding.md").replace(
        "first week checklist",
        "<!--c new Hm-->first week checklist<!--/c new-->",
    );
    h.write("Onboarding.md", &file);

    h.push().await;
    let base = h.ws.state().get_page("1001").unwrap().unwrap();
    assert_eq!(base.version, 1, "the base stays where it was");
    h.pull().await;
    assert!(
        h.read("Onboarding.md").contains("questions twice"),
        "pull brings the other edit"
    );
}

/// A broken draft stops the push with its line, before anything is uploaded.
#[tokio::test]
async fn a_malformed_draft_is_refused_with_its_line() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Teams", None, "<p>One.</p><p>Two.</p>");
    h.pull().await;
    h.write(
        "Teams.md",
        &h.read("Teams.md")
            .replace("Two.", "<!--c new-->Two.<!--/c new-->"),
    );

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
            .replace("<!--c new-->Two.<!--/c new-->", "<!--c new Why?-->Two."),
    );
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

/// A conflicted file carries no marks for existing threads — but keeps the
/// user's drafts — and gets its marks back once the conflict is gone.
#[tokio::test]
async fn a_conflicted_page_keeps_drafts_but_no_marks() {
    let mut h = Harness::new(Flavor::Cloud);
    let body = format!("<p>Shared.</p>{COMMENTED}");
    h.mock.seed_page("1001", "Doc", None, &body);
    let id = h.mock.seed_comment(
        "1001",
        "<p>Link the template?</p>",
        confed_api::CommentKind::Inline,
    );
    h.pull().await;

    let file = h.read("Doc.md").replace("Shared.", "Ours.").replace(
        "ask questions",
        "ask <!--c new Who?-->questions<!--/c new-->",
    );
    h.write("Doc.md", &file);
    h.mock
        .remote_edit("1001", &body.replace("Shared.", "Theirs."));
    h.pull().await;
    assert_eq!(h.status("1001"), PageState::Conflicted);

    let file = h.read("Doc.md");
    assert!(
        !file.contains(&format!("<!--c {id}")),
        "no marks in a conflicted file: {file}"
    );
    assert!(
        file.contains("<!--c new Who?-->"),
        "the draft is kept: {file}"
    );

    // Resolve by hand: the next pull places the marks again.
    let resolved = confed_core::merge::has_conflict_markers(&file);
    assert!(resolved, "sanity: the file had conflict hunks");
    let fixed: String = file
        .lines()
        .filter(|l| {
            !l.starts_with("<<<<<<<")
                && !l.starts_with("|||||||")
                && !l.starts_with("=======")
                && !l.starts_with(">>>>>>>")
        })
        .filter(|l| *l != "Shared." && *l != "Theirs.")
        .map(|l| format!("{l}\n"))
        .collect();
    h.write("Doc.md", &fixed);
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
    let file = h.read("Doc.md");
    assert!(
        file.contains(&format!("<!--c {id} ")),
        "marks are back: {file}"
    );
    assert!(file.contains("<!--c new Who?-->"), "{file}");
}

// A comment whose marker sits in a block kept as raw storage is listed in the
// sidecar but never marked in the body: the fence must stay byte-identical
// to the server's markup, and a reset must leave the tree clean.
both_flavors!(
    a_comment_inside_a_raw_block_never_marks_the_fence,
    |mut h: Harness| async move {
        let storage = "<p>Intro.</p><ac:structured-macro ac:name=\"mystery\"><ac:parameter ac:name=\"x\">(<ac:inline-comment-marker ac:ref=\"marker-1\">first week checklist</ac:inline-comment-marker>)</ac:parameter></ac:structured-macro>";
        h.mock.seed_page("1001", "Raw", None, storage);
        h.mock.seed_comment(
            "1001",
            "<p>Link the template?</p>",
            confed_api::CommentKind::Inline,
        );
        h.pull().await;

        let file = h.read("Raw.md");
        assert!(
            file.contains("```confluence"),
            "the macro is kept raw: {file}"
        );
        assert!(
            !file.contains("<!--c"),
            "no mark inside the raw block: {file}"
        );
        assert_eq!(h.status("1001"), PageState::Unchanged);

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
            assert_eq!(h.read("Raw.md"), file, "a reset converges");
            assert_eq!(
                h.status("1001"),
                PageState::Unchanged,
                "a reset leaves the page clean"
            );
        }
    }
);

// What `diff` compares the file against — the base, re-rendered — equals
// the body read from disk, for a page whose comments start a list item and
// span markers split across `<code>`.
both_flavors!(
    the_base_and_the_file_agree_with_marks_present,
    |mut h: Harness| async move {
        let storage = "<ol><li><ac:inline-comment-marker ac:ref=\"marker-1\">first week checklist</ac:inline-comment-marker>: <strong>not set</strong></li></ol><p>See <ac:inline-comment-marker ac:ref=\"marker-1\">(</ac:inline-comment-marker><code><ac:inline-comment-marker ac:ref=\"marker-1\">init time</ac:inline-comment-marker></code>) here.</p>";
        h.mock.seed_page("1001", "Split", None, storage);
        h.mock.seed_comment(
            "1001",
            "<p>Link the template?</p>",
            confed_api::CommentKind::Inline,
        );
        h.pull().await;
        assert_eq!(h.status("1001"), PageState::Unchanged);

        let record = h.ws.state().get_page("1001").unwrap().unwrap();
        let on_disk =
            confed_core::frontmatter::parse(&h.read(&record.local_path), &record.local_path)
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
            h.read(&record.local_path).matches("<!--c").count(),
            2,
            "one mark per block"
        );
    }
);

// ------------------------------------------ drafts at a paragraph's start ----

/// Write a `new` mark the way `confed comment add --anchor` does: at the
/// anchor's offset in the stripped body, then rendered through the mark layer.
fn add_draft(h: &Harness, file: &str, anchor: &str, note: &str) {
    let content = h.read(file);
    let mut parsed = confed_core::frontmatter::parse(&content, file).unwrap();
    let start = parsed
        .body
        .find(anchor)
        .unwrap_or_else(|| panic!("{anchor:?} not in {file}"));
    let line = parsed.body[..start].matches('\n').count() + 1;
    parsed.marks.push(confed_converter::Mark {
        id: confed_converter::MarkId::New,
        start,
        end: Some(start + anchor.len()),
        text: anchor.to_string(),
        note: note.to_string(),
        line,
    });
    h.write(file, &parsed.render().unwrap());
}

/// The anchor in the storage the comment wrapped.
fn wrapped_text(storage: &str) -> String {
    let open = storage.find("<ac:inline-comment-marker").expect("a marker");
    let inner = &storage[open..];
    let start = inner.find('>').unwrap() + 1;
    let end = inner.find("</ac:inline-comment-marker>").unwrap();
    inner[start..end].to_string()
}

/// A comment on the start of a paragraph, the whole paragraph, or text right
/// after inline markup is posted on exactly the text asked for, and every
/// report of it says so — even where the mark itself has to sit a character
/// in so the paragraph stays a paragraph.
#[tokio::test]
async fn drafts_at_a_paragraph_start_mean_the_whole_anchor() {
    struct Case {
        storage: &'static str,
        anchor: &'static str,
        /// What the mark looks like in the file.
        in_file: &'static str,
    }
    let cases = [
        // ASCII and multibyte, at the start of a paragraph but not all of it.
        Case {
            storage: "<p>Welcome to the team.</p>",
            anchor: "Welcome",
            in_file: "W<!--c new t-->elcome<!--/c new--> to the team.",
        },
        Case {
            storage: "<p>Фраза 1.</p><p>Фраза 2.</p><p>Фраза 3.</p>",
            anchor: "Фраза 2",
            in_file: "Ф<!--c new t-->раза 2<!--/c new-->.",
        },
        // The whole paragraph.
        Case {
            storage: "<p>Фраза 1.</p><p>Фраза 2.</p><p>Фраза 3.</p>",
            anchor: "Фраза 2.",
            in_file: "Ф<!--c new t-->раза 2.<!--/c new-->",
        },
        Case {
            storage: "<p>One line.</p>",
            anchor: "One line.",
            in_file: "O<!--c new t-->ne line.<!--/c new-->",
        },
        // Right after inline markup, and inside it at the paragraph's start.
        Case {
            storage: "<p><strong>bold</strong>text</p>",
            anchor: "text",
            in_file: "**bold**<!--c new t-->text<!--/c new-->",
        },
        Case {
            storage: "<p><strong>bold</strong>text</p>",
            anchor: "bold",
            in_file: "**b<!--c new t-->old**<!--/c new-->text",
        },
    ];
    for flavor in [Flavor::Cloud, Flavor::DataCenter] {
        for case in &cases {
            let mut h = Harness::new(flavor);
            h.mock.seed_page("1001", "Page", None, case.storage);
            h.pull().await;
            let md_anchor = if case.anchor == "bold" {
                "**bold**"
            } else {
                case.anchor
            };
            add_draft(&h, "Page.md", md_anchor, "t");
            let file = h.read("Page.md");
            assert!(
                file.contains(case.in_file),
                "{flavor} {:?}: {file}",
                case.anchor
            );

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
            assert!(
                plan.comment_ops
                    .iter()
                    .any(|op| op.contains(&format!("add inline comment on \"{}\"", case.anchor))),
                "{flavor}: the dry run names {:?}: {:?}",
                case.anchor,
                plan.comment_ops
            );

            let outcome = h.push().await;
            assert_eq!(
                outcome.comments_added.len(),
                1,
                "{flavor} {:?}",
                case.anchor
            );
            let posted = h.ws.state().page_comments("1001").unwrap();
            let anchor: confed_api::InlineAnchor =
                serde_json::from_str(posted.last().unwrap().anchor.as_deref().unwrap()).unwrap();
            assert_eq!(anchor.text, case.anchor, "{flavor}: the selection posted");
            assert_eq!(
                wrapped_text(&h.mock.page_body("1001").unwrap()),
                case.anchor,
                "{flavor}: the text the server wrapped"
            );
            assert_eq!(
                h.status("1001"),
                PageState::Unchanged,
                "{flavor} {:?}",
                case.anchor
            );
        }
    }
}

/// A sidecar draft is listed as the inline comment it is, with its anchor and
/// occurrence; a reply as a reply.
#[tokio::test]
async fn the_dry_run_describes_sidecar_drafts() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock
        .seed_page("1001", "Page", None, "<p>Фраза 2. Фраза 2.</p>");
    let root = h
        .mock
        .seed_comment("1001", "<p>Root.</p>", confed_api::CommentKind::Footer);
    h.pull().await;
    let mut sidecar = h.read(".Page/comments.md");
    sidecar.push_str(&format!(
        "\n<!-- confed:new anchor=\"Фраза 2.\" occurrence=2 -->\nt\n\
         \n<!-- confed:new reply-to={root} -->\nОк.\n"
    ));
    h.write(".Page/comments.md", &sidecar);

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
    assert!(
        plan.comment_ops.contains(
            &"1001: add inline comment on \"Фраза 2.\", occurrence 2 (comments.md)".to_string()
        ),
        "{:?}",
        plan.comment_ops
    );
    assert!(
        plan.comment_ops
            .contains(&format!("1001: reply to {root} (3 chars)")),
        "{:?}",
        plan.comment_ops
    );
}

/// A page fetch found but pull has not written yet is reported under the path
/// pull will give it, not an empty one.
#[tokio::test]
async fn a_new_remote_page_has_its_future_path_in_status() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Parent", None, "<p>p</p>");
    h.pull().await;
    h.mock
        .seed_page("1002", "CH-200.7", Some("1001"), "<p>new</p>");
    h.engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .unwrap();

    let status = worktree::scan(&h.ws).unwrap();
    let page = status.find("1002").expect("listed");
    assert_eq!(page.state, PageState::RemoteNew);
    assert_eq!(page.path, "Parent/CH-200.7.md");
}

/// A page deleted on the server before it was ever pulled is not "deleted"
/// locally: there was never a file.
#[tokio::test]
async fn an_unpulled_page_deleted_on_the_server_is_not_reported() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Kept", None, "<p>k</p>");
    h.pull().await;
    h.mock.seed_page("1002", "Short-lived", None, "<p>s</p>");
    h.engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .unwrap();
    h.mock.delete_page_directly("1002");
    let outcome = h.pull().await;
    assert!(outcome.deleted.is_empty(), "{:?}", outcome.deleted);
}

/// A posted comment can be edited and deleted from confed; the sidecar and
/// the mark layer follow.
#[tokio::test]
async fn comments_are_edited_and_deleted_on_the_server() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
    let id = h.mock.seed_comment(
        "1001",
        "<p>Link the template?</p>",
        confed_api::CommentKind::Inline,
    );
    h.pull().await;
    assert!(h
        .read("Onboarding.md")
        .contains(&format!("<!--c {id} Alice Ng: Link the template?")));

    h.engine
        .edit_comment(&mut h.ws, &id.0, "Link the **new** template?")
        .await
        .unwrap();
    assert!(h.mock.calls().contains(&format!("update_comment:{id}")));
    let listed = h
        .engine
        .client()
        .list_comments(&confed_api::PageId::new("1001"))
        .await
        .unwrap();
    assert!(
        listed[0].body_storage.contains("<strong>new</strong>"),
        "{:?}",
        listed[0]
    );
    assert!(h
        .read(".Onboarding/comments.md")
        .contains("Link the **new** template?"));
    assert!(
        h.read("Onboarding.md")
            .contains("Link the **new** template?"),
        "the preview follows"
    );

    // A reply, known locally, goes with its thread and is reported.
    let reply = h
        .engine
        .client()
        .add_inline_reply(&confed_api::PageId::new("1001"), &id, "<p>ok</p>")
        .await
        .unwrap();
    h.ws.state()
        .upsert_comment(&confed_core::state::CommentRecord {
            comment_id: reply.id.0.clone(),
            page_id: "1001".into(),
            parent_comment_id: Some(id.0.clone()),
            kind: "inline".into(),
            author: None,
            created_at: None,
            body_storage: Some("<p>ok</p>".into()),
            body_markdown: "ok".into(),
            resolved: false,
            anchor: None,
            synced_at: None,
        })
        .unwrap();
    let replies = h.engine.delete_comment(&mut h.ws, &id.0).await.unwrap();
    assert_eq!(replies, vec![reply.id.0.clone()]);
    assert!(h.ws.state().page_comments("1001").unwrap().is_empty());
    assert!(h.mock.calls().contains(&format!("delete_comment:{id}")));
    assert!(
        !h.read("Onboarding.md").contains("<!--c"),
        "its mark leaves the body"
    );
    assert!(!h.read(".Onboarding/comments.md").contains("template"));
    assert_eq!(h.status("1001"), PageState::Unchanged);
    // Data Center leaves the marker in the page; it is now an orphan.
    let orphans = confed_core::sync::orphan_markers(&h.ws, "1001").unwrap();
    assert_eq!(
        orphans,
        vec![("marker-1".to_string(), "first week checklist".to_string())]
    );

    // prune-markers takes it out, keeping the text, as one new version.
    let dry = h
        .engine
        .prune_markers(&mut h.ws, "1001", true, None)
        .await
        .unwrap();
    assert_eq!(dry, orphans);
    assert!(
        h.mock.page_body("1001").unwrap().contains("marker-1"),
        "a dry run changes nothing"
    );
    let version = h.mock.page_version("1001").unwrap();
    let pruned = h
        .engine
        .prune_markers(&mut h.ws, "1001", false, None)
        .await
        .unwrap();
    assert_eq!(pruned, orphans);
    let body = h.mock.page_body("1001").unwrap();
    assert!(
        !body.contains("inline-comment-marker") && body.contains("first week checklist"),
        "{body}"
    );
    assert_eq!(h.mock.page_version("1001"), Some(version + 1));
    assert!(confed_core::sync::orphan_markers(&h.ws, "1001")
        .unwrap()
        .is_empty());
    assert_eq!(h.status("1001"), PageState::Unchanged);

    let err = h.engine.delete_comment(&mut h.ws, "999").await.unwrap_err();
    assert_eq!(err.exit_code(), confed_core::error::ExitCode::NotFound);
}

/// Comment work on a page that was deleted on the server fails for that page
/// with a message that says so, keeps the drafts, and lets other pages through.
#[tokio::test]
async fn comment_work_on_a_page_deleted_on_the_server() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Gone", None, "<p>Gone soon.</p>");
    h.mock.seed_page("1002", "Kept", None, "<p>Still here.</p>");
    h.pull().await;
    for page in ["Gone", "Kept"] {
        let path = format!(".{page}/comments.md");
        let existing = std::fs::read_to_string(h.path(&path)).unwrap_or_default();
        h.write(
            &path,
            &format!("{existing}\n<!-- confed:new -->\nA note.\n"),
        );
    }
    h.mock.delete_page_directly("1001");

    let outcome = h.push().await;
    assert_eq!(
        outcome.comments_added.len(),
        1,
        "the live page's comment is posted"
    );
    let failure = outcome
        .failed
        .iter()
        .find(|f| f.page_id == "1001")
        .expect("reported");
    assert!(
        failure.error.contains("no longer exists on the server"),
        "{}",
        failure.error
    );
    assert!(
        h.read(".Gone/comments.md").contains("A note."),
        "the draft is kept"
    );
}

/// Inline threads are one level deep on Data Center, as in its web UI: a reply
/// to a reply is posted to the thread's root. Page-comment threads nest.
#[tokio::test]
async fn a_reply_to_a_reply_goes_where_the_thread_allows() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
    let inline = h
        .mock
        .seed_comment("1001", "<p>Root.</p>", confed_api::CommentKind::Inline);
    let footer = h
        .mock
        .seed_comment("1001", "<p>Page root.</p>", confed_api::CommentKind::Footer);
    use confed_api::ConfluenceClient;
    let client = h.mock.clone();
    let page = confed_api::PageId::new("1001");
    let inline_reply = client
        .add_inline_reply(&page, &inline, "<p>r1</p>")
        .await
        .unwrap();
    let footer_reply = client
        .add_footer_comment(&page, "<p>f1</p>", Some(&footer))
        .await
        .unwrap();
    h.pull().await;
    // Pull refreshes comments of pages it writes; record the replies directly.
    for (reply, parent, kind) in [
        (&inline_reply, &inline, "inline"),
        (&footer_reply, &footer, "footer"),
    ] {
        h.ws.state()
            .upsert_comment(&confed_core::state::CommentRecord {
                comment_id: reply.id.0.clone(),
                page_id: "1001".into(),
                parent_comment_id: Some(parent.0.clone()),
                kind: kind.into(),
                author: None,
                created_at: None,
                body_storage: None,
                body_markdown: "r".into(),
                resolved: false,
                anchor: None,
                synced_at: None,
            })
            .unwrap();
    }

    let sidecar = h.read(".Onboarding/comments.md");
    h.write(
        ".Onboarding/comments.md",
        &format!(
            "{sidecar}\n<!-- confed:new reply-to={} -->\nOn the inline reply.\n\
             \n<!-- confed:new reply-to={} -->\nOn the page reply.\n",
            inline_reply.id, footer_reply.id
        ),
    );
    let outcome = h.push().await;
    assert_eq!(outcome.replies_added.len(), 2, "{outcome:?}");

    let all = client.list_comments(&page).await.unwrap();
    let parent_of = |id: &str| {
        all.iter()
            .find(|c| c.id.0 == id)
            .and_then(|c| c.parent_comment_id.clone())
            .unwrap()
    };
    assert_eq!(
        parent_of(&outcome.replies_added[0]),
        inline,
        "inline: to the thread root"
    );
    assert_eq!(
        parent_of(&outcome.replies_added[1]),
        footer_reply.id,
        "page thread: nested"
    );
}

/// A page file confed no longer tracks, whose page is gone from the server,
/// still has its comment drafts reported — not silently dropped.
#[tokio::test]
async fn comment_work_on_an_untracked_page_is_reported() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Probe", None, "<p>Probe.</p>");
    h.mock.seed_page("1002", "Kept", None, "<p>Kept.</p>");
    h.pull().await;
    for page in ["Probe", "Kept"] {
        let path = format!(".{page}/comments.md");
        let existing = std::fs::read_to_string(h.path(&path)).unwrap_or_default();
        h.write(
            &path,
            &format!("{existing}\n<!-- confed:new -->\nA note.\n"),
        );
    }
    // As after `confed rm --push` with the file put back: no base record, and
    // no page on the server.
    h.ws.state().delete_page("1001").unwrap();
    h.mock.delete_page_directly("1001");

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
    assert!(
        plan.comment_ops.iter().any(|op| op.starts_with("1001:")),
        "the dry run lists it"
    );
    let outcome = h.push().await;
    assert_eq!(
        outcome.comments_added.len(),
        1,
        "the tracked page's comment goes out"
    );
    let failure = outcome
        .failed
        .iter()
        .find(|f| f.page_id == "1001")
        .expect("reported, not dropped");
    assert!(
        failure.error.contains("no longer exists"),
        "{}",
        failure.error
    );
    assert!(h.read(".Probe/comments.md").contains("A note."), "kept");
}

/// What the `comment … --push` shortcuts send: that page's comment work, and
/// nothing else — not its body edit, not another page's drafts.
#[tokio::test]
async fn a_comment_push_sends_only_that_pages_comments() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Mine", None, "<p>Mine.</p>");
    h.mock.seed_page("1002", "Other", None, "<p>Other.</p>");
    h.pull().await;
    h.edit_body("Mine.md", "\nAn unpushed edit.\n");
    h.edit_body("Other.md", "\nAnother unpushed edit.\n");
    for page in ["Mine", "Other"] {
        let path = format!(".{page}/comments.md");
        let existing = std::fs::read_to_string(h.path(&path)).unwrap_or_default();
        h.write(
            &path,
            &format!("{existing}\n<!-- confed:new -->\nOn {page}.\n"),
        );
    }

    let opts = PushOptions {
        scope: vec!["1001".into()],
        with_comments: true,
        comments_only: true,
        ..Default::default()
    };
    let plan = h.engine.plan_push(&h.ws, &opts).unwrap();
    assert!(plan.ops.is_empty(), "no page work: {:?}", plan.ops);
    assert!(
        plan.comment_ops.iter().all(|op| op.starts_with("1001:")),
        "{:?}",
        plan.comment_ops
    );

    let outcome = h.engine.push(&mut h.ws, &opts).await.unwrap();
    assert_eq!(outcome.comments_added.len(), 1);
    assert!(
        outcome.pushed.is_empty(),
        "no page body was uploaded: {:?}",
        outcome.pushed
    );
    assert!(
        h.mock.calls().iter().all(|c| !c.starts_with("update_page")),
        "{:?}",
        h.mock.calls()
    );
    assert_eq!(
        h.status("1001"),
        PageState::Modified,
        "the edit is still local"
    );
    assert!(
        h.read(".Other/comments.md").contains("On Other."),
        "the other draft waits"
    );
}

/// A page deleted on the server that still has unsent comment drafts: the dry
/// run reports it as the push would, pull keeps it until told, `--force`
/// drops it and says so, and the emptied folder goes with it.
#[tokio::test]
async fn unsent_drafts_on_a_page_deleted_on_the_server() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Parent", None, "<p>p</p>");
    h.mock
        .seed_page("1002", "Probe", Some("1001"), "<p>Probe.</p>");
    h.pull().await;
    let sidecar = "Parent/.Probe/comments.md";
    let existing = std::fs::read_to_string(h.path(sidecar)).unwrap_or_default();
    h.write(
        sidecar,
        &format!("{existing}\n<!-- confed:new -->\nUnsent.\n"),
    );
    h.mock.delete_page_directly("1002");
    h.engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .unwrap();

    // 1. The dry run says what the push will.
    let dry = h
        .engine
        .push(
            &mut h.ws,
            &PushOptions {
                dry_run: true,
                with_comments: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let failure = dry
        .failed
        .iter()
        .find(|f| f.page_id == "1002")
        .expect("in the dry run");
    assert!(
        failure.error.contains("no longer exists"),
        "{}",
        failure.error
    );
    assert!(
        dry.comments_pending
            .iter()
            .all(|op| !op.starts_with("1002:")),
        "{:?}",
        dry.comments_pending
    );

    // 2. Pull keeps the page and its draft, and says why.
    let err = h
        .engine
        .pull(&mut h.ws, &PullOptions::everything())
        .await
        .unwrap_err();
    assert_eq!(
        err.exit_code(),
        confed_core::error::ExitCode::State,
        "{err}"
    );
    assert!(h.path("Parent/Probe.md").exists());
    assert!(h.read(sidecar).contains("Unsent."));

    // --force drops it, lists it as discarded, and the empty folder goes.
    let outcome = h
        .engine
        .pull(
            &mut h.ws,
            &PullOptions {
                force: true,
                ..PullOptions::everything()
            },
        )
        .await
        .unwrap();
    assert!(
        outcome.discarded.iter().any(|d| d.page_id == "1002"),
        "{:?}",
        outcome.discarded
    );
    assert!(!h.path("Parent/Probe.md").exists());
    assert!(
        !h.path("Parent").exists(),
        "the emptied children folder is removed"
    );
    assert!(h.path("Parent.md").exists());
}

/// A comment's mentions and page links are written in Markdown and arrive as
/// the real elements: `[@Name](user:<key>)` and `[Title](Page.md)`.
#[tokio::test]
async fn comment_bodies_carry_mentions_and_page_links() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Test", None, "<p>Фраза 3.</p>");
    h.mock.seed_page("1002", "Glossary", None, "<p>g</p>");
    h.pull().await;
    let sidecar = ".Test/comments.md";
    let existing = std::fs::read_to_string(h.path(sidecar)).unwrap_or_default();
    h.write(
        sidecar,
        &format!(
            "{existing}\n<!-- confed:new anchor=\"Фраза 3.\" -->\n\
             [@Danny](user:8a8b81), see [Glossary](Glossary.md).\n"
        ),
    );
    let outcome = h.push().await;
    assert_eq!(outcome.comments_added.len(), 1, "{outcome:?}");
    use confed_api::ConfluenceClient;
    let posted = h
        .mock
        .list_comments(&confed_api::PageId::new("1001"))
        .await
        .unwrap();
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

/// Page links: Data Center resolves them by title only, and Cloud drops the
/// id of a link written by id (it stores the `<ri:page />` that is left, a
/// link to nothing). A link read from storage becomes a relative `.md` link;
/// written back — from an edited paragraph or a comment — it carries the
/// server's title on both (not the file name, which is sanitized).
#[tokio::test]
async fn page_links_are_written_the_way_each_server_reads_them() {
    let target_title = "Модель: Разделы (с учетом всех примечаний)";
    for flavor in [Flavor::DataCenter, Flavor::Cloud] {
        let mut h = Harness::new(flavor);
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
        h.pull().await;
        let target_file = h.ws.state().get_page("1002").unwrap().unwrap().local_path;
        assert_ne!(
            target_file,
            format!("{target_title}.md"),
            "the file name is sanitized"
        );
        let source = h.read("Source.md");
        assert!(
            source.contains(&format!("({target_file})"))
                || source.contains(&format!("(<{target_file}>)")),
            "{flavor}: a relative link to the local file: {source}"
        );
        assert_eq!(
            h.status("1001"),
            PageState::Unchanged,
            "{flavor}: no phantom change"
        );

        // Edit the paragraph with the link; it is regenerated on push.
        h.write("Source.md", &source.replace(" first.", " before anything."));
        let sidecar = ".Source/comments.md";
        let existing = std::fs::read_to_string(h.path(sidecar)).unwrap_or_default();
        h.write(
            sidecar,
            &format!("{existing}\n<!-- confed:new -->\nAlso [the model](<{target_file}>).\n"),
        );
        h.push().await;

        let body = h.mock.page_body("1001").unwrap();
        use confed_api::ConfluenceClient;
        let comment = h
            .mock
            .list_comments(&confed_api::PageId::new("1001"))
            .await
            .unwrap();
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

/// `--dry-run --show-storage` shows what each page body and comment would be
/// sent as, built as the push builds it, and sends nothing.
#[tokio::test]
async fn a_dry_run_can_show_the_storage_it_would_send() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1002", "Glossary", None, "<p>g</p>");
    h.mock.seed_page("1001", "Source", None, "<p>Text.</p>");
    h.pull().await;
    h.edit_body("Source.md", "\nSee [Glossary](Glossary.md).\n");
    let sidecar = ".Source/comments.md";
    let existing = std::fs::read_to_string(h.path(sidecar)).unwrap_or_default();
    h.write(
        sidecar,
        &format!("{existing}\n<!-- confed:new anchor=\"Text.\" -->\nOn [Glossary](Glossary.md).\n"),
    );

    let outcome = h
        .engine
        .push(
            &mut h.ws,
            &PushOptions {
                dry_run: true,
                show_storage: true,
                with_comments: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let page = outcome
        .storage
        .iter()
        .find(|p| p.what == "page")
        .expect("the page body");
    assert!(
        page.storage
            .contains(r#"<ri:page ri:content-title="Glossary" />"#),
        "{}",
        page.storage
    );
    let comment = outcome
        .storage
        .iter()
        .find(|p| p.what.starts_with("inline comment"))
        .expect("the comment");
    assert!(
        comment.storage.contains(r#"ri:content-title="Glossary""#),
        "{}",
        comment.storage
    );
    assert!(
        h.mock.mutating_calls().is_empty(),
        "{:?}",
        h.mock.mutating_calls()
    );
}

// ------------------------------------- comments that change on their own ----
//
// Adding, editing or deleting a comment leaves its page's version alone, so
// the page listing fetch works from cannot show it.

use confed_api::CommentKind;
use confed_core::sync::COMMENTS_CHECKED_AT_KEY;

/// How many times a page's comments were asked of the server.
fn comment_reads(h: &Harness, page_id: &str) -> usize {
    h.mock
        .comment_listings()
        .iter()
        .filter(|p| *p == page_id)
        .count()
}

/// The pages a pull reports as updated for their comments alone.
fn comment_updates(outcome: &confed_core::sync::PullOutcome) -> Vec<&str> {
    outcome
        .updated
        .iter()
        .filter(|p| p.ops == ["comments"])
        .map(|p| {
            assert_eq!(
                p.from_version, p.to_version,
                "the page itself did not change: {p:?}"
            );
            p.page_id.as_str()
        })
        .collect()
}

/// Set the mark a fetch asks for comment changes from, as if the last one
/// had run this long ago.
fn last_checked_minutes_ago(h: &Harness, minutes: i64) {
    let then = chrono::Utc::now() - chrono::Duration::minutes(minutes);
    h.ws.state()
        .set_meta(
            COMMENTS_CHECKED_AT_KEY,
            &then.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        )
        .unwrap();
}

// The report: a footer comment edited in the browser, on a page nobody
// touched, has to reach the workspace on a plain pull.
both_flavors!(
    an_edited_footer_comment_reaches_the_workspace,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.mock.seed_page("1002", "Quiet", None, "<p>Body.</p>");
        let id = h
            .mock
            .seed_comment("1001", "<p>Фраза 1.</p>", CommentKind::Footer);
        h.mock
            .seed_comment("1002", "<p>Nobody edits this one.</p>", CommentKind::Footer);
        h.pull().await;
        assert!(h.read(".Discussed/comments.md").contains("Фраза 1."));

        // Time passes; then the comment is edited. The page stays at its version.
        h.mock.age_comments(24 * 60);
        last_checked_minutes_ago(&h, 3 * 60);
        h.mock.edit_comment_directly(&id, "<p>Фраза 2, edited.</p>");
        assert_eq!(h.mock.page_version("1001"), Some(1));
        let quiet_reads = comment_reads(&h, "1002");

        let outcome = h.pull().await;
        assert_eq!(comment_updates(&outcome), ["1001"], "{outcome:?}");
        assert_eq!(outcome.updated.len(), 1, "and nothing else: {outcome:?}");
        assert!(outcome.warnings.is_empty(), "{outcome:?}");
        let sidecar = h.read(".Discussed/comments.md");
        assert!(sidecar.contains("Фраза 2, edited."), "{sidecar}");
        assert!(!sidecar.contains("Фраза 1."), "{sidecar}");
        assert_eq!(
            h.status("1001"),
            PageState::Unchanged,
            "a comment is not a page edit"
        );
        assert_eq!(
            comment_reads(&h, "1002"),
            quiet_reads,
            "only the commented page is read again"
        );

        // Nothing changed since: nothing is reported, and nothing rewritten.
        let written = std::fs::metadata(h.path(".Discussed/comments.md"))
            .unwrap()
            .modified()
            .unwrap();
        let again = h.pull().await;
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(
            std::fs::metadata(h.path(".Discussed/comments.md"))
                .unwrap()
                .modified()
                .unwrap(),
            written,
            "an unchanged sidecar is left alone"
        );
    }
);

// The same for an inline comment: the sidecar and the mark in the body follow.
both_flavors!(
    an_edited_inline_comment_reaches_the_workspace,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
        let id = h
            .mock
            .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
        h.pull().await;
        assert!(h
            .read("Onboarding.md")
            .contains(&format!("<!--c {id} Alice Ng: Link the template?")));

        h.mock.age_comments(24 * 60);
        h.mock
            .edit_comment_directly(&id, "<p>Link the new template?</p>");
        let outcome = h.pull().await;

        assert_eq!(comment_updates(&outcome), ["1001"], "{outcome:?}");
        assert!(h
            .read(".Onboarding/comments.md")
            .contains("Link the new template?"));
        let file = h.read("Onboarding.md");
        assert!(
            file.contains(&format!(
                "<!--c {id} Alice Ng: Link the new template?-->first week checklist"
            )),
            "the preview in the body follows: {file}"
        );
        assert_eq!(h.status("1001"), PageState::Unchanged);
        assert!(h.pull().await.is_empty(), "and then it is settled");
    }
);

// A comment added to a page that did not change is found the same way.
both_flavors!(
    a_new_comment_on_an_unchanged_page_is_pulled,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.pull().await;
        assert!(
            !h.path(".Discussed/comments.md").exists(),
            "no comments, no sidecar"
        );

        h.mock
            .seed_comment("1001", "<p>First to comment.</p>", CommentKind::Footer);
        let outcome = h.pull().await;
        assert_eq!(comment_updates(&outcome), ["1001"], "{outcome:?}");
        assert!(h
            .read(".Discussed/comments.md")
            .contains("First to comment."));
    }
);

/// A pull with nothing new on the server asks for no page's comments: the
/// search is the only request the check costs.
#[tokio::test]
async fn a_quiet_pull_reads_no_comments() {
    let mut h = Harness::new(Flavor::DataCenter);
    for i in 1..=3 {
        h.mock.seed_page(
            &format!("100{i}"),
            &format!("Page {i}"),
            None,
            "<p>Body.</p>",
        );
        h.mock
            .seed_comment(&format!("100{i}"), "<p>Settled.</p>", CommentKind::Footer);
    }
    h.pull().await;
    h.mock.age_comments(24 * 60);

    let before = h.mock.comment_listings().len();
    let outcome = h.pull().await;
    assert!(outcome.is_empty(), "{outcome:?}");
    assert_eq!(
        h.mock.comment_listings().len(),
        before,
        "{:?}",
        h.mock.comment_listings()
    );
}

/// The search reaches back to the last check, however long ago that was, and
/// not much further.
#[tokio::test]
async fn the_comment_check_covers_everything_since_the_last_one() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await;

    // Edited two days ago, by a workspace that last looked three days ago.
    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    h.mock.age_comments(2 * 24 * 60);
    last_checked_minutes_ago(&h, 3 * 24 * 60);
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.comments_refreshed, 1, "{outcome:?}");
    assert_eq!(outcome.comments_changed, ["1001"], "{outcome:?}");
    assert_eq!(outcome.fetched, 0, "the page body was not downloaded again");

    // The check moved the mark to now: the old edit is not asked about again.
    let reads = comment_reads(&h, "1001");
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.comments_refreshed, 0, "{outcome:?}");
    assert_eq!(comment_reads(&h, "1001"), reads);
}

/// A workspace that has never checked — one written by an older confed — reads
/// every page's comments once, since nothing says how old they are.
#[tokio::test]
async fn a_workspace_from_before_the_check_reads_every_pages_comments_once() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock.seed_page("1002", "Quiet", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await;

    // Edited long ago, as far as any search window goes.
    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    h.mock.age_comments(400 * 24 * 60);
    h.ws.state().delete_meta(COMMENTS_CHECKED_AT_KEY).unwrap();

    let outcome = h.pull().await;
    assert_eq!(comment_updates(&outcome), ["1001"], "{outcome:?}");
    assert!(h.read(".Discussed/comments.md").contains("After."));
    assert!(h
        .ws
        .state()
        .get_meta(COMMENTS_CHECKED_AT_KEY)
        .unwrap()
        .is_some());

    let reads = h.mock.comment_listings().len();
    h.pull().await;
    assert_eq!(h.mock.comment_listings().len(), reads, "once is enough");
}

/// A search that cannot answer must not read as "nothing changed": the pull
/// says so, and the next check still covers the gap.
#[tokio::test]
async fn a_failed_comment_check_is_reported_and_made_up_for() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await;
    last_checked_minutes_ago(&h, 60);
    let mark = h.ws.state().get_meta(COMMENTS_CHECKED_AT_KEY).unwrap();

    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    h.mock.age_comments(30);
    h.mock.break_comment_search(true);
    let outcome = h.pull().await;
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert!(
        outcome.warnings[0].contains("which comments changed"),
        "{outcome:?}"
    );
    assert!(
        outcome.warnings[0].contains("search is unavailable"),
        "{outcome:?}"
    );
    assert!(h.read(".Discussed/comments.md").contains("Before."));
    assert_eq!(
        h.ws.state().get_meta(COMMENTS_CHECKED_AT_KEY).unwrap(),
        mark,
        "the mark stays"
    );

    h.mock.break_comment_search(false);
    let outcome = h.pull().await;
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(comment_updates(&outcome), ["1001"], "{outcome:?}");
    assert!(h.read(".Discussed/comments.md").contains("After."));
}

/// More changes than the search will list means any page may have some.
#[tokio::test]
async fn too_many_comment_changes_to_list_means_reading_them_all() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock.seed_page("1002", "Quiet", None, "<p>Body.</p>");
    h.pull().await;
    h.mock.age_comments(24 * 60);

    h.mock.overflow_comment_search(true);
    let before = h.mock.comment_listings().len();
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.comments_refreshed, 2, "{outcome:?}");
    assert_eq!(h.mock.comment_listings().len(), before + 2);
    assert!(outcome.comment_check_failed.is_none());
}

// Naming a page reads its comments whatever the search says — which is also
// what sees a deletion, since a deleted comment is in no search result.
both_flavors!(
    a_named_page_has_its_comments_read_again,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Body.</p>");
        let gone = h
            .mock
            .seed_comment("1001", "<p>Deleted soon.</p>", CommentKind::Footer);
        h.mock
            .seed_comment("1001", "<p>Stays.</p>", CommentKind::Footer);
        h.pull().await;
        h.mock.age_comments(24 * 60);
        h.mock.delete_comment_directly(&gone);
        // Even with the search out of order.
        h.mock.break_comment_search(true);

        let other_reads = comment_reads(&h, "1002");
        for scope in ["1001", "Discussed.md"] {
            let reads = comment_reads(&h, "1001");
            let outcome = h
                .engine
                .pull(
                    &mut h.ws,
                    &PullOptions {
                        scope: vec![scope.to_string()],
                        ..PullOptions::everything()
                    },
                )
                .await
                .expect("pull");
            assert_eq!(
                comment_reads(&h, "1001"),
                reads + 1,
                "{scope}: read once more"
            );
            if scope == "1001" {
                assert_eq!(comment_updates(&outcome), ["1001"], "{outcome:?}");
            }
        }
        let sidecar = h.read(".Discussed/comments.md");
        assert!(!sidecar.contains("Deleted soon."), "{sidecar}");
        assert!(sidecar.contains("Stays."), "{sidecar}");
        assert_eq!(
            comment_reads(&h, "1002"),
            other_reads,
            "a page not named is not read"
        );
    }
);

/// `--force` and `--reset` read every page's comments again.
#[tokio::test]
async fn force_and_reset_read_comments_whatever_the_page_version() {
    for reset in [false, true] {
        let mut h = Harness::new(Flavor::DataCenter);
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        let only = h
            .mock
            .seed_comment("1001", "<p>The only comment.</p>", CommentKind::Footer);
        h.pull().await;
        h.mock.age_comments(24 * 60);
        h.mock.delete_comment_directly(&only);

        // A plain pull has no way to see the deletion.
        assert!(h.pull().await.is_empty());

        let opts = PullOptions {
            force: !reset,
            reset,
            ..PullOptions::everything()
        };
        let outcome = h.engine.pull(&mut h.ws, &opts).await.expect("pull");
        assert!(
            outcome.updated.iter().any(|p| p.page_id == "1001"),
            "reset={reset}: {outcome:?}"
        );
        let sidecar = h.read(".Discussed/comments.md");
        assert!(
            !sidecar.contains("The only comment."),
            "reset={reset}: {sidecar}"
        );
        assert!(
            sidecar.contains("No comments yet"),
            "reset={reset}: {sidecar}"
        );
        assert!(h.ws.state().page_comments("1001").unwrap().is_empty());
    }
}

/// A dry run says a page's comments would be updated, and leaves the file.
#[tokio::test]
async fn a_dry_run_reports_changed_comments_without_writing_them() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await;
    h.mock.edit_comment_directly(&id, "<p>After.</p>");

    let dry = h
        .engine
        .pull(
            &mut h.ws,
            &PullOptions {
                dry_run: true,
                ..PullOptions::everything()
            },
        )
        .await
        .expect("dry run");
    assert_eq!(comment_updates(&dry), ["1001"], "{dry:?}");
    assert!(
        h.read(".Discussed/comments.md").contains("Before."),
        "nothing was written"
    );

    // The fetch already happened; the state alone is enough to write from.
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
    assert_eq!(comment_updates(&outcome), ["1001"], "{outcome:?}");
    assert!(h.read(".Discussed/comments.md").contains("After."));
}

/// One page's comments can be read again on their own.
#[tokio::test]
async fn one_pages_comments_can_be_refreshed() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
    let inline = h
        .mock
        .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
    let footer = h
        .mock
        .seed_comment("1001", "<p>Reviewed.</p>", CommentKind::Footer);
    h.pull().await;
    let mut sidecar = h.read(".Onboarding/comments.md");
    sidecar.push_str("\n<!-- confed:new -->\nA draft of mine.\n");
    h.write(".Onboarding/comments.md", &sidecar);

    assert!(
        !h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap(),
        "nothing changed"
    );

    h.mock.delete_comment_directly(&inline);
    h.mock
        .edit_comment_directly(&footer, "<p>Reviewed twice.</p>");
    assert!(h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap());
    let sidecar = h.read(".Onboarding/comments.md");
    assert!(sidecar.contains("Reviewed twice."), "{sidecar}");
    assert!(!sidecar.contains("Link the template?"), "{sidecar}");
    assert!(
        sidecar.contains("A draft of mine."),
        "the draft is kept: {sidecar}"
    );
    assert!(
        !h.read("Onboarding.md").contains("<!--c"),
        "the deleted thread's mark is gone"
    );

    let err = h
        .engine
        .refresh_comments(&mut h.ws, "4040")
        .await
        .unwrap_err();
    assert_eq!(err.exit_code(), confed_core::error::ExitCode::NotFound);
}

/// Comments that cannot be read are not comments that are gone: the ones
/// already here stay, the failure is reported, and the next fetch asks again.
#[tokio::test]
async fn a_failed_comment_listing_keeps_the_comments_already_here() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await;

    // With the page itself changing…
    h.mock.break_comment_listing("1001", true);
    h.mock.remote_edit("1001", "<p>Body, edited.</p>");
    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(
        outcome.fetched, 1,
        "the page itself came through: {outcome:?}"
    );
    assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
    assert!(
        outcome.failed[0]
            .error
            .contains("comments could not be read"),
        "{outcome:?}"
    );
    assert_eq!(
        h.ws.state().page_comments("1001").unwrap()[0]
            .body_markdown
            .trim(),
        "Before."
    );

    // …and without: the read that is still owed fails again, and is still owed.
    h.mock.age_comments(24 * 60);
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
    assert_eq!(h.ws.state().page_comments("1001").unwrap().len(), 1);

    h.mock.break_comment_listing("1001", false);
    let outcome = h.pull().await;
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert!(h.read(".Discussed/comments.md").contains("After."));
    assert!(h.read("Discussed.md").contains("Body, edited."));
    assert!(h.ws.state().pending_fetches().unwrap().is_empty());
}

/// A read still owed for a page that has since been deleted is dropped, not
/// retried and failed on every fetch from then on.
#[tokio::test]
async fn nothing_stays_owed_for_a_page_that_is_gone() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await;

    h.mock.break_comment_listing("1001", true);
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.failed.len(), 1, "the read is owed: {outcome:?}");

    h.mock.delete_page_directly("1001");
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.deleted_on_remote, ["1001"]);
    assert!(outcome.failed.is_empty(), "{outcome:?}");
    assert!(h.ws.state().pending_fetches().unwrap().is_empty());
}

/// A state rebuilt from the cache gets the cache's comments, and then asks the
/// server what changed since the cache last knew — not for every page again.
#[tokio::test]
async fn comments_restored_from_the_cache_are_brought_up_to_date() {
    let mut h = Harness::new(Flavor::Cloud);
    for i in 1..=3 {
        h.mock.seed_page(
            &format!("100{i}"),
            &format!("Page {i}"),
            None,
            "<p>Body.</p>",
        );
    }
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await;
    h.mock.age_comments(24 * 60);

    let forget = |h: &Harness| {
        h.ws.state()
            .conn()
            .execute("DELETE FROM remote_pages", [])
            .unwrap();
        h.ws.state()
            .conn()
            .execute("DELETE FROM comments", [])
            .unwrap();
        h.ws.state().delete_meta(COMMENTS_CHECKED_AT_KEY).unwrap();
    };

    forget(&h);
    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    let before = h.mock.comment_listings().len();
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!((outcome.fetched, outcome.from_cache), (0, 3), "{outcome:?}");
    assert_eq!(outcome.comments_changed, ["1001"], "{outcome:?}");
    assert_eq!(
        h.mock.comment_listings().len(),
        before + 1,
        "only the page that changed"
    );
    assert_eq!(
        h.ws.state().page_comments("1001").unwrap()[0]
            .body_markdown
            .trim(),
        "After."
    );

    // A cache that does not say how current its comments are — one written
    // by an older confed — is not taken at its word.
    forget(&h);
    rusqlite::Connection::open(h.path(".pages.db"))
        .unwrap()
        .execute("DELETE FROM cache_meta", [])
        .unwrap();
    let before = h.mock.comment_listings().len();
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.from_cache, 3, "{outcome:?}");
    assert_eq!(
        h.mock.comment_listings().len(),
        before + 3,
        "every restored page is read"
    );
}

/// `fetch --page` reads the named page's comments, and leaves the space-wide
/// mark alone: it has not looked at the space.
#[tokio::test]
async fn fetching_a_named_page_reads_its_comments() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock.seed_page("1002", "Other", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await;
    last_checked_minutes_ago(&h, 60);
    let mark = h.ws.state().get_meta(COMMENTS_CHECKED_AT_KEY).unwrap();
    h.mock.delete_comment_directly(&id);

    let opts = confed_core::sync::FetchOptions {
        pages: vec!["1001".into()],
        ..Default::default()
    };
    let outcome = h.engine.fetch(&mut h.ws, &opts).await.expect("fetch");
    assert_eq!(outcome.comments_refreshed, 1, "{outcome:?}");
    assert_eq!(outcome.comments_changed, ["1001"], "{outcome:?}");
    assert_eq!(
        comment_reads(&h, "1002"),
        1,
        "the other page was read once, when first pulled"
    );
    assert_eq!(
        h.ws.state().get_meta(COMMENTS_CHECKED_AT_KEY).unwrap(),
        mark
    );
}

/// A resolve queued in the sidecar is unsent work, like a draft: a pull keeps
/// it — until the thread is resolved on the server, when nothing is left to do.
#[tokio::test]
async fn a_queued_resolve_survives_a_pull() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
    let id = h
        .mock
        .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
    h.pull().await;

    let request = format!("<!-- confed:resolve id={id} -->");
    let mut sidecar = h.read(".Onboarding/comments.md");
    sidecar.push_str(&format!("\n{request}\n"));
    h.write(".Onboarding/comments.md", &sidecar);

    let outcome = h.pull().await;
    assert!(
        outcome.is_empty(),
        "a request is not a change on the server: {outcome:?}"
    );
    assert!(
        h.read(".Onboarding/comments.md").contains(&request),
        "the request is kept"
    );
    assert_eq!(
        confed_core::sync::pending_comment_work(&h.ws, "Onboarding.md"),
        1
    );

    h.mock.resolve_seeded(&id);
    h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap();
    let sidecar = h.read(".Onboarding/comments.md");
    assert!(sidecar.contains("resolved=true"), "{sidecar}");
    assert!(
        !sidecar.contains(&request),
        "nothing left to resolve: {sidecar}"
    );
}

/// A sidecar holding nothing but drafts is local work too, and `--reset`
/// discards it like any other.
#[tokio::test]
async fn reset_discards_drafts_on_a_page_without_comments() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Quiet", None, "<p>Body.</p>");
    h.pull().await;
    std::fs::create_dir_all(h.path(".Quiet")).unwrap();
    h.write(
        ".Quiet/comments.md",
        "# Comments — Quiet (page 1001)\n\n<!-- confed:new -->\nMine.\n",
    );

    h.pull().await;
    assert!(
        h.read(".Quiet/comments.md").contains("Mine."),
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
    assert!(!h.read(".Quiet/comments.md").contains("Mine."));
}

/// Reading a page's comments must not settle a fetch of its body that is still
/// owed: the page would stay at its old text under the new version for good.
#[tokio::test]
async fn reading_comments_does_not_cancel_a_body_still_owed() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Notes", None, "<p>One.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    h.pull().await;

    // The page moves on, and its body cannot be fetched just now — during a
    // pull that insists on reading the page's comments.
    h.mock.remote_edit("1001", "<p>Two.</p>");
    h.mock.break_page_fetch("1001", true);
    let opts = PullOptions {
        force: true,
        ..PullOptions::everything()
    };
    let outcome = h.engine.pull(&mut h.ws, &opts).await.expect("pull");
    assert!(
        outcome.warnings.iter().any(|w| w.contains("1001")),
        "{outcome:?}"
    );
    assert_eq!(
        h.ws.state().pending_fetches().unwrap().len(),
        1,
        "the body is still owed"
    );
    // And the old text is not passed off as the new version meanwhile.
    assert!(outcome.updated.is_empty(), "{outcome:?}");
    assert_eq!(h.ws.state().get_page("1001").unwrap().unwrap().version, 1);
    assert_eq!(h.status("1001"), PageState::Behind);

    h.mock.break_page_fetch("1001", false);
    let outcome = h.pull().await;
    assert_eq!(outcome.updated.len(), 1, "{outcome:?}");
    assert!(
        h.read("Notes.md").contains("Two."),
        "{}",
        h.read("Notes.md")
    );
    assert!(h.ws.state().pending_fetches().unwrap().is_empty());
}

/// A new page whose body could not be fetched is not written as an empty
/// file: it appears once its content is here.
#[tokio::test]
async fn a_page_is_not_written_before_its_body_arrives() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Ready", None, "<p>Here.</p>");
    h.mock.seed_page("1002", "Late", None, "<p>Eventually.</p>");
    h.mock.break_page_fetch("1002", true);

    let outcome = h.pull().await;
    assert_eq!(outcome.created.len(), 1, "{outcome:?}");
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert!(!h.path("Late.md").exists(), "no empty stand-in is written");

    // Without a fetch, pull says why the page is still missing.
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
    let outcome = h.pull().await;
    assert_eq!(outcome.created.len(), 1, "{outcome:?}");
    assert!(h.read("Late.md").contains("Eventually."));
}

/// A mark from the future — the clock was ahead when it was written — says
/// nothing about how long ago the check was, so it is not searched from.
#[tokio::test]
async fn a_mark_from_the_future_is_not_trusted() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await;

    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    h.mock.age_comments(3 * 60);
    last_checked_minutes_ago(&h, -2 * 60);
    let outcome = h.pull().await;
    assert_eq!(comment_updates(&outcome), ["1001"], "{outcome:?}");
    assert!(h.read(".Discussed/comments.md").contains("After."));
}

/// A page that left the listing and came back unchanged was out of the
/// search's sight meanwhile; its comments are read, not assumed.
#[tokio::test]
async fn a_page_that_comes_back_has_its_comments_read() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    let id = h
        .mock
        .seed_comment("1001", "<p>Before.</p>", CommentKind::Footer);
    h.pull().await;

    h.mock.delete_page_directly("1001");
    h.engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    h.mock.edit_comment_directly(&id, "<p>After.</p>");
    h.mock.age_comments(24 * 60);
    h.mock.restore_page_directly("1001");

    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.comments_changed, ["1001"], "{outcome:?}");
}

/// When a page's comments could not be read along with it, the cache still
/// learns its attachments: a state rebuilt from the cache must not lose them.
#[tokio::test]
async fn attachments_are_cached_even_when_the_comments_could_not_be_read() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    let file = h.path("diagram.png");
    std::fs::write(&file, b"png").unwrap();
    h.engine
        .client()
        .upload_attachment(&confed_api::PageId::new("1001"), &file, None)
        .await
        .unwrap();
    std::fs::remove_file(&file).unwrap();

    h.mock.break_comment_listing("1001", true);
    h.engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    h.mock.break_comment_listing("1001", false);
    h.engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(h.ws.state().page_comments("1001").unwrap().len(), 1);

    h.ws.state()
        .conn()
        .execute("DELETE FROM remote_pages", [])
        .unwrap();
    h.ws.state()
        .conn()
        .execute("DELETE FROM attachments", [])
        .unwrap();
    h.ws.state()
        .conn()
        .execute("DELETE FROM comments", [])
        .unwrap();
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.from_cache, 1, "{outcome:?}");
    assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 1);
    assert_eq!(h.ws.state().page_comments("1001").unwrap().len(), 1);
}

// ---------------------------------- attachments that change on their own ----
//
// Attaching a file to a page — or uploading one while writing a comment on
// it — gives the attachment a version and leaves the page's alone, exactly as
// a comment does. Deleting one leaves nothing for a search to find.

use confed_core::sync::ATTACHMENTS_CHECKED_AT_KEY;

/// How many times a page's attachments were asked of the server.
fn attachment_reads(h: &Harness, page_id: &str) -> usize {
    h.mock
        .attachment_listings()
        .iter()
        .filter(|p| *p == page_id)
        .count()
}

/// The pages a pull reports as updated, with what changed on each.
fn updates(outcome: &confed_core::sync::PullOutcome) -> Vec<(&str, Vec<&str>)> {
    outcome
        .updated
        .iter()
        .map(|p| {
            (
                p.page_id.as_str(),
                p.ops.iter().map(String::as_str).collect(),
            )
        })
        .collect()
}

/// The files a page's frontmatter lists as its attachments.
fn listed_files(h: &Harness, page_file: &str) -> Vec<String> {
    let file = confed_core::frontmatter::parse(&h.read(page_file), page_file).unwrap();
    file.frontmatter
        .managed
        .unwrap()
        .attachments
        .into_iter()
        .map(|a| a.file)
        .collect()
}

async fn pull_with(h: &mut Harness, opts: PullOptions) -> confed_core::sync::PullOutcome {
    h.engine.pull(&mut h.ws, &opts).await.expect("pull")
}

async fn pull_page(h: &mut Harness, page: &str) -> confed_core::sync::PullOutcome {
    pull_with(
        h,
        PullOptions {
            scope: vec![page.to_string()],
            ..PullOptions::everything()
        },
    )
    .await
}

fn push_attachments() -> PushOptions {
    PushOptions {
        with_attachments: true,
        ..Default::default()
    }
}

// The report: a file attached in the browser, to a page nobody edited, has to
// reach the workspace on a plain pull.
both_flavors!(
    a_file_attached_on_the_server_is_pulled,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Diagrams", None, "<p>See the files.</p>");
        h.mock.seed_page("1002", "Quiet", None, "<p>Body.</p>");
        h.mock
            .attach_directly("1002", "settled.txt", b"nobody touches this one");
        h.pull().await;
        assert!(listed_files(&h, "Diagrams.md").is_empty());

        // Time passes; then a file is attached. The page stays at its version.
        h.mock.age_attachments(24 * 60);
        h.mock
            .attach_directly("1001", "report.pdf", b"quarterly numbers");
        assert_eq!(h.mock.page_version("1001"), Some(1));
        let quiet_reads = attachment_reads(&h, "1002");

        let outcome = h.pull().await;
        assert_eq!(
            updates(&outcome),
            [("1001", vec!["attachments"])],
            "{outcome:?}"
        );
        assert_eq!(
            outcome.updated[0].from_version,
            outcome.updated[0].to_version
        );
        assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
        assert!(outcome.warnings.is_empty(), "{outcome:?}");
        assert_eq!(
            std::fs::read(h.path(".Diagrams/report.pdf")).unwrap(),
            b"quarterly numbers"
        );
        assert_eq!(listed_files(&h, "Diagrams.md"), ["report.pdf"]);
        assert_eq!(
            h.status("1001"),
            PageState::Unchanged,
            "an attachment is not a page edit"
        );
        assert_eq!(
            attachment_reads(&h, "1002"),
            quiet_reads,
            "only that page is listed again"
        );

        // Nothing to push back, nothing more to pull, and the file is left alone.
        let plan = h.engine.plan_push(&h.ws, &push_attachments()).unwrap();
        assert!(plan.is_empty(), "{plan:?}");
        let written = std::fs::metadata(h.path("Diagrams.md"))
            .unwrap()
            .modified()
            .unwrap();
        let again = h.pull().await;
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(again.attachments_downloaded, 0);
        assert_eq!(
            std::fs::metadata(h.path("Diagrams.md"))
                .unwrap()
                .modified()
                .unwrap(),
            written
        );
    }
);

// A file dropped into a comment is stored on the page: the comment and the
// file both arrive, and the comment's reference to it resolves.
both_flavors!(
    a_file_uploaded_in_a_comment_is_pulled,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
        h.pull().await;
        h.mock.age_attachments(24 * 60);
        h.mock.age_comments(24 * 60);

        h.mock
            .attach_directly("1001", "screenshot.png", b"png bytes");
        h.mock.seed_comment(
        "1001",
        "<p>Like this: <ac:image><ri:attachment ri:filename=\"screenshot.png\"/></ac:image></p>",
        CommentKind::Footer,
    );
        assert_eq!(h.mock.page_version("1001"), Some(1));

        let outcome = h.pull().await;
        assert_eq!(
            updates(&outcome),
            [("1001", vec!["attachments", "comments"])],
            "{outcome:?}"
        );
        assert!(
            outcome.warnings.is_empty(),
            "the file the comment shows is here: {outcome:?}"
        );
        assert_eq!(
            std::fs::read(h.path(".Discussed/screenshot.png")).unwrap(),
            b"png bytes"
        );
        assert_eq!(listed_files(&h, "Discussed.md"), ["screenshot.png"]);
        assert!(h.read(".Discussed/comments.md").contains("screenshot.png"));
        assert!(h.pull().await.is_empty(), "and then it is settled");
    }
);

// A deleted attachment is in no search result. Naming the page lists what it
// has now: the entry leaves the frontmatter and the copy leaves the sidecar.
both_flavors!(
    an_attachment_deleted_on_the_server_is_removed_here,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Diagrams", None, "<p>See the files.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Body.</p>");
        let gone = h.mock.attach_directly("1001", "old.png", b"to be deleted");
        h.mock.attach_directly("1001", "kept.png", b"stays");
        h.pull().await;
        assert_eq!(listed_files(&h, "Diagrams.md"), ["kept.png", "old.png"]);
        h.mock.age_attachments(24 * 60);
        h.mock.delete_attachment_directly(&gone);

        // A plain pull has no way to see it…
        assert!(h.pull().await.is_empty());
        assert!(h.path(".Diagrams/old.png").exists());

        // …naming the page does, even with the search out of order.
        h.mock.break_attachment_search(true);
        let other_reads = attachment_reads(&h, "1002");
        let outcome = pull_page(&mut h, "Diagrams.md").await;
        assert_eq!(
            updates(&outcome),
            [("1001", vec!["attachments"])],
            "{outcome:?}"
        );
        assert_eq!(outcome.attachments_removed, 1, "{outcome:?}");
        assert_eq!(
            outcome.warnings.len(),
            1,
            "only the search is complained about: {outcome:?}"
        );
        assert!(
            outcome.warnings[0].contains("which attachments changed"),
            "{outcome:?}"
        );
        assert!(
            !h.path(".Diagrams/old.png").exists(),
            "the local copy is removed"
        );
        assert_eq!(
            std::fs::read(h.path(".Diagrams/kept.png")).unwrap(),
            b"stays"
        );
        assert_eq!(listed_files(&h, "Diagrams.md"), ["kept.png"]);
        assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 1);
        assert_eq!(
            attachment_reads(&h, "1002"),
            other_reads,
            "a page not named is not listed"
        );

        // Nothing is left to do, in either direction.
        h.mock.break_attachment_search(false);
        let settled = pull_page(&mut h, "1001").await;
        assert!(
            settled.is_empty() && settled.warnings.is_empty(),
            "{settled:?}"
        );
        assert!(h
            .engine
            .plan_push(&h.ws, &push_attachments())
            .unwrap()
            .is_empty());
    }
);

/// `--force` and `--reset` list every page's attachments again, so they see a
/// deletion too.
#[tokio::test]
async fn force_and_reset_list_attachments_whatever_the_page_version() {
    for reset in [false, true] {
        let mut h = Harness::new(Flavor::DataCenter);
        h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
        let only = h.mock.attach_directly("1001", "only.png", b"the only file");
        h.pull().await;
        h.mock.age_attachments(24 * 60);
        h.mock.delete_attachment_directly(&only);

        let opts = PullOptions {
            force: !reset,
            reset,
            ..PullOptions::everything()
        };
        let outcome = pull_with(&mut h, opts).await;
        assert_eq!(outcome.attachments_removed, 1, "reset={reset}: {outcome:?}");
        assert!(!h.path(".Diagrams/only.png").exists(), "reset={reset}");
        assert!(listed_files(&h, "Diagrams.md").is_empty(), "reset={reset}");
    }
}

/// A new version of a file replaces the copy here — and only that file is
/// downloaded.
#[tokio::test]
async fn a_new_version_of_an_attachment_replaces_the_local_copy() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"first");
    h.mock
        .attach_directly("1001", "steady.png", b"never changes");
    h.pull().await;
    h.mock.age_attachments(24 * 60);
    let steady = std::fs::metadata(h.path(".Diagrams/steady.png"))
        .unwrap()
        .modified()
        .unwrap();

    h.mock
        .attach_directly("1001", "chart.png", b"second, longer");
    let outcome = h.pull().await;
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Diagrams/chart.png")).unwrap(),
        b"second, longer"
    );
    assert_eq!(
        std::fs::metadata(h.path(".Diagrams/steady.png"))
            .unwrap()
            .modified()
            .unwrap(),
        steady
    );
    let record = &h.ws.state().page_attachments("1001").unwrap()[0];
    assert_eq!((record.version, record.downloaded), (2, true));
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .is_empty());
}

/// An edit to the page does not bring its unchanged attachments down again.
#[tokio::test]
async fn an_edited_page_keeps_the_attachments_it_already_has() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"bytes");
    let first = h.pull().await;
    assert_eq!(first.attachments_downloaded, 1);

    h.mock.remote_edit("1001", "<p>Body, edited.</p>");
    let outcome = h.pull().await;
    assert_eq!(outcome.updated.len(), 1, "{outcome:?}");
    assert_eq!(outcome.attachments_downloaded, 0, "{outcome:?}");
    assert_eq!(listed_files(&h, "Diagrams.md"), ["chart.png"]);
}

/// A pull with nothing new on the server lists no page's attachments: the
/// search is the only request the check costs.
#[tokio::test]
async fn a_quiet_pull_lists_no_attachments() {
    let mut h = Harness::new(Flavor::DataCenter);
    for i in 1..=3 {
        h.mock.seed_page(
            &format!("100{i}"),
            &format!("Page {i}"),
            None,
            "<p>Body.</p>",
        );
        h.mock
            .attach_directly(&format!("100{i}"), "settled.txt", b"settled");
    }
    h.pull().await;
    h.mock.age_attachments(24 * 60);

    let before = h.mock.attachment_listings().len();
    let outcome = h.pull().await;
    assert!(outcome.is_empty(), "{outcome:?}");
    assert_eq!(
        h.mock.attachment_listings().len(),
        before,
        "{:?}",
        h.mock.attachment_listings()
    );
}

/// A workspace that has checked comments but never attachments — one last
/// synced by confed 0.9.0 or older — lists every page's attachments once. That is what
/// brings in a file attached long before any search window.
#[tokio::test]
async fn a_workspace_from_before_the_check_lists_every_pages_attachments_once() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.seed_page("1002", "Quiet", None, "<p>Body.</p>");
    h.pull().await;

    h.mock
        .attach_directly("1001", "old-news.pdf", b"attached long ago");
    h.mock.age_attachments(400 * 24 * 60);
    h.ws.state()
        .delete_meta(ATTACHMENTS_CHECKED_AT_KEY)
        .unwrap();
    assert!(h
        .ws
        .state()
        .get_meta(COMMENTS_CHECKED_AT_KEY)
        .unwrap()
        .is_some());
    let comment_reads = h.mock.comment_listings().len();

    let outcome = h.pull().await;
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert!(h.path(".Diagrams/old-news.pdf").exists());
    assert!(h
        .ws
        .state()
        .get_meta(ATTACHMENTS_CHECKED_AT_KEY)
        .unwrap()
        .is_some());
    assert_eq!(
        h.mock.comment_listings().len(),
        comment_reads,
        "the comments had been checked"
    );

    let reads = h.mock.attachment_listings().len();
    h.pull().await;
    assert_eq!(h.mock.attachment_listings().len(), reads, "once is enough");
}

/// A search that cannot answer must not read as "nothing changed": the pull
/// says so, and the next check still covers the gap.
#[tokio::test]
async fn a_failed_attachment_check_is_reported_and_made_up_for() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await;
    let then = chrono::Utc::now() - chrono::Duration::minutes(60);
    let mark = then.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    h.ws.state()
        .set_meta(ATTACHMENTS_CHECKED_AT_KEY, &mark)
        .unwrap();

    h.mock.attach_directly("1001", "report.pdf", b"numbers");
    h.mock.age_attachments(30);
    h.mock.break_attachment_search(true);
    let outcome = h.pull().await;
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert!(
        outcome.warnings[0].contains("which attachments changed"),
        "{outcome:?}"
    );
    assert!(
        outcome.warnings[0].contains("search is unavailable"),
        "{outcome:?}"
    );
    assert!(!h.path(".Diagrams/report.pdf").exists());
    assert_eq!(
        h.ws.state()
            .get_meta(ATTACHMENTS_CHECKED_AT_KEY)
            .unwrap()
            .as_deref(),
        Some(mark.as_str()),
        "the mark stays"
    );

    h.mock.break_attachment_search(false);
    let outcome = h.pull().await;
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert!(h.path(".Diagrams/report.pdf").exists());
}

/// Attachments that cannot be listed are not attachments that are gone: the
/// ones already here stay, the failure is reported, and the next fetch asks
/// again — whether the page itself changed or not.
#[tokio::test]
async fn a_failed_attachment_listing_keeps_the_attachments_already_here() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"bytes");
    h.pull().await;
    h.mock.age_attachments(24 * 60);

    // With the page itself changing…
    h.mock.break_attachment_listing("1001", true);
    h.mock.remote_edit("1001", "<p>Body, edited.</p>");
    h.mock.attach_directly("1001", "second.png", b"more bytes");
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(
        outcome.fetched, 1,
        "the page itself came through: {outcome:?}"
    );
    assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
    assert!(
        outcome.failed[0]
            .error
            .contains("attachments could not be listed"),
        "{outcome:?}"
    );
    assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 1);
    assert!(h.ws.state().removed_attachments("1001").unwrap().is_empty());

    // …and without: the listing still owed fails again, and is still owed.
    let outcome = h.pull().await;
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert!(
        outcome.warnings[0].contains("could not be listed again"),
        "{outcome:?}"
    );
    assert!(
        h.read("Diagrams.md").contains("Body, edited."),
        "the page is not held back"
    );
    assert!(
        h.path(".Diagrams/chart.png").exists(),
        "nothing was taken for deleted"
    );
    assert_eq!(h.ws.state().pending_fetches().unwrap().len(), 1);

    h.mock.break_attachment_listing("1001", false);
    let outcome = h.pull().await;
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(h.path(".Diagrams/second.png")).unwrap(),
        b"more bytes"
    );
    assert!(h.ws.state().pending_fetches().unwrap().is_empty());
}

/// A file that will not download is a warning, not the end of the pull, and
/// the next pull asks for it again.
#[tokio::test]
async fn a_failed_download_is_reported_and_retried() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "big.bin", b"a lot of bytes");
    h.mock.attach_directly("1001", "small.txt", b"few");
    h.mock.break_download("big.bin", true);

    let outcome = h.pull().await;
    assert_eq!(
        outcome.created.len(),
        1,
        "the page is written all the same: {outcome:?}"
    );
    assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert!(outcome.warnings[0].contains(".Diagrams/big.bin: could not be downloaded"));
    assert!(h.path(".Diagrams/small.txt").exists());
    // A file that never came down is not one somebody removed.
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .is_empty());

    h.mock.break_download("big.bin", false);
    h.mock.age_attachments(24 * 60);
    let outcome = h.pull().await;
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(h.path(".Diagrams/big.bin")).unwrap(),
        b"a lot of bytes"
    );
}

/// A file changed here is local work. A pull neither overwrites it with the
/// server's new version nor removes it because the server deleted its
/// attachment — it says so. `--force` takes the server's side.
#[tokio::test]
async fn a_locally_changed_attachment_is_not_overwritten_or_removed() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"server v1");
    let doomed = h.mock.attach_directly("1001", "notes.txt", b"server notes");
    h.pull().await;

    std::fs::write(h.path(".Diagrams/chart.png"), b"my local edit").unwrap();
    std::fs::write(h.path(".Diagrams/notes.txt"), b"my local notes").unwrap();
    h.mock.attach_directly("1001", "chart.png", b"server v2");
    h.mock.delete_attachment_directly(&doomed);

    let outcome = pull_page(&mut h, "1001").await;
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
    assert_eq!(listed_files(&h, "Diagrams.md"), ["chart.png"]);

    // The newer version is still owed, and said again; the deleted one was
    // settled by keeping the file, which is now simply a new local file.
    let again = pull_page(&mut h, "1001").await;
    assert_eq!(again.warnings.len(), 1, "{again:?}");
    assert!(again.warnings[0].contains("chart.png"), "{again:?}");

    let forced = pull_with(
        &mut h,
        PullOptions {
            force: true,
            ..PullOptions::everything()
        },
    )
    .await;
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

/// A file somebody else attached under a name already used here, by a file
/// not pushed yet, is not written over it either.
#[tokio::test]
async fn a_local_file_is_not_overwritten_by_an_attachment_of_the_same_name() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await;
    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/chart.png"), b"mine, not pushed").unwrap();
    h.mock.attach_directly("1001", "chart.png", b"theirs");

    let outcome = h.pull().await;
    assert_eq!(outcome.warnings.len(), 1, "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Diagrams/chart.png")).unwrap(),
        b"mine, not pushed"
    );
}

/// Removing a file from the sidecar is how deleting an attachment starts. A
/// pull does not undo that by downloading it again.
#[tokio::test]
async fn an_attachment_removed_here_is_not_brought_back_by_a_pull() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"bytes");
    h.pull().await;
    std::fs::remove_file(h.path(".Diagrams/chart.png")).unwrap();

    let outcome = pull_page(&mut h, "1001").await;
    assert!(outcome.is_empty(), "{outcome:?}");
    assert!(!h.path(".Diagrams/chart.png").exists());
    let plan = h.engine.plan_push(&h.ws, &push_attachments()).unwrap();
    assert_eq!(
        plan.attachment_ops.len(),
        1,
        "the deletion is still there to push: {plan:?}"
    );
}

/// Between a fetch that saw an attachment deleted and the pull that removes
/// the copy, a push must not upload that copy back.
#[tokio::test]
async fn a_push_does_not_upload_back_what_the_server_deleted() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    let gone = h.mock.attach_directly("1001", "old.png", b"bytes");
    h.pull().await;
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

/// An attachment a fetch has listed and no pull has downloaded is missing
/// from the sidecar because it never arrived. `push --allow-delete` must not
/// take that for a deletion and remove it from the server.
#[tokio::test]
async fn an_attachment_not_downloaded_yet_is_not_deleted_by_a_push() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await;
    h.mock
        .attach_directly("1001", "theirs.pdf", b"a colleague's file");
    h.engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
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
        .list_attachments(&confed_api::PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(remote.len(), 1, "the file is still on the server");
}

// A push is a visit to the page, so it lists what is attached there now —
// which matters most on Data Center, where the push takes the page's new
// version itself and no later fetch would think to look.
both_flavors!(
    a_push_lists_the_attachments_of_the_page_it_pushed,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
        let gone = h.mock.attach_directly("1001", "old.png", b"old");
        h.pull().await;

        // Attached and deleted by a colleague, longer ago than any search looks.
        h.mock
            .attach_directly("1001", "theirs.pdf", b"a colleague's file");
        h.mock.delete_attachment_directly(&gone);
        h.mock.age_attachments(24 * 60);
        assert!(h.pull().await.is_empty(), "nothing tells a plain pull");

        h.edit_body("Diagrams.md", "\nA new paragraph.\n");
        let pushed = h
            .engine
            .push(&mut h.ws, &push_attachments())
            .await
            .expect("push");
        assert_eq!(pushed.pushed.len(), 1, "{pushed:?}");
        assert!(pushed.attachments_uploaded.is_empty(), "{pushed:?}");
        assert_eq!(
            listed_files(&h, "Diagrams.md"),
            ["theirs.pdf"],
            "the page file lists them"
        );
        assert!(
            h.path(".Diagrams/old.png").exists(),
            "a push removes nothing here"
        );
        assert_eq!(h.status("1001"), PageState::Unchanged);

        // The pull that follows does the file work.
        let outcome = h.pull().await;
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

/// A file attached from here is listed in the page's frontmatter as soon as
/// it is pushed, and costs no download afterwards.
#[tokio::test]
async fn an_uploaded_attachment_is_listed_in_the_page_file() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await;
    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/mine.png"), b"my file").unwrap();

    let pushed = h
        .engine
        .push(&mut h.ws, &push_attachments())
        .await
        .expect("push");
    assert_eq!(pushed.attachments_uploaded, [".Diagrams/mine.png"]);
    assert_eq!(listed_files(&h, "Diagrams.md"), ["mine.png"]);

    let outcome = h.pull().await;
    assert!(outcome.is_empty(), "{outcome:?}");
    assert_eq!(outcome.attachments_downloaded, 0);
}

/// A file deleted on the server and attached again under its name is a new
/// attachment; the copy here is brought up to it.
#[tokio::test]
async fn a_file_deleted_and_attached_again_is_one_file_here() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    let first = h.mock.attach_directly("1001", "chart.png", b"first");
    h.pull().await;
    h.mock.delete_attachment_directly(&first);
    let second = h.mock.attach_directly("1001", "chart.png", b"second");
    assert_ne!(first, second);

    let outcome = h.pull().await;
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

/// A dry run says a page's attachments would be updated, and downloads and
/// removes nothing.
#[tokio::test]
async fn a_dry_run_reports_changed_attachments_without_touching_them() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    let gone = h.mock.attach_directly("1001", "old.png", b"old");
    h.pull().await;
    h.mock.delete_attachment_directly(&gone);
    h.mock.attach_directly("1001", "new.png", b"new");

    let opts = PullOptions {
        dry_run: true,
        scope: vec!["1001".into()],
        ..PullOptions::everything()
    };
    let dry = pull_with(&mut h, opts).await;
    assert_eq!(updates(&dry), [("1001", vec!["attachments"])], "{dry:?}");
    assert_eq!(
        (dry.attachments_downloaded, dry.attachments_removed),
        (0, 0)
    );
    assert!(h.path(".Diagrams/old.png").exists(), "nothing was removed");
    assert!(
        !h.path(".Diagrams/new.png").exists(),
        "nothing was downloaded"
    );
    assert_eq!(
        listed_files(&h, "Diagrams.md"),
        ["old.png"],
        "nothing was written"
    );

    // The fetch already happened; the state alone is enough to work from.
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
    assert_eq!(
        updates(&outcome),
        [("1001", vec!["attachments"])],
        "{outcome:?}"
    );
    assert_eq!(listed_files(&h, "Diagrams.md"), ["new.png"]);
}

/// `pull --no-attachments` leaves the sidecar's files alone, and the pull
/// after it does what was put off.
#[tokio::test]
async fn attachments_put_off_are_pulled_later() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "chart.png", b"bytes");
    let outcome = pull_with(
        &mut h,
        PullOptions {
            with_comments: true,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(outcome.attachments_downloaded, 0);
    assert!(!h.path(".Diagrams/chart.png").exists());

    h.mock.age_attachments(24 * 60);
    let outcome = h.pull().await;
    assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
    assert!(h.path(".Diagrams/chart.png").exists());
}

/// A comment that shows a file the page does not have cannot be read in full
/// here. The pull that brings the comment says so; a quiet one does not go on
/// about it, and naming the page asks again.
#[tokio::test]
async fn a_comment_referring_to_a_missing_attachment_is_pointed_out() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Discussed", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "here.png", b"present");
    let id = h.mock.seed_comment(
        "1001",
        "<p><ac:image><ri:attachment ri:filename=\"here.png\"/></ac:image> and \
         <ac:link><ri:attachment ri:filename=\"lost.pdf\"/></ac:link>, unlike \
         <ac:link><ri:attachment ri:filename=\"elsewhere.pdf\">\
         <ri:page ri:content-title=\"Team Handbook\"/></ri:attachment></ac:link>.</p>",
        CommentKind::Footer,
    );

    let outcome = h.pull().await;
    let expected = format!(
        "Discussed.md: comment {id} references lost.pdf, which is not among the page's \
         attachments (deleted from the page since, or — on Cloud — a file dropped into the \
         comment, which belongs to the comment and is not downloaded)"
    );
    assert_eq!(
        outcome.warnings,
        std::slice::from_ref(&expected),
        "{outcome:?}"
    );

    h.mock.age_comments(24 * 60);
    h.mock.age_attachments(24 * 60);
    assert!(
        h.pull().await.warnings.is_empty(),
        "nothing new, nothing repeated"
    );
    assert_eq!(pull_page(&mut h, "1001").await.warnings, [expected]);
}

/// `fetch --page` lists the named page's attachments, and leaves the
/// space-wide mark alone: it has not looked at the space.
#[tokio::test]
async fn fetching_a_named_page_lists_its_attachments() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock.seed_page("1002", "Other", None, "<p>Body.</p>");
    h.pull().await;
    let mark = h.ws.state().get_meta(ATTACHMENTS_CHECKED_AT_KEY).unwrap();
    assert!(mark.is_some());
    h.mock.attach_directly("1001", "report.pdf", b"numbers");
    h.mock.age_attachments(24 * 60);

    let opts = confed_core::sync::FetchOptions {
        pages: vec!["1001".into()],
        ..Default::default()
    };
    let outcome = h.engine.fetch(&mut h.ws, &opts).await.expect("fetch");
    assert_eq!(outcome.attachments_refreshed, 1, "{outcome:?}");
    assert_eq!(outcome.attachments_changed, ["1001"], "{outcome:?}");
    assert_eq!(outcome.fetched, 0, "the page body was not downloaded again");
    assert_eq!(
        attachment_reads(&h, "1002"),
        1,
        "the other page was listed once, when pulled"
    );
    assert_eq!(
        h.ws.state().get_meta(ATTACHMENTS_CHECKED_AT_KEY).unwrap(),
        mark
    );

    // Listed, not downloaded: that is the pull's part.
    let record = &h.ws.state().page_attachments("1001").unwrap()[0];
    assert!(!record.downloaded);
    assert!(!h.path(".Diagrams/report.pdf").exists());
}

/// A state rebuilt from the cache gets the cache's attachment lists, and then
/// asks the server what changed since the cache last knew — not for every
/// page again.
#[tokio::test]
async fn attachments_restored_from_the_cache_are_brought_up_to_date() {
    let mut h = Harness::new(Flavor::Cloud);
    for i in 1..=3 {
        h.mock.seed_page(
            &format!("100{i}"),
            &format!("Page {i}"),
            None,
            "<p>Body.</p>",
        );
    }
    h.mock.attach_directly("1001", "first.png", b"one");
    h.pull().await;
    h.mock.age_attachments(24 * 60);

    let forget = |h: &Harness| {
        h.ws.state()
            .conn()
            .execute("DELETE FROM remote_pages", [])
            .unwrap();
        h.ws.state()
            .conn()
            .execute("DELETE FROM attachments", [])
            .unwrap();
        h.ws.state()
            .delete_meta(ATTACHMENTS_CHECKED_AT_KEY)
            .unwrap();
        h.ws.state().delete_meta(COMMENTS_CHECKED_AT_KEY).unwrap();
    };

    forget(&h);
    h.mock.attach_directly("1001", "second.png", b"two");
    let before = h.mock.attachment_listings().len();
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!((outcome.fetched, outcome.from_cache), (0, 3), "{outcome:?}");
    assert_eq!(outcome.attachments_changed, ["1001"], "{outcome:?}");
    assert_eq!(
        h.mock.attachment_listings().len(),
        before + 1,
        "only the page that changed"
    );
    assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 2);

    // A cache that does not say how current its lists are — one written by an
    // older confed — is not taken at its word.
    forget(&h);
    rusqlite::Connection::open(h.path(".pages.db"))
        .unwrap()
        .execute(
            "DELETE FROM cache_meta WHERE key = 'attachments_checked_at'",
            [],
        )
        .unwrap();
    let before = h.mock.attachment_listings().len();
    let outcome = h
        .engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(outcome.from_cache, 3, "{outcome:?}");
    assert_eq!(
        h.mock.attachment_listings().len(),
        before + 3,
        "every restored page is listed"
    );
}

/// A page renamed on the server takes its attachments along with its sidecar:
/// nothing is downloaded again — and the copy of an attachment deleted in the
/// meantime is removed, not carried over to be pushed back.
#[tokio::test]
async fn a_renamed_page_keeps_its_attachments_and_loses_the_deleted_ones() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Before", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "kept.png", b"stays");
    let gone = h.mock.attach_directly("1001", "old.png", b"goes");
    h.pull().await;
    h.mock.age_attachments(24 * 60);

    h.mock.rename_page("1001", "After");
    h.mock.delete_attachment_directly(&gone);
    let outcome = h.pull().await;
    assert_eq!(outcome.moved.len(), 1, "{outcome:?}");
    assert_eq!(
        (outcome.attachments_downloaded, outcome.attachments_removed),
        (0, 1)
    );
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(std::fs::read(h.path(".After/kept.png")).unwrap(), b"stays");
    assert!(
        !h.path(".After/old.png").exists(),
        "the deleted attachment's copy did not move in"
    );
    assert!(!h.path(".Before").exists());
    assert_eq!(listed_files(&h, "After.md"), ["kept.png"]);
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .is_empty());
}

/// When two pages swap titles neither sidecar can simply follow its page. The
/// attachments that did not come along are downloaded, not taken for removed.
#[tokio::test]
async fn pages_that_swap_titles_keep_their_attachments() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Alpha", None, "<p>First.</p>");
    h.mock.seed_page("1002", "Beta", None, "<p>Second.</p>");
    h.mock
        .attach_directly("1001", "alpha.png", b"of the first page");
    h.mock
        .attach_directly("1002", "beta.png", b"of the second page");
    h.pull().await;
    h.mock.age_attachments(24 * 60);

    h.mock.rename_page("1001", "Temporary");
    h.mock.rename_page("1002", "Alpha");
    h.mock.rename_page("1001", "Beta");
    let outcome = h.pull().await;
    assert_eq!(outcome.moved.len(), 2, "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Beta/alpha.png")).unwrap(),
        b"of the first page"
    );
    assert_eq!(
        std::fs::read(h.path(".Alpha/beta.png")).unwrap(),
        b"of the second page"
    );
    let plan = h.engine.plan_push(&h.ws, &push_attachments()).unwrap();
    assert!(
        plan.attachment_ops
            .iter()
            .all(|op| op.kind != confed_core::sync::AttachmentOpKind::Delete),
        "no attachment is taken for removed: {plan:?}"
    );
}

/// A file a fetch listed and the server deleted before any pull downloaded it
/// is not waited for on every pull from then on: asking the page for its
/// download links is also hearing that the file is gone.
#[tokio::test]
async fn a_file_deleted_before_it_was_downloaded_is_let_go() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await;
    let brief = h
        .mock
        .attach_directly("1001", "brief.pdf", b"here and gone");
    h.engine
        .fetch(&mut h.ws, &Default::default())
        .await
        .expect("fetch");
    assert_eq!(h.ws.state().page_attachments("1001").unwrap().len(), 1);
    h.mock.delete_attachment_directly(&brief);

    let offline = PullOptions {
        no_fetch: true,
        ..PullOptions::everything()
    };
    let outcome = pull_with(&mut h, offline.clone()).await;
    assert!(
        outcome.is_empty() && outcome.warnings.is_empty(),
        "{outcome:?}"
    );
    assert!(h.ws.state().page_attachments("1001").unwrap().is_empty());
    assert!(listed_files(&h, "Diagrams.md").is_empty());

    let reads = attachment_reads(&h, "1001");
    pull_with(&mut h, offline).await;
    assert_eq!(
        attachment_reads(&h, "1001"),
        reads,
        "nothing is left to ask about"
    );
}

/// A file confed never wrote is not confed's to remove, whatever its name and
/// whatever the pull was told to discard.
#[tokio::test]
async fn a_file_that_only_shares_a_deleted_attachments_name_is_left_alone() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await;
    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/chart.png"), b"mine, never pushed").unwrap();

    // Somebody attaches a file by that name, and deletes it again.
    let theirs = h.mock.attach_directly("1001", "chart.png", b"theirs");
    let kept = h.pull().await;
    assert_eq!(kept.warnings.len(), 1, "{kept:?}");
    h.mock.delete_attachment_directly(&theirs);

    let forced = pull_with(
        &mut h,
        PullOptions {
            reset: true,
            ..PullOptions::everything()
        },
    )
    .await;
    assert_eq!(forced.attachments_removed, 0, "{forced:?}");
    assert_eq!(
        std::fs::read(h.path(".Diagrams/chart.png")).unwrap(),
        b"mine, never pushed"
    );
    assert!(h.ws.state().removed_attachments("1001").unwrap().is_empty());
}

/// An attachment's name becomes a path in the sidecar. One that would leave
/// it, or land on one of confed's own files there, is not followed.
#[tokio::test]
async fn an_attachment_whose_name_is_not_a_file_name_is_left_out() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    h.mock
        .attach_directly("1001", "../Escaped.md", b"not a page");
    h.mock
        .attach_directly("1001", "comments.md", b"not the comments");
    h.mock
        .attach_directly("1001", "fine.txt", b"an ordinary file");

    let outcome = h.pull().await;
    assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
    assert!(!h.path("Escaped.md").exists());
    assert!(h.read(".Diagrams/comments.md").contains("A comment."));
    assert_eq!(listed_files(&h, "Diagrams.md"), ["fine.txt"]);
}

/// Two pages that swap titles each want the sidecar the other still has, so
/// neither can follow its page. A file there by the name of one of the page's
/// own attachments is the other page's: it is replaced, not kept as local
/// work to be pushed over the first page's file.
#[tokio::test]
async fn pages_that_swap_titles_do_not_swap_attachments_of_the_same_name() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Alpha", None, "<p>First.</p>");
    h.mock.seed_page("1002", "Beta", None, "<p>Second.</p>");
    h.mock
        .attach_directly("1001", "image.png", b"of the first page");
    h.mock
        .attach_directly("1002", "image.png", b"of the second page");
    h.pull().await;
    h.mock.age_attachments(24 * 60);

    h.mock.rename_page("1001", "Temporary");
    h.mock.rename_page("1002", "Alpha");
    h.mock.rename_page("1001", "Beta");
    let outcome = h.pull().await;
    assert_eq!(outcome.moved.len(), 2, "{outcome:?}");
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Beta/image.png")).unwrap(),
        b"of the first page"
    );
    assert_eq!(
        std::fs::read(h.path(".Alpha/image.png")).unwrap(),
        b"of the second page"
    );
    let plan = h.engine.plan_push(&h.ws, &push_attachments()).unwrap();
    assert!(
        plan.attachment_ops.is_empty(),
        "nothing to push over anything: {plan:?}"
    );
}

/// The same when one page takes over the title another has just left.
#[tokio::test]
async fn a_page_taking_over_anothers_title_keeps_its_own_attachments() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Alpha", None, "<p>First.</p>");
    h.mock.seed_page("1002", "Beta", None, "<p>Second.</p>");
    h.mock
        .attach_directly("1001", "image.png", b"of the first page");
    h.mock
        .attach_directly("1002", "image.png", b"of the second page");
    h.pull().await;
    h.mock.age_attachments(24 * 60);

    h.mock.rename_page("1002", "Gamma");
    h.mock.rename_page("1001", "Beta");
    let outcome = h.pull().await;
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
    assert_eq!(
        std::fs::read(h.path(".Beta/image.png")).unwrap(),
        b"of the first page"
    );
    assert_eq!(
        std::fs::read(h.path(".Gamma/image.png")).unwrap(),
        b"of the second page"
    );
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .attachment_ops
        .is_empty());
}

/// A pull that fails part-way must leave every page it did write whole. A
/// renamed page without its attachments would read as their deletion.
#[tokio::test]
async fn a_pull_that_fails_after_a_rename_leaves_that_page_its_attachments() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Before", None, "<p>Body.</p>");
    h.mock.attach_directly("1001", "kept.png", b"stays");
    h.pull().await;
    h.mock.age_attachments(24 * 60);

    // The page is renamed, and a second page appears whose file cannot be
    // written: a directory is in its way.
    h.mock.rename_page("1001", "After");
    h.mock.seed_page("1002", "Blocked", None, "<p>Body.</p>");
    std::fs::create_dir_all(h.path("Blocked.md/in-the-way")).unwrap();
    let failed = h.engine.pull(&mut h.ws, &PullOptions::everything()).await;
    assert!(failed.is_err(), "the pull cannot finish: {failed:?}");

    assert!(
        h.path("After.md").exists(),
        "the renamed page was written before the failure"
    );
    assert_eq!(std::fs::read(h.path(".After/kept.png")).unwrap(), b"stays");
    let plan = h.engine.plan_push(&h.ws, &push_attachments()).unwrap();
    assert!(
        plan.attachment_ops.is_empty(),
        "no attachment reads as removed: {plan:?}"
    );

    std::fs::remove_dir_all(h.path("Blocked.md")).unwrap();
    let outcome = h.pull().await;
    assert_eq!(outcome.attachments_downloaded, 0, "{outcome:?}");
    assert!(h.path("Blocked.md").is_file());
    assert_eq!(std::fs::read(h.path(".After/kept.png")).unwrap(), b"stays");
}

/// Unsent comment work goes with a renamed page: its sidecar is moved before
/// anything is written into the new one.
#[tokio::test]
async fn a_renamed_page_keeps_its_comment_drafts() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Before", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    h.pull().await;
    let mut sidecar = h.read(".Before/comments.md");
    sidecar.push_str("\n<!-- confed:new -->\nA draft of mine.\n");
    h.write(".Before/comments.md", &sidecar);

    h.mock.rename_page("1001", "After");
    h.pull().await;
    let sidecar = h.read(".After/comments.md");
    assert!(sidecar.contains("A comment."), "{sidecar}");
    assert!(sidecar.contains("A draft of mine."), "{sidecar}");
    assert!(!h.path(".Before").exists());
}

/// A workspace written before names were checked can hold an attachment whose
/// name is a path out of the sidecar, or one of confed's own files in it.
/// Dropping that entry must not turn into removing what the name points at —
/// not even when the pull is told to discard local changes.
#[tokio::test]
async fn an_unstorable_name_from_an_older_workspace_is_dropped_without_removing_anything() {
    let mut h = Harness::new(Flavor::DataCenter);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock
        .seed_page("1002", "Other", None, "<p>Another page.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    h.pull().await;
    let hash = |file: &str| confed_core::attachments::file_sha256(&h.path(file)).unwrap();
    for (id, name, file) in [
        ("9001", "comments.md", ".Diagrams/comments.md"),
        ("9002", "../Other.md", "Other.md"),
    ] {
        h.ws.state()
            .upsert_attachment(&confed_core::state::AttachmentRecord {
                attachment_id: id.into(),
                page_id: "1001".into(),
                filename: name.into(),
                media_type: None,
                file_size: Some(1),
                version: 1,
                sha256: Some(hash(file)),
                downloaded: true,
            })
            .unwrap();
    }

    let forced = pull_with(
        &mut h,
        PullOptions {
            force: true,
            ..PullOptions::everything()
        },
    )
    .await;
    assert_eq!(forced.attachments_removed, 0, "{forced:?}");
    assert!(h.read(".Diagrams/comments.md").contains("A comment."));
    assert!(h.read("Other.md").contains("Another page."));
    assert!(h.ws.state().page_attachments("1001").unwrap().is_empty());
    assert!(h.ws.state().removed_attachments("1001").unwrap().is_empty());
}

/// A dot-named attachment is a file like any other: once pulled, it is there,
/// and nothing about it is left to push.
#[tokio::test]
async fn a_dot_named_attachment_is_pulled_and_not_taken_for_removed() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.mock
        .attach_directly("1001", ".editorconfig", b"root = true");
    let outcome = h.pull().await;
    assert_eq!(outcome.attachments_downloaded, 1, "{outcome:?}");
    assert!(h.path(".Diagrams/.editorconfig").exists());
    assert!(h
        .engine
        .plan_push(&h.ws, &push_attachments())
        .unwrap()
        .is_empty());
}

// Somebody adds an inline comment in the browser. On Cloud the page version
// does not move, so a base kept "per version" never gains the marker; a push
// of an edit elsewhere on the page must not copy the stale, unmarked bytes
// of the commented block over the server's.
both_flavors!(
    a_push_keeps_a_marker_added_on_the_server_since_the_pull,
    |mut h: Harness| async move {
        let storage = "<h5>Heading five</h5><p>Other paragraph.</p>";
        h.mock.seed_page("1001", "Notes", None, storage);
        h.pull().await;
        let comment = h.mock.remote_inline_comment("1001", "Heading five", 0);
        let marker = format!("ac:ref=\"marker-{comment}\"");

        h.write(
            "Notes.md",
            &h.read("Notes.md")
                .replace("Other paragraph.", "Edited paragraph."),
        );
        let outcome = h.push().await;
        assert_eq!(outcome.pushed.len(), 1, "{outcome:?}");
        let body = h.mock.page_body("1001").unwrap();
        assert!(body.contains("Edited paragraph."), "{body}");
        assert!(
            body.contains(&marker),
            "the other person's marker is kept: {body}"
        );
    }
);

// The same, with a pull in between: the pull that reads the new comment
// also brings the base up to date with its marker.
both_flavors!(
    a_pull_takes_in_a_marker_added_without_a_new_version,
    |mut h: Harness| async move {
        let storage = "<h5>Heading five</h5><p>Other paragraph.</p>";
        h.mock.seed_page("1001", "Notes", None, storage);
        h.pull().await;
        let comment = h.mock.remote_inline_comment("1001", "Heading five", 0);
        let marker = format!("ac:ref=\"marker-{comment}\"");
        h.pull().await;
        let base = h.ws.state().get_page("1001").unwrap().unwrap();
        assert!(
            base.storage_body.contains(&marker),
            "the base has the marker: {}",
            base.storage_body
        );
        assert!(h.read(".Notes/storage.xml").contains(&marker));
        assert_eq!(h.status("1001"), PageState::Unchanged);

        h.write(
            "Notes.md",
            &h.read("Notes.md")
                .replace("Other paragraph.", "Edited paragraph."),
        );
        h.push().await;
        let body = h.mock.page_body("1001").unwrap();
        assert!(
            body.contains(&marker),
            "the other person's marker is kept: {body}"
        );
    }
);

// Marks are a display layer. With them switched off — or after one
// `pull --no-comments`, which writes the file without them — an edit to a
// commented paragraph still uploads it with its marker, placed from what
// confed knows of the comment. Deleting the commented text drops the
// marker, with a warning.
both_flavors!(
    an_edit_keeps_a_marker_the_file_does_not_show,
    |h: Harness| async move {
        let storage = "<p>First paragraph has a commented phrase here.</p><p>Second.</p>";
        for no_comments_pull in [false, true] {
            let mut h = Harness::new(h.mock.flavor());
            h.mock.seed_page("1001", "Notes", None, storage);
            let comment = h.mock.remote_inline_comment("1001", "commented phrase", 0);
            let marker = format!("<ac:inline-comment-marker ac:ref=\"marker-{comment}\">");
            h.pull().await;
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
                h.pull().await;
            }
            if !no_comments_pull {
                assert!(
                    !h.read("Notes.md").contains("<!--c"),
                    "no marks in the file"
                );
            }

            h.write(
                "Notes.md",
                &h.read("Notes.md")
                    .replace("First paragraph", "Opening paragraph"),
            );
            h.push().await;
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
                .lines()
                .map(|l| {
                    if l.starts_with("Opening") {
                        "Opening has nothing.".into()
                    } else {
                        l.into()
                    }
                })
                .collect();
            h.write("Notes.md", &(file.join("\n") + "\n"));
            let outcome = h.push().await;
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

// A `new` mark whose post reached the server but whose answer was lost is
// found on the page by the next push, not posted again; the mark takes the
// comment's id.
both_flavors!(
    a_lost_body_draft_post_is_not_posted_twice,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Teams", None, "<p>The platform team owns it.</p>");
        h.pull().await;
        let file = h.read("Teams.md").replace(
            "The platform team owns it.",
            "The <!--c new Still the right team?-->platform team<!--/c new--> owns it.",
        );
        h.write("Teams.md", &file);

        h.mock.lose_comment_answers(true);
        let opts = PushOptions {
            with_comments: true,
            ..Default::default()
        };
        let first = h.engine.push(&mut h.ws, &opts).await;
        assert!(
            first.is_err() || !first.as_ref().unwrap().failed.is_empty(),
            "{first:?}"
        );
        h.mock.lose_comment_answers(false);

        let outcome = h.push().await;
        assert!(h.push().await.comments_added.is_empty());
        use confed_api::ConfluenceClient;
        let posted = h
            .mock
            .list_comments(&confed_api::PageId::new("1001"))
            .await
            .unwrap();
        assert_eq!(posted.len(), 1, "posted once, not twice: {posted:?}");
        let id = posted[0].id.as_str();
        assert_eq!(outcome.comments_added, vec![id.to_string()], "{outcome:?}");
        let file = h.read("Teams.md");
        assert!(!file.contains("<!--c new"), "{file}");
        assert!(
            file.contains(&format!("platform team<!--/c {id}-->")),
            "{file}"
        );
    }
);

// A page renamed on the server onto the name of a sibling's file: the
// sibling keeps its file and its unpushed edit; the renamed page gets a
// name of its own.
both_flavors!(
    a_server_rename_onto_a_siblings_file_takes_nothing,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Planning", None, "<p>Plan body.</p>");
        h.mock
            .seed_page("1002", "Q3-Q4", None, "<p>Quarter body.</p>");
        h.pull().await;
        h.edit_body("Q3-Q4.md", "\nAn unpushed edit.\n");

        // "Q3*Q4" sorts before "Q3-Q4", so by position alone it would win the name.
        h.mock.rename_page("1001", "Q3*Q4");
        let outcome = h.pull().await;
        let sibling = h.read("Q3-Q4.md");
        assert!(
            sibling.contains("An unpushed edit."),
            "{outcome:?}\n{sibling}"
        );
        assert!(sibling.contains("page_id: '1002'"), "{sibling}");
        assert_eq!(h.status("1002"), PageState::Modified);
        let renamed = h.ws.state().get_page("1001").unwrap().unwrap().local_path;
        assert_ne!(renamed, "Q3-Q4.md");
        assert!(h.read(&renamed).contains("Q3*Q4"), "{renamed}");
        assert!(!h.path("Planning.md").exists());
    }
);

// A new page whose name a tracked sibling's file already has — and that
// sorts first — gets a name of its own; the sibling is neither copied nor
// moved, and a second pull has nothing to do.
both_flavors!(
    a_new_page_never_takes_a_tracked_siblings_name,
    |mut h: Harness| async move {
        h.mock.seed_page("1002", "nul", None, "<p>Device name.</p>");
        h.pull().await;
        assert!(h.path("nul-page.md").exists());

        // "Nul-page" sorts before "nul", and is the same file name on macOS.
        h.mock.seed_page("1003", "Nul-page", None, "<p>New.</p>");
        let outcome = h.pull().await;
        assert!(outcome.warnings.is_empty(), "{outcome:?}");
        assert!(h.read("nul-page.md").contains("page_id: '1002'"));
        let new = h.ws.state().get_page("1003").unwrap().unwrap().local_path;
        assert!(new.contains('~'), "{new}");
        let files: Vec<_> = std::fs::read_dir(h.ws.root())
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".md"))
            .collect();
        assert_eq!(files.len(), 2, "one file per page: {files:?}");
        assert!(h.pull().await.is_empty());
    }
);

// A comment on the second of two occurrences: deleting that sentence
// orphans the comment, with a warning; it is never moved onto the first
// occurrence, not by the pull and not by a later edit.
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
        h.pull().await;
        assert!(h.read("Notes.md").contains(&format!("<!--c {comment}")));

        let file = h.read("Notes.md");
        let file: Vec<&str> = file
            .lines()
            .filter(|l| !l.starts_with("Then much later"))
            .collect();
        h.write("Notes.md", &(file.join("\n") + "\n"));
        let outcome = h.push().await;
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains("orphaned") && w.contains(comment.as_str())),
            "{outcome:?}"
        );
        let body = h.mock.page_body("1001").unwrap();
        assert!(!body.contains("inline-comment-marker"), "{body}");

        h.pull().await;
        assert!(
            !h.read("Notes.md").contains("<!--c"),
            "not placed on the first one"
        );
        h.write(
            "Notes.md",
            &h.read("Notes.md")
                .replace("said the first", "says the first"),
        );
        h.push().await;
        let body = h.mock.page_body("1001").unwrap();
        assert!(!body.contains("inline-comment-marker"), "{body}");
    }
);

// The same, read back by `comment list --refresh` right after the push,
// with the two paragraphs alike: the server has no marker for the comment
// (Cloud may still call it open), so its text found elsewhere is not where
// it is, and the remaining occurrence gets no mark.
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
        h.pull().await;
        let file = h.read("Notes.md");
        assert!(file.contains(&format!("<!--c {comment}")), "{file}");
        let kept: String = file
            .split_inclusive('\n')
            .filter(|l| !l.contains("<!--c"))
            .collect();
        h.write("Notes.md", &kept);
        h.push().await;
        assert!(!h
            .mock
            .page_body("1001")
            .unwrap()
            .contains("inline-comment-marker"));

        h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap();
        let file = h.read("Notes.md");
        assert!(
            !file.contains("<!--c"),
            "not placed on the other occurrence:\n{file}"
        );
        h.write(
            "Notes.md",
            &file.replace("Repeated words.", "Repeated words, edited."),
        );
        h.push().await;
        let body = h.mock.page_body("1001").unwrap();
        assert!(!body.contains("inline-comment-marker"), "{body}");
    }
);

// The same for a comment confed posted itself, on the second of two alike
// paragraphs after another one: the text left looks enough like the
// comment's surroundings to pass for it, but it is the other occurrence —
// the push orphans the comment with a warning, and neither the push nor a
// refresh puts it on the occurrence left.
both_flavors!(
    a_posted_comment_whose_text_is_deleted_stays_off_the_page,
    |mut h: Harness| async move {
        h.mock.seed_page(
        "1001",
        "Notes",
        None,
        "<p>One sentence opens.</p><p>Another sentence ends.</p><p>Repeated words.</p><p>Repeated words.</p>",
    );
        h.pull().await;
        let file = h.read("Notes.md");
        let at = file.rfind("Repeated words.").unwrap();
        let mut drafted = file.clone();
        drafted.replace_range(
            at..at + "Repeated words.".len(),
            "R<!--c new On the last words.-->epeated words.<!--/c new-->",
        );
        h.write("Notes.md", &drafted);
        let pushed = h.push().await;
        assert_eq!(pushed.comments_added.len(), 1, "{pushed:?}");
        h.pull().await;

        let file = h.read("Notes.md");
        let kept: String = file
            .split_inclusive('\n')
            .filter(|l| !l.contains("<!--c"))
            .collect();
        assert_ne!(kept, file, "the mark was there:\n{file}");
        h.write("Notes.md", &kept);
        let pushed = h.push().await;
        assert!(
            pushed.warnings.iter().any(|w| w.contains("orphaned")),
            "{pushed:?}"
        );
        h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap();
        let file = h.read("Notes.md");
        assert!(!file.contains("<!--c"), "not placed by a refresh:\n{file}");
        let records = h.ws.state().page_comments("1001").unwrap();
        let anchor: confed_api::InlineAnchor =
            serde_json::from_str(records[0].anchor.as_deref().unwrap()).unwrap();
        assert!(
            anchor.orphaned,
            "known to be orphaned, though the server still says open"
        );
        h.write(
            "Notes.md",
            &file.replace("Repeated words.", "Repeated words, edited."),
        );
        h.push().await;
        let body = h.mock.page_body("1001").unwrap();
        assert!(
            !body.contains("inline-comment-marker"),
            "never on the other occurrence: {body}"
        );
    }
);

// A label added or removed in Confluence leaves the page's version alone.
// A pull that names the page (and `--force`, `--reset`) reads its labels
// again and writes them into the file; status shows the page as changed on
// the server meanwhile.
both_flavors!(
    a_label_changed_on_the_server_reaches_the_file,
    |mut h: Harness| async move {
        use confed_api::ConfluenceClient;
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.mock
            .add_label(&confed_api::PageId::new("1001"), "draft")
            .await
            .unwrap();
        h.pull().await;
        assert!(h.read("Doc.md").contains("- draft"), "{}", h.read("Doc.md"));

        let id = confed_api::PageId::new("1001");
        h.mock.add_label(&id, "urgent").await.unwrap();
        h.mock.remove_label(&id, "draft").await.unwrap();
        assert_eq!(
            h.mock.page_version("1001"),
            Some(1),
            "labels leave the version alone"
        );

        let named = PullOptions {
            scope: vec!["Doc.md".into()],
            ..PullOptions::everything()
        };
        let outcome = h.engine.pull(&mut h.ws, &named).await.expect("pull");
        let file = h.read("Doc.md");
        assert!(
            file.contains("- urgent") && !file.contains("- draft"),
            "{outcome:?}\n{file}"
        );
        assert_eq!(h.status("1001"), PageState::Unchanged);

        // Status sees a label change the fetch brought in, and --force takes it.
        h.mock.add_label(&id, "later").await.unwrap();
        let force = PullOptions {
            force: true,
            ..PullOptions::everything()
        };
        h.engine.pull(&mut h.ws, &force).await.expect("pull");
        assert!(h.read("Doc.md").contains("- later"));
        assert_eq!(h.status("1001"), PageState::Unchanged);
    }
);

// A page renamed on the server can be pulled by the path its file has now:
// the file moves to its new name and takes the change.
both_flavors!(
    a_page_renamed_on_the_server_pulls_by_its_old_path,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Home", None, "<p>Home.</p>");
        h.mock
            .seed_page("1002", "Delta", Some("1001"), "<p>Delta.</p>");
        h.pull().await;
        h.mock.rename_page("1002", "Delta Renamed");

        let named = PullOptions {
            scope: vec!["Home/Delta.md".into()],
            ..PullOptions::everything()
        };
        let outcome = h.engine.pull(&mut h.ws, &named).await.expect("pull");
        assert_eq!(outcome.updated.len(), 1, "{outcome:?}");
        assert!(h.path("Home/Delta Renamed.md").exists());
        assert!(!h.path("Home/Delta.md").exists());
        assert_eq!(h.status("1002"), PageState::Unchanged);
    }
);

// One page removed on the server while it has local edits holds up nothing
// else: the rest of the space is pulled, the page is named with why, and
// the error (without `report_blocked`) names it too. Once its file is gone
// as well, there is nothing left to lose and the page is forgotten.
both_flavors!(
    a_blocked_page_is_named_and_holds_up_nothing_else,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Alpha", None, "<p>Alpha.</p>");
        h.mock.seed_page("1002", "Beta", None, "<p>Beta.</p>");
        h.mock.seed_page("1003", "Gamma", None, "<p>Gamma.</p>");
        h.mock.seed_space("ENG", "Engineering", "global", None);
        h.mock
            .seed_page_in("ENG", "2001", "Elsewhere", None, "<p>Other space.</p>");
        h.pull().await;
        h.edit_body("Beta.md", "\nUnpushed work.\n");
        h.edit_body("Gamma.md", "\nMore unpushed work.\n");
        h.mock.delete_page_directly("1002");
        use confed_api::ConfluenceClient;
        h.mock
            .move_page_to(
                &confed_api::PageId::new("1003"),
                confed_api::MovePosition::Append,
                &confed_api::PageId::new("2001"),
            )
            .await
            .unwrap();
        h.mock
            .remote_edit("1001", "<p>Alpha, edited on the server.</p>");

        let report = PullOptions {
            report_blocked: true,
            ..PullOptions::everything()
        };
        let outcome = h.engine.pull(&mut h.ws, &report).await.expect("pull");
        assert!(
            h.read("Alpha.md").contains("edited on the server"),
            "the rest is pulled"
        );
        let blocked: Vec<&str> = outcome
            .skipped_dirty
            .iter()
            .map(|b| b.path.as_str())
            .collect();
        assert_eq!(blocked, ["Beta.md", "Gamma.md"], "{outcome:?}");
        assert!(outcome.skipped_dirty[0]
            .reason
            .contains("removed on the server"));
        assert!(h.read("Beta.md").contains("Unpushed work."));

        let err = h
            .engine
            .pull(&mut h.ws, &PullOptions::everything())
            .await
            .expect_err("blocked");
        assert_eq!(err.exit_code(), confed_core::ExitCode::State);
        let said = format!("{err} {}", err.hint().unwrap_or_default());
        assert!(
            said.contains("Beta.md (1002)") && said.contains("--keep-local"),
            "{said}"
        );

        std::fs::remove_file(h.path("Beta.md")).unwrap();
        let outcome = h.engine.pull(&mut h.ws, &report).await.expect("pull");
        let blocked: Vec<&str> = outcome
            .skipped_dirty
            .iter()
            .map(|b| b.path.as_str())
            .collect();
        assert_eq!(blocked, ["Gamma.md"], "Beta is forgotten: {outcome:?}");
        assert!(h.ws.state().get_page("1002").unwrap().is_none());
    }
);

// A page taken to the top of the space is placed beside a page that really
// is at the top — not beside one in a folder, which would put it in there.
both_flavors!(
    moving_to_the_top_never_lands_in_a_folder,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Alpha", None, "<p>Alpha.</p>");
        h.mock
            .seed_page("1002", "Child", Some("1001"), "<p>Child.</p>");
        h.mock.seed_page(
            "1003",
            "Zeta",
            None,
            "<p>In a folder, and last by title.</p>",
        );
        h.mock.put_in_folder("1003", "7001");
        h.pull().await;

        let file = h.read("Alpha/Child.md");
        let file: Vec<&str> = file
            .lines()
            .filter(|l| !l.starts_with("parent_id:"))
            .collect();
        h.write("Alpha/Child.md", &(file.join("\n") + "\n"));
        let outcome = h.push().await;
        assert!(outcome.failed.is_empty(), "{outcome:?}");
        assert_eq!(h.mock.page_parent("1002"), None, "at the top");
        assert_eq!(h.mock.page_folder("1002"), None, "and not in the folder");
    }
);

// A comment with a mention or a link to a page in the workspace reads as
// Markdown in comments.md, the way the page body does — not as a raw
// `confluence` block.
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
            confed_api::CommentKind::Footer,
        );
        h.pull().await;
        let sidecar = h.read(".Notes/comments.md");
        assert!(!sidecar.contains("```confluence"), "{sidecar}");
        assert!(sidecar.contains("Glossary.md"), "{sidecar}");
        assert!(sidecar.contains("Dana"), "{sidecar}");
    }
);

// A page left conflicted by one pull is still conflicted at the next, and
// that pull says so (exit 4 from the CLI) rather than reading as up to date.
both_flavors!(
    a_pull_lists_a_page_still_conflicted,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Shared.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Other.</p>");
        h.pull().await;
        h.write("Doc.md", &h.read("Doc.md").replace("Shared.", "Ours."));
        h.mock.remote_edit("1001", "<p>Theirs.</p>");
        assert_eq!(h.pull().await.conflicted.len(), 1);

        let again = h.pull().await;
        let still: Vec<&str> = again.conflicted.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(still, ["Doc.md"], "{again:?}");
        let other = PullOptions {
            scope: vec!["Other.md".into()],
            ..PullOptions::everything()
        };
        let scoped = h.engine.pull(&mut h.ws, &other).await.expect("pull");
        assert!(scoped.conflicted.is_empty(), "out of scope: {scoped:?}");
    }
);

// Confluence cannot store a label with a space (Cloud splits it in two):
// push refuses it before sending anything, naming the label and the file.
both_flavors!(
    a_label_with_a_space_is_refused_before_anything_is_sent,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.pull().await;
        let file = h
            .read("Doc.md")
            .replace("labels: []", "labels:\n- team handbook");
        h.write("Doc.md", &file);
        h.edit_body("Doc.md", "\nAn edit.\n");
        let before = h.mock.mutating_calls().len();
        let opts = PushOptions {
            with_comments: true,
            ..Default::default()
        };
        let err = h.engine.push(&mut h.ws, &opts).await.expect_err("refused");
        assert_eq!(err.exit_code(), confed_core::ExitCode::Usage);
        assert!(
            err.to_string().contains("\"team handbook\"") && err.to_string().contains("Doc.md")
        );
        assert_eq!(h.mock.mutating_calls().len(), before, "nothing sent");
    }
);

// `only_attachment` (what `attach --rm --push` uses) pushes that file's
// change and nothing else: not another staged deletion on the page, not the
// page's own unpushed edit.
both_flavors!(
    one_attachment_is_pushed_alone,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.mock.attach_directly("1001", "a.txt", b"a");
        h.mock.attach_directly("1001", "b.txt", b"b");
        h.pull().await;
        std::fs::remove_file(h.path(".Doc/a.txt")).unwrap();
        std::fs::remove_file(h.path(".Doc/b.txt")).unwrap();
        h.edit_body("Doc.md", "\nNot for now.\n");

        let opts = PushOptions {
            scope: vec!["Doc.md".into()],
            with_attachments: true,
            allow_attachment_delete: true,
            only_attachment: Some(".Doc/a.txt".into()),
            ..Default::default()
        };
        let outcome = h.engine.push(&mut h.ws, &opts).await.expect("push");
        assert_eq!(outcome.attachments_deleted, [".Doc/a.txt"], "{outcome:?}");
        assert!(outcome.pushed.is_empty(), "{outcome:?}");
        use confed_api::ConfluenceClient;
        let left = h
            .mock
            .list_attachments(&confed_api::PageId::new("1001"))
            .await
            .unwrap();
        assert_eq!(
            left.iter().map(|a| a.filename.as_str()).collect::<Vec<_>>(),
            ["b.txt"]
        );
        assert_eq!(h.status("1001"), PageState::Modified, "the edit waits");
    }
);

// A draft the server refuses is one failure, not the whole push: the page
// edits and other comments pushed alongside are still reported, and the
// refused draft is listed in `failed` (exit 8 from the CLI) and kept.
both_flavors!(
    a_refused_draft_is_one_failure_not_the_whole_push,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Teams", None, "<p>The platform team owns it.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Other.</p>");
        h.pull().await;
        let file = h.read("Teams.md").replace(
            "The platform team owns it.",
            "The <!--c new Still right?-->platform team<!--/c new--> owns it.",
        );
        h.write("Teams.md", &file);
        h.edit_body("Other.md", "\nAn edit.\n");
        h.mock.refuse_inline_comments(true);

        let outcome = h.push().await;
        assert_eq!(outcome.pushed.len(), 1, "the edit still went: {outcome:?}");
        assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
        assert_eq!(outcome.failed[0].page_id, "1001");
        assert!(
            h.read("Teams.md").contains("<!--c new"),
            "the draft is kept"
        );
    }
);

// An archived page drops out of the listing of current pages, as on Cloud.
// A workspace treats it as removed — as a fresh clone, which does not have
// it, would: its file goes when clean, and it is named when it has edits.
both_flavors!(
    an_archived_page_leaves_the_workspace,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Old", None, "<p>Old.</p>");
        h.mock.seed_page("1002", "Edited", None, "<p>Edited.</p>");
        h.pull().await;
        h.edit_body("Edited.md", "\nLocal work.\n");
        h.mock.archive_page("1001");
        h.mock.archive_page("1002");

        let report = PullOptions {
            report_blocked: true,
            ..PullOptions::everything()
        };
        let outcome = h.engine.pull(&mut h.ws, &report).await.expect("pull");
        assert!(!h.path("Old.md").exists(), "{outcome:?}");
        assert_eq!(outcome.deleted.len(), 1, "{outcome:?}");
        let blocked: Vec<&str> = outcome
            .skipped_dirty
            .iter()
            .map(|b| b.path.as_str())
            .collect();
        assert_eq!(blocked, ["Edited.md"]);
        assert!(h.read("Edited.md").contains("Local work."));
    }
);

// A workspace bound to part of a space (`--root`) lets go of a page that
// leaves that part, as if it were removed — not a frozen copy.
both_flavors!(
    a_page_that_leaves_the_scope_leaves_the_workspace,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Root", None, "<p>Root.</p>");
        h.mock
            .seed_page("1002", "Inside", Some("1001"), "<p>Inside.</p>");
        h.mock
            .seed_page("1003", "Elsewhere", None, "<p>Elsewhere.</p>");
        h.ws.state().set_meta("scope_root", "1001").unwrap();
        h.pull().await;
        assert!(h.path("Root/Inside.md").exists());
        assert!(!h.path("Elsewhere.md").exists());

        use confed_api::ConfluenceClient;
        h.mock
            .move_page_to(
                &confed_api::PageId::new("1002"),
                confed_api::MovePosition::Append,
                &confed_api::PageId::new("1003"),
            )
            .await
            .unwrap();
        let outcome = h.pull().await;
        assert!(!h.path("Root/Inside.md").exists(), "{outcome:?}");
        assert!(h.ws.state().get_page("1002").unwrap().is_none());
    }
);

// Two new pages that link to each other, created in one push, both end up
// with page links: the one created first gets its link once the other
// exists. A relative `.md` link to nothing is a warning, in the dry run
// too, naming the file and the link.
both_flavors!(
    new_pages_linking_each_other_keep_their_links,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Home", None, "<p>Home.</p>");
        h.pull().await;
        h.write(
            "Pair A.md",
            "---\ntitle: Pair A\nlabels: []\n---\n\nSee [B](<Pair B.md>).\n",
        );
        h.write(
            "Pair B.md",
            "---\ntitle: Pair B\nlabels: []\n---\n\nSee [A](<Pair A.md>) and [gone](Missing.md).\n",
        );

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

        let outcome = h.push().await;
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
        assert!(h.pull().await.is_empty(), "nothing left to bring in");
    }
);

// A comment across formatting keeps its place through a pull without
// comments: the next pull with them shows its mark again.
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
            .seed_comment("1001", "<p>Why bold?</p>", confed_api::CommentKind::Inline);
        h.mock
            .set_comment_anchor(&id, "bold words inside and more", "m-9");
        h.pull().await;
        assert!(
            h.read("Notes.md").contains(&format!("<!--c {id}")),
            "{}",
            h.read("Notes.md")
        );

        let without = PullOptions {
            with_attachments: true,
            ..Default::default()
        };
        h.engine.pull(&mut h.ws, &without).await.expect("pull");
        h.pull().await;
        let file = h.read("Notes.md");
        assert!(
            file.contains(&format!("<!--c {id}")),
            "placed again: {file}"
        );
    }
);

// A label change alone is not a body change: no new version, no `body` op,
// in the dry run or the push.
both_flavors!(
    a_labels_only_change_saves_no_version,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.pull().await;
        h.write(
            "Doc.md",
            &h.read("Doc.md").replace("labels: []", "labels:\n- draft"),
        );

        let dry = PushOptions {
            dry_run: true,
            ..Default::default()
        };
        let planned = h.engine.push(&mut h.ws, &dry).await.expect("dry run");
        assert_eq!(planned.pushed[0].ops, ["labels"], "{planned:?}");

        let outcome = h.push().await;
        assert_eq!(outcome.pushed[0].ops, ["labels"], "{outcome:?}");
        assert_eq!(outcome.pushed[0].to_version, Some(1), "{outcome:?}");
        assert_eq!(h.mock.page_version("1001"), Some(1));
        assert!(
            !h.mock.calls().iter().any(|c| c.starts_with("update_page")),
            "{:?}",
            h.mock.calls()
        );
        assert!(h.mock.calls().iter().any(|c| c == "add_label:1001:draft"));
        assert_eq!(h.status("1001"), PageState::Unchanged);
    }
);

// A `page_id` edited by hand is tampering, not a deletion: push --allow-delete
// must not take the real page down.
both_flavors!(
    a_hand_edited_page_id_is_tampering_not_a_deletion,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.pull().await;
        h.write(
            "Doc.md",
            &h.read("Doc.md")
                .replace("page_id: '1001'", "page_id: '9999'"),
        );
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

// A line named for a mark counts from the top of the file, frontmatter
// included, as an editor numbers it.
both_flavors!(
    mark_lines_count_from_the_top_of_the_file,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>First.</p><p>Second.</p>");
        h.pull().await;
        let file = h
            .read("Doc.md")
            .replace("Second.", "Sec<!--c new-->ond<!--/c new-->.");
        let line = file.lines().position(|l| l.contains("<!--c new")).unwrap() + 1;
        h.write("Doc.md", &file);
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

// A workspace bound to a page (`--root`) has the pages in a folder under it
// too: a folder is a container on the way down, not the end of the subtree.
both_flavors!(
    a_root_scope_reaches_through_folders,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Root", None, "<p>Root.</p>");
        h.mock
            .seed_page("1002", "Filed", None, "<p>In a folder under Root.</p>");
        h.mock
            .seed_page("1003", "Elsewhere", None, "<p>Elsewhere.</p>");
        h.mock.seed_folder("7001", "1001");
        h.mock.put_in_folder("1002", "7001");
        h.ws.state().set_meta("scope_root", "1001").unwrap();
        h.pull().await;
        assert!(
            h.ws.state().get_page("1002").unwrap().is_some(),
            "the page in the folder"
        );
        assert!(h.ws.state().get_page("1003").unwrap().is_none());
    }
);

// With `.state.db` lost and rebuilt by a fetch, a page whose file is there is
// listed once — as that file — not again as new on the server.
both_flavors!(
    a_rebuilt_state_lists_each_page_once,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.pull().await;
        h.ws.state().delete_page("1001").unwrap();
        h.engine
            .fetch(&mut h.ws, &Default::default())
            .await
            .unwrap();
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

// The server stores an untouched macro with its parameters in another
// order after a push: the file takes the server's text, and the macro is
// not taken for edited and sent again by the next push.
both_flavors!(
    a_macro_the_server_reorders_is_not_sent_again,
    |mut h: Harness| async move {
        h.mock.seed_page(
        "1001",
        "Doc",
        None,
        "<ac:structured-macro ac:name=\"jira\" ac:macro-id=\"m-1\"><ac:parameter ac:name=\"key\">ENG-1</ac:parameter><ac:parameter ac:name=\"server\">System</ac:parameter></ac:structured-macro><p>Text.</p>",
    );
        h.pull().await;
        h.mock.reorder_macro_parameters(true);
        h.write("Doc.md", &h.read("Doc.md").replace("Text.", "Edited text."));
        h.push().await;
        assert!(h
            .mock
            .page_body("1001")
            .unwrap()
            .contains("\"server\">System</ac:parameter><ac:parameter ac:name=\"key\""));
        assert_eq!(h.status("1001"), PageState::Unchanged);
        let calls = h.mock.calls().len();
        h.push().await;
        assert_eq!(
            h.mock.calls().len(),
            calls,
            "nothing to send: {:?}",
            h.mock.calls()
        );

        // An edit elsewhere copies the macro as the server has it.
        h.mock.reorder_macro_parameters(false);
        let before = h.mock.page_body("1001").unwrap();
        let macro_end = before.find("<p>").unwrap();
        h.write(
            "Doc.md",
            &h.read("Doc.md").replace("Edited text.", "Edited again."),
        );
        h.push().await;
        let after = h.mock.page_body("1001").unwrap();
        assert_eq!(
            &after[..macro_end],
            &before[..macro_end],
            "the macro is copied, not rewritten"
        );
    }
);

// Cloud names a page's author by account id; the file says who it is.
#[tokio::test]
async fn a_cloud_author_is_named_in_the_file() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock.seed_user("557058:aaaa", "alice", "Alice Ng");
    h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
    h.mock.set_page_author("1001", "557058:aaaa");
    h.pull().await;
    let file = h.read("Doc.md");
    assert!(file.contains("author: Alice Ng"), "{file}");
    assert_eq!(h.status("1001"), PageState::Unchanged);
}

// An edit of a page whose body was empty, typed after a blank line: the file
// confed writes back drops leading blank lines, so the base must not count
// them, or the page reads as modified after every push.
both_flavors!(
    an_edit_after_a_blank_line_leaves_the_page_clean,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Empty", None, "");
        h.pull().await;
        h.edit_body("Empty.md", "\nFirst words on an empty page.\n");
        let pushed = h.push().await;
        assert_eq!(pushed.pushed.len(), 1, "{pushed:?}");
        assert_eq!(
            h.status("1001"),
            PageState::Unchanged,
            "{}",
            h.read("Empty.md")
        );
    }
);

// Cloud names the author of what a push creates by account id. The page's
// frontmatter and the posted comment's mark show the name, as they do for
// what a pull brings in.
#[tokio::test]
async fn what_a_push_creates_on_cloud_names_its_author() {
    let mut h = Harness::new(Flavor::Cloud);
    h.mock
        .seed_page("1001", "Notes", None, "<p>Some text here.</p>");
    h.pull().await;
    h.write(
        "Fresh.md",
        "---\ntitle: Fresh\nlabels: []\n---\n\nNew page.\n",
    );
    let body = h
        .read("Notes.md")
        .replace("text here", "<!--c new A remark.-->text<!--/c new--> here");
    h.write("Notes.md", &body);

    let pushed = h.push().await;
    assert_eq!(pushed.created.len(), 1, "{pushed:?}");
    assert_eq!(pushed.comments_added.len(), 1, "{pushed:?}");
    let fresh = h.read("Fresh.md");
    assert!(fresh.contains("author: Test User"), "{fresh}");
    let notes = h.read("Notes.md");
    assert!(notes.contains("Test User: A remark."), "{notes}");
    assert!(
        !fresh.contains("acc-1") && !notes.contains("acc-1"),
        "no account id shown"
    );

    // Read back by a pull, or by `comment list --refresh`, they stay named.
    h.pull().await;
    let notes = h.read("Notes.md");
    assert!(
        notes.contains("Test User: A remark.") && !notes.contains("acc-1"),
        "pulled: {notes}"
    );
    h.engine.refresh_comments(&mut h.ws, "1001").await.unwrap();
    let notes = h.read("Notes.md");
    assert!(
        notes.contains("Test User: A remark.") && !notes.contains("acc-1"),
        "refreshed: {notes}"
    );
}
