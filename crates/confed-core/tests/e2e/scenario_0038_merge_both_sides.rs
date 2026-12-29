use crate::workspace_harness::{both_flavors, Harness};
use confed_api::Flavor;
use confed_core::state::SyncState;
use confed_core::sync::{PullOptions, PushOptions};
use confed_core::workspace::Workspace;
use confed_core::worktree::PageState;

both_flavors!(
    a_remote_edit_leaves_the_page_behind_until_pulled,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Notes", None, "<p>One.</p>");
        h.pull().await.unwrap();

        h.mock
            .remote_edit("1001", "<p>One.</p><p>Two, added on the server.</p>");
        h.fetch().await.unwrap();
        assert_eq!(h.status("1001").unwrap(), PageState::Behind);

        let outcome = h.pull().await.unwrap();
        assert!(h
            .read("Notes.md")
            .unwrap()
            .contains("Two, added on the server"));
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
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
        h.pull().await.unwrap();

        let file = h
            .read("Doc.md")
            .unwrap()
            .replace("Third.", "Third, edited locally.");
        h.write("Doc.md", &file).unwrap();
        h.mock.remote_edit(
            "1001",
            "<p>First, edited on the server.</p><p>Second.</p><p>Third.</p>",
        );

        h.fetch().await.unwrap();
        assert_eq!(h.status("1001").unwrap(), PageState::Diverged);

        let outcome = h.pull().await.unwrap();
        assert_eq!(
            outcome.merged.len(),
            1,
            "a non-overlapping divergence merges cleanly"
        );
        assert!(outcome.conflicted.is_empty());

        let merged = h.read("Doc.md").unwrap();
        assert!(
            merged.contains("Third, edited locally."),
            "our edit survives"
        );
        assert!(
            merged.contains("First, edited on the server."),
            "their edit is taken"
        );
        assert!(!merged.contains("<<<<<<<"), "no conflict markers: {merged}");

        assert_eq!(h.status("1001").unwrap(), PageState::Modified);
        assert_eq!(
            h.push().await.unwrap().pushed.len(),
            1,
            "the merge is pushed"
        );
        let body = h.mock.page_body("1001").expect("page");
        assert!(body.contains("Third, edited locally."), "{body}");
        assert!(body.contains("First, edited on the server."), "{body}");

        h.mock
            .remote_edit("1001", &body.replace("Second.", "Second, again."));
        h.pull().await.unwrap();
        let file = h.read("Doc.md").unwrap();
        assert!(file.contains("Third, edited locally."), "{file}");
        assert!(file.contains("Second, again."), "{file}");
    }
);

both_flavors!(
    markers_in_a_clean_page_are_not_pushed,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>Shared sentence.</p>");
        h.pull().await.unwrap();
        let before = h.mock.page_body("1001").unwrap();

        let file = h.read("Doc.md").unwrap().replace(
        "Shared sentence.",
        "<<<<<<< local\nOurs.\n||||||| base\nShared sentence.\n=======\nTheirs.\n>>>>>>> remote (v2)",
    );
        h.write("Doc.md", &file).unwrap();
        assert_eq!(h.status("1001").unwrap(), PageState::Modified);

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

        let push = h.push().await.unwrap();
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
    a_local_parent_change_survives_a_merge,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "A", None, "<p>A.</p>");
        h.mock.seed_page("1002", "B", None, "<p>B.</p>");
        h.mock
            .seed_page("1003", "Child", Some("1001"), "<p>First.</p><p>Second.</p>");
        h.pull().await.unwrap();

        let file = h
            .read("A/Child.md")
            .unwrap()
            .replace("parent_id: '1001'", "parent_id: '1002'");
        assert!(file.contains("parent_id: '1002'"), "{file}");
        h.write("A/Child.md", &file).unwrap();
        h.mock
            .remote_edit("1003", "<p>First, edited on the server.</p><p>Second.</p>");

        let outcome = h.pull().await.unwrap();
        assert_eq!(outcome.merged.len(), 1, "{outcome:?}");
        let merged = h.read("A/Child.md").unwrap();
        assert!(
            merged.contains("parent_id: '1002'"),
            "the local parent is kept: {merged}"
        );
        assert!(merged.contains("First, edited on the server."), "{merged}");
        assert_eq!(h.status("1003").unwrap(), PageState::Modified);
    }
);

