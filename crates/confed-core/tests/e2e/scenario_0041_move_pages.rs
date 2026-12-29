use crate::workspace_harness::{both_flavors, Harness};
use confed_api::{ConfluenceClient, PageId, Position};
use confed_core::worktree::PageState;

both_flavors!(
    a_page_moved_on_the_server_moves_locally,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "A", None, "<p>A.</p>");
        h.mock.seed_page("1002", "B", None, "<p>B.</p>");
        h.mock
            .seed_page("1003", "Child", Some("1001"), "<p>Child.</p>");
        h.pull().await.unwrap();
        assert!(h.path("A/Child.md").exists());
        h.mock
            .move_page(&PageId::new("1003"), &PageId::new("1002"), Position::Append)
            .await
            .unwrap();

        let pull = h.pull().await.unwrap();
        assert!(!h.path("A/Child.md").exists(), "{pull:?}");
        let file = h.read("B/Child.md").unwrap();
        assert!(file.contains("parent_id: '1002'"), "{file}");
        assert_eq!(h.status("1003").unwrap(), PageState::Unchanged);

        h.write("B/Child.md", &file.replace("Child.", "Child, edited."))
            .unwrap();
        let push = h.push().await.unwrap();
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        assert!(
            !push.pushed[0].ops.iter().any(|o| o == "parent"),
            "{push:?}"
        );
        assert_eq!(h.mock.page_parent("1003").as_deref(), Some("1002"));
    }
);

both_flavors!(
    a_page_moved_on_the_server_with_local_edits_follows_it,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "A", None, "<p>A.</p>");
        h.mock.seed_page("1002", "B", None, "<p>B.</p>");
        h.mock
            .seed_page("1003", "Child", Some("1001"), "<p>Child.</p>");
        h.pull().await.unwrap();
        h.edit_body("A/Child.md", "\nA local line.\n").unwrap();
        h.mock
            .move_page(&PageId::new("1003"), &PageId::new("1002"), Position::Append)
            .await
            .unwrap();

        let pull = h.pull().await.unwrap();
        assert!(
            !h.path("A/Child.md").exists(),
            "the file follows the page: {pull:?}"
        );
        let file = h.read("B/Child.md").unwrap();
        assert!(
            file.contains("parent_id: '1002'") && file.contains("A local line."),
            "{file}"
        );
        assert_eq!(
            h.status("1003").unwrap(),
            PageState::Modified,
            "the edit is still to push"
        );

        let push = h.push().await.unwrap();
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        assert_eq!(
            h.mock.page_parent("1003").as_deref(),
            Some("1002"),
            "not moved back"
        );
        assert_eq!(h.status("1003").unwrap(), PageState::Unchanged);
    }
);

both_flavors!(
    removing_parent_id_makes_the_page_top_level,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Home", None, "<p>Home.</p>");
        h.mock
            .seed_page("1002", "Child", Some("1001"), "<p>Child.</p>");
        h.pull().await.unwrap();
        let file = h.read("Home/Child.md").unwrap();
        let without: String = file
            .split_inclusive('\n')
            .filter(|l| !l.starts_with("parent_id:"))
            .collect();
        h.write("Home/Child.md", &without).unwrap();

        let push = h.push().await.unwrap();
        assert_eq!(push.pushed.len(), 1, "{push:?}");
        assert_eq!(h.mock.page_parent("1002"), None);
        assert_eq!(h.status("1002").unwrap(), PageState::Unchanged);
        let again = h.push().await.unwrap();
        assert!(again.pushed.is_empty(), "nothing is owed: {again:?}");
        h.pull().await.unwrap();
        assert_eq!(h.status("1002").unwrap(), PageState::Unchanged);
        assert_eq!(h.mock.page_parent("1002"), None);
    }
);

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
        h.pull().await.unwrap();

        let file = h.read("Alpha/Child.md").unwrap();
        let file: Vec<&str> = file
            .lines()
            .filter(|l| !l.starts_with("parent_id:"))
            .collect();
        h.write("Alpha/Child.md", &(file.join("\n") + "\n"))
            .unwrap();
        let outcome = h.push().await.unwrap();
        assert!(outcome.failed.is_empty(), "{outcome:?}");
        assert_eq!(h.mock.page_parent("1002"), None, "at the top");
        assert_eq!(h.mock.page_folder("1002"), None, "and not in the folder");
    }
);
