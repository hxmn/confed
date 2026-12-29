use crate::workspace_harness::{both_flavors, Harness};
use confed_api::{ConfluenceClient, PageId};
use confed_core::sync::{PullOptions, PushOptions};
use confed_core::worktree::PageState;

both_flavors!(
    labels_survive_a_listing_that_carries_none,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Guide", None, "<p>Guide.</p>");
        for label in ["guide", "team"] {
            h.mock.add_label(&PageId::new("1001"), label).await.unwrap();
        }
        h.mock.remote_edit("1001", "<p>Guide, edited.</p>");
        h.pull().await.unwrap();
        for _ in 0..2 {
            h.fetch().await.unwrap();
        }
        h.pull().await.unwrap();
        let file = h.read("Guide.md").unwrap();
        assert!(file.contains("guide") && file.contains("team"), "{file}");
        let mut stored = h.ws.state().get_remote("1001").unwrap().unwrap().labels;
        stored.sort();
        assert_eq!(stored, ["guide", "team"]);
    }
);

both_flavors!(
    a_label_that_only_changes_case_is_no_change,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Guide", None, "<p>Guide.</p>");
        h.mock
            .add_label(&PageId::new("1001"), "guide")
            .await
            .unwrap();
        h.mock.remote_edit("1001", "<p>Guide.</p>");
        h.pull().await.unwrap();
        let file = h.read("Guide.md").unwrap();
        assert!(file.contains("- guide"), "{file}");
        h.write("Guide.md", &file.replace("- guide", "- Guide"))
            .unwrap();

        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
        let calls = h.mock.mutating_calls().len();
        assert!(h.push().await.unwrap().pushed.is_empty());
        assert_eq!(h.mock.mutating_calls().len(), calls, "nothing was sent");
    }
);

both_flavors!(
    a_label_failure_after_an_update_keeps_the_base_in_step,
    |mut h: Harness| async move {
        let id = h.mock.seed_page("1001", "Labelled", None, "<p>Body.</p>");
        h.pull().await.unwrap();
        let file = h
            .read("Labelled.md")
            .unwrap()
            .replace("labels: []", "labels:\n- added");
        h.write("Labelled.md", &format!("{file}\nФраза 1.\n"))
            .unwrap();

        h.mock.refuse_labels(true);
        let outcome = h.push().await.unwrap();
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
            h.status("1001").unwrap(),
            PageState::Modified,
            "the labels are still to send"
        );

        h.mock.refuse_labels(false);
        let outcome = h.push().await.unwrap();
        assert!(outcome.failed.is_empty(), "{outcome:?}");
        assert!(h
            .engine
            .client()
            .get_labels(&id)
            .await
            .unwrap()
            .contains(&"added".to_string()));
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
    }
);

both_flavors!(
    labels_sync_in_both_directions,
    |mut h: Harness| async move {
        let id = h.mock.seed_page("1001", "Labelled", None, "<p>Body.</p>");
        h.engine.client().add_label(&id, "existing").await.unwrap();
        h.pull().await.unwrap();
        assert!(h.read("Labelled.md").unwrap().contains("existing"));

        let file = h
            .read("Labelled.md")
            .unwrap()
            .replace("- existing", "- existing\n- added");
        h.write("Labelled.md", &file).unwrap();

        let outcome = h.push().await.unwrap();
        assert!(outcome.pushed[0].ops.iter().any(|o| o == "labels"));
        let labels = h.engine.client().get_labels(&id).await.unwrap();
        assert!(labels.contains(&"added".to_string()), "got {labels:?}");
        assert!(labels.contains(&"existing".to_string()));
    }
);

both_flavors!(
    a_label_changed_on_the_server_reaches_the_file,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.mock
            .add_label(&PageId::new("1001"), "draft")
            .await
            .unwrap();
        h.pull().await.unwrap();
        assert!(
            h.read("Doc.md").unwrap().contains("- draft"),
            "{}",
            h.read("Doc.md").unwrap()
        );

        let id = PageId::new("1001");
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
        let file = h.read("Doc.md").unwrap();
        assert!(
            file.contains("- urgent") && !file.contains("- draft"),
            "{outcome:?}\n{file}"
        );
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);

        h.mock.add_label(&id, "later").await.unwrap();
        let force = PullOptions {
            force: true,
            ..PullOptions::everything()
        };
        h.engine.pull(&mut h.ws, &force).await.expect("pull");
        assert!(h.read("Doc.md").unwrap().contains("- later"));
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
    }
);

both_flavors!(
    a_label_with_a_space_is_refused_before_anything_is_sent,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.pull().await.unwrap();
        let file = h
            .read("Doc.md")
            .unwrap()
            .replace("labels: []", "labels:\n- team handbook");
        h.write("Doc.md", &file).unwrap();
        h.edit_body("Doc.md", "\nAn edit.\n").unwrap();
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

both_flavors!(
    a_labels_only_change_saves_no_version,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.pull().await.unwrap();
        h.write(
            "Doc.md",
            &h.read("Doc.md")
                .unwrap()
                .replace("labels: []", "labels:\n- draft"),
        )
        .unwrap();

        let dry = PushOptions {
            dry_run: true,
            ..Default::default()
        };
        let planned = h.engine.push(&mut h.ws, &dry).await.expect("dry run");
        assert_eq!(planned.pushed[0].ops, ["labels"], "{planned:?}");

        let outcome = h.push().await.unwrap();
        assert_eq!(outcome.pushed[0].ops, ["labels"], "{outcome:?}");
        assert_eq!(outcome.pushed[0].to_version, Some(1), "{outcome:?}");
        assert_eq!(h.mock.page_version("1001"), Some(1));
        assert!(
            !h.mock.calls().iter().any(|c| c.starts_with("update_page")),
            "{:?}",
            h.mock.calls()
        );
        assert!(h.mock.calls().iter().any(|c| c == "add_label:1001:draft"));
        assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
    }
);
