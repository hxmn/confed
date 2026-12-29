use crate::workspace_harness::{both_flavors, Harness};
use confed_api::{CommentKind, Flavor};
use confed_core::sync::PullOptions;
use confed_core::worktree::PageState;
use std::path::Path;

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

        let outcome = h.pull().await.unwrap();
        assert_eq!(outcome.created.len(), 3, "every page becomes a file");

        assert!(h.path("Team Handbook.md").exists());
        assert!(h.path("Team Handbook/Onboarding.md").exists());
        assert!(h.path("Team Handbook/Onboarding/Week One.md").exists());

        let file = h.read("Team Handbook/Onboarding.md").unwrap();
        assert!(file.contains("title: Onboarding"));
        assert!(file.contains("page_id: '1002'") || file.contains("page_id: \"1002\""));
        assert!(file.contains("First week checklist"));

        let again = h.pull().await.unwrap();
        assert!(
            again.is_empty(),
            "re-pulling should change nothing: {again:?}"
        );
        assert_eq!(h.status("1002").unwrap(), PageState::Unchanged);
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
        h.pull().await.unwrap();
        assert_eq!(h.status("1002").unwrap(), PageState::Unchanged);
        assert_eq!(h.status("1003").unwrap(), PageState::Unchanged);
    }
);

#[tokio::test]
async fn pages_that_swap_titles_still_pull() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Alpha", None, "<p>First page.</p>");
    h.mock
        .seed_page("1002", "Beta", None, "<p>Second page.</p>");
    h.pull().await.unwrap();
    assert!(h.path("Alpha.md").exists() && h.path("Beta.md").exists());

    h.mock.rename_page("1001", "Beta");
    h.mock.rename_page("1002", "Alpha");

    let outcome = h.pull().await.unwrap();
    assert!(
        outcome.skipped_dirty.is_empty(),
        "nothing is blocked: {outcome:?}"
    );
    assert_eq!(
        outcome.moved.len(),
        2,
        "both files follow their page's new title"
    );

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
    assert!(h.read(&alpha.local_path).unwrap().contains("First page."));
    assert!(h.read(&beta.local_path).unwrap().contains("Second page."));
}

#[tokio::test]
async fn a_locally_renamed_file_keeps_its_name_through_a_server_rename() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Original", None, "<p>Body.</p>");
    h.pull().await.unwrap();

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
    let record = h.ws.state().get_page("1001").unwrap().unwrap();
    assert_eq!(record.local_path, "My Preferred Name.md");

    h.mock.rename_page("1001", "Renamed On Server");
    h.pull().await.unwrap();

    assert!(
        h.path("My Preferred Name.md").exists(),
        "the chosen filename survives"
    );
    assert!(!h.path("Renamed On Server.md").exists());
    assert!(
        h.read("My Preferred Name.md")
            .unwrap()
            .contains("title: Renamed On Server"),
        "but the title follows the server"
    );
}

#[tokio::test]
async fn a_renamed_page_brings_its_sidecar_along() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock.seed_page("1001", "Before", None, "<p>Body.</p>");
    h.mock
        .seed_comment("1001", "<p>A comment.</p>", CommentKind::Footer);
    h.pull().await.unwrap();
    assert!(h.path(".Before/comments.md").exists());

    h.mock.rename_page("1001", "After");
    h.pull().await.unwrap();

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
        h.pull().await.unwrap();
        assert!(h.path("Model A/Child.md").exists());

        h.mock.rename_page("1001", "X / A");
        let pull = h.pull().await.unwrap();
        assert!(h.path("X - A.md").exists(), "{pull:?}");
        assert!(h.path("X - A/Child.md").exists(), "{pull:?}");
        assert!(h.path("X - A/Child/Grandchild.md").exists(), "{pull:?}");
        assert!(!h.path("Model A").exists(), "the old folder is gone");
        assert!(
            h.read("X - A.md").unwrap().contains("(<X - A/Child.md>)"),
            "{}",
            h.read("X - A.md").unwrap()
        );
        for id in ["1001", "1002", "1003"] {
            assert_eq!(h.status(id).unwrap(), PageState::Unchanged, "{id}");
        }
    }
);