both_flavors!(
    a_title_changed_on_both_sides_is_a_warning,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>First.</p><p>Second.</p>");
        h.pull().await.unwrap();
        h.write(
            "Doc.md",
            &h.read("Doc.md")
                .unwrap()
                .replace("title: Doc", "title: Ours")
                .replace("Second.", "Second, ours."),
        )
        .unwrap();
        h.mock.rename_page("1001", "Theirs");
        h.mock
            .remote_edit("1001", "<p>First, theirs.</p><p>Second.</p>");
        let pull = h.pull().await.unwrap();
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
    overlapping_edits_conflict_and_block_push,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Doc", None, "<p>Shared sentence.</p>");
        h.pull().await.unwrap();

        let file = h
            .read("Doc.md")
            .unwrap()
            .replace("Shared sentence.", "Our version of the sentence.");
        h.write("Doc.md", &file).unwrap();
        h.mock
            .remote_edit("1001", "<p>Their version of the sentence.</p>");

        h.fetch().await.unwrap();
        let outcome = h.pull().await.unwrap();
        assert_eq!(outcome.conflicted.len(), 1, "an overlapping edit conflicts");

        let conflicted = h.read("Doc.md").unwrap();
        assert!(conflicted.contains("<<<<<<< local"), "{conflicted}");
        assert!(conflicted.contains("||||||| base"));
        assert!(conflicted.contains(">>>>>>> remote"));
        assert_eq!(h.status("1001").unwrap(), PageState::Conflicted);

        let before = h.mock.page_body("1001").unwrap();
        let push = h.push().await.unwrap();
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

        let again = h.pull().await.unwrap();
        assert!(
            again.merged.is_empty(),
            "nothing to merge: {:?}",
            again.merged
        );
        assert_eq!(h.status("1001").unwrap(), PageState::Conflicted);
        assert!(h.read("Doc.md").unwrap().contains("<<<<<<< local"));
        let push = h.push().await.unwrap();
        assert!(push.pushed.is_empty(), "still refused after a second pull");
        assert_eq!(h.mock.page_body("1001").unwrap(), before);

        h.mock
            .remote_edit("1001", "<p>Their version of the sentence, again.</p>");
        let third = h.pull().await.unwrap();
        assert!(third.merged.is_empty());
        assert_eq!(h.status("1001").unwrap(), PageState::Conflicted);
        assert!(h.read("Doc.md").unwrap().contains("<<<<<<< local"));
    }
);

both_flavors!(
    a_stale_base_is_refused_until_the_page_is_pulled,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Text.</p>");
        h.pull().await.unwrap();

        h.edit_body("Doc.md", "\nLocal addition.\n").unwrap();
        h.mock.remote_edit("1001", "<p>Text changed elsewhere.</p>");
        h.fetch().await.unwrap();

        let push = h.push().await.unwrap();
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

#[tokio::test]
async fn a_conflicted_page_stays_conflicted_across_reopen() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Doc", None, "<p>Shared.</p>");
    h.pull().await.unwrap();

    let file = h.read("Doc.md").unwrap().replace("Shared.", "Ours.");
    h.write("Doc.md", &file).unwrap();
    h.mock.remote_edit("1001", "<p>Theirs.</p>");
    h.fetch().await.unwrap();
    h.pull().await.unwrap();

    let root = h.ws.root().to_path_buf();
    let reopened = Workspace::open(&root).expect("reopen");
    let record = reopened.state().get_page("1001").unwrap().unwrap();
    assert_eq!(record.sync_state, SyncState::Conflicted);
}

both_flavors!(
    a_pull_lists_a_page_still_conflicted,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Shared.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Other.</p>");
        h.pull().await.unwrap();
        h.write(
            "Doc.md",
            &h.read("Doc.md").unwrap().replace("Shared.", "Ours."),
        )
        .unwrap();
        h.mock.remote_edit("1001", "<p>Theirs.</p>");
        assert_eq!(h.pull().await.unwrap().conflicted.len(), 1);

        let again = h.pull().await.unwrap();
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