both_flavors!(
    a_server_rename_onto_a_siblings_file_takes_nothing,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Planning", None, "<p>Plan body.</p>");
        h.mock
            .seed_page("1002", "Q3-Q4", None, "<p>Quarter body.</p>");
        h.pull().await.unwrap();
        h.edit_body("Q3-Q4.md", "\nAn unpushed edit.\n").unwrap();

        h.mock.rename_page("1001", "Q3*Q4");
        let outcome = h.pull().await.unwrap();
        let sibling = h.read("Q3-Q4.md").unwrap();
        assert!(
            sibling.contains("An unpushed edit."),
            "{outcome:?}\n{sibling}"
        );
        assert!(sibling.contains("page_id: '1002'"), "{sibling}");
        assert_eq!(h.status("1002").unwrap(), PageState::Modified);
        let renamed = h.ws.state().get_page("1001").unwrap().unwrap().local_path;
        assert_ne!(renamed, "Q3-Q4.md");
        assert!(h.read(&renamed).unwrap().contains("Q3*Q4"), "{renamed}");
        assert!(!h.path("Planning.md").exists());
    }
);

both_flavors!(
    a_new_page_never_takes_a_tracked_siblings_name,
    |mut h: Harness| async move {
        h.mock.seed_page("1002", "nul", None, "<p>Device name.</p>");
        h.pull().await.unwrap();
        assert!(h.path("nul-page.md").exists());

        h.mock.seed_page("1003", "Nul-page", None, "<p>New.</p>");
        let outcome = h.pull().await.unwrap();
        assert!(outcome.warnings.is_empty(), "{outcome:?}");
        assert!(h.read("nul-page.md").unwrap().contains("page_id: '1002'"));
        let new = h.ws.state().get_page("1003").unwrap().unwrap().local_path;
        assert!(new.contains('~'), "{new}");
        let files: Vec<_> = std::fs::read_dir(h.ws.root())
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| Path::new(n).extension().is_some_and(|e| e == "md"))
            .collect();
        assert_eq!(files.len(), 2, "one file per page: {files:?}");
        assert!(h.pull().await.unwrap().is_empty());
    }
);

both_flavors!(
    a_page_renamed_on_the_server_pulls_by_its_old_path,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Home", None, "<p>Home.</p>");
        h.mock
            .seed_page("1002", "Delta", Some("1001"), "<p>Delta.</p>");
        h.pull().await.unwrap();
        h.mock.rename_page("1002", "Delta Renamed");

        let named = PullOptions {
            scope: vec!["Home/Delta.md".into()],
            ..PullOptions::everything()
        };
        let outcome = h.engine.pull(&mut h.ws, &named).await.expect("pull");
        assert_eq!(outcome.updated.len(), 1, "{outcome:?}");
        assert!(h.path("Home/Delta Renamed.md").exists());
        assert!(!h.path("Home/Delta.md").exists());
        assert_eq!(h.status("1002").unwrap(), PageState::Unchanged);
    }
);

#[tokio::test]
async fn pull_reports_progress() {
    let recorder = std::sync::Arc::new(confed_core::progress::RecordingProgress::new());
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.engine = h
        .engine
        .with_progress(std::sync::Arc::clone(&recorder) as confed_core::progress::ProgressRef);

    h.mock.seed_page("1001", "Alpha", None, "<p>One.</p>");
    h.mock.seed_page("1002", "Beta", None, "<p>Two.</p>");
    h.mock
        .seed_page("1003", "Gamma", Some("1001"), "<p>Three.</p>");
    h.pull().await.unwrap();

    let stages = recorder.stage_names();
    assert!(
        stages.contains(&"Listing pages".to_string()),
        "got {stages:?}"
    );
    assert!(stages.contains(&"Fetching".to_string()), "got {stages:?}");
    assert!(stages.contains(&"Writing".to_string()), "got {stages:?}");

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

#[tokio::test]
async fn a_dry_run_reports_checking_rather_than_writing() {
    let recorder = std::sync::Arc::new(confed_core::progress::RecordingProgress::new());
    let mut h = Harness::new(Flavor::Cloud).unwrap();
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
