use crate::workspace_harness::{both_flavors, Harness};
use confed_api::{ConfluenceClient, Flavor, MovePosition, PageId};
use confed_core::sync::{FetchOptions, PullOptions, PushOptions};
use confed_core::worktree::PageState;

both_flavors!(
    deletions_need_an_explicit_opt_in,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doomed", None, "<p>Body.</p>");
        h.pull().await.unwrap();
        std::fs::remove_file(h.path("Doomed.md")).unwrap();
        assert_eq!(h.status("1001").unwrap(), PageState::LocalDeleted);

        let guarded = h.push().await.unwrap();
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

both_flavors!(
    a_page_deleted_on_the_server_is_removed_locally,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Keeper", None, "<p>Stays.</p>");
        h.mock.seed_page("1002", "Goner", None, "<p>Goes away.</p>");
        h.pull().await.unwrap();
        assert!(h.path("Goner.md").exists());

        h.mock.delete_page_directly("1002");
        let outcome = h.pull().await.unwrap();

        assert_eq!(outcome.deleted.len(), 1);
        assert!(!h.path("Goner.md").exists(), "the file follows the server");
        assert!(h.path("Keeper.md").exists());
    }
);

both_flavors!(
    a_page_deleted_on_the_server_keeps_files_confed_did_not_write,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Doc.</p>");
        h.mock
            .attach_directly("1001", "known.txt", b"from the server");
        h.pull().await.unwrap();
        assert!(h.path(".Doc/known.txt").exists());
        std::fs::write(h.path(".Doc/new.png"), b"dropped in, never pushed").unwrap();

        h.mock.delete_page_directly("1001");
        let outcome = h.pull().await.unwrap();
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
    pull_refuses_to_clobber_a_locally_edited_deleted_page,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Contested", None, "<p>Body.</p>");
        h.pull().await.unwrap();
        h.edit_body("Contested.md", "\nWork I have not pushed.\n")
            .unwrap();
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
        assert!(h
            .read("Contested.md")
            .unwrap()
            .contains("Work I have not pushed"));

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

both_flavors!(
    a_page_one_listing_skipped_is_not_taken_for_deleted,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Kept", None, "<p>Kept.</p>");
        h.mock.seed_page("1002", "Other", None, "<p>Other.</p>");
        h.pull().await.unwrap();

        h.mock.skip_in_listing("1001", true);
        let fetch = h.fetch().await.unwrap();
        assert!(
            fetch.deleted_on_remote.is_empty(),
            "{:?}",
            fetch.deleted_on_remote
        );
        let pull = h.pull().await.unwrap();
        assert!(pull.deleted.is_empty(), "{pull:?}");
        assert!(h.path("Kept.md").exists());

        h.mock.skip_in_listing("1001", false);
        h.mock.delete_page_directly("1001");
        let pull = h.pull().await.unwrap();
        assert_eq!(pull.deleted.len(), 1, "{pull:?}");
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
        h.pull().await.unwrap();
        for i in 1..8 {
            h.mock.delete_page_directly(&format!("100{i}"));
        }
        let err = h
            .engine
            .fetch(&mut h.ws, &FetchOptions::default())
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
    a_blocked_page_is_named_and_holds_up_nothing_else,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Alpha", None, "<p>Alpha.</p>");
        h.mock.seed_page("1002", "Beta", None, "<p>Beta.</p>");
        h.mock.seed_page("1003", "Gamma", None, "<p>Gamma.</p>");
        h.mock.seed_space("ENG", "Engineering", "global", None);
        h.mock
            .seed_page_in("ENG", "2001", "Elsewhere", None, "<p>Other space.</p>");
        h.pull().await.unwrap();
        h.edit_body("Beta.md", "\nUnpushed work.\n").unwrap();
        h.edit_body("Gamma.md", "\nMore unpushed work.\n").unwrap();
        h.mock.delete_page_directly("1002");
        h.mock
            .move_page_to(
                &PageId::new("1003"),
                MovePosition::Append,
                &PageId::new("2001"),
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
            h.read("Alpha.md").unwrap().contains("edited on the server"),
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
        assert!(h.read("Beta.md").unwrap().contains("Unpushed work."));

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

both_flavors!(
    an_archived_page_leaves_the_workspace,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Old", None, "<p>Old.</p>");
        h.mock.seed_page("1002", "Edited", None, "<p>Edited.</p>");
        h.pull().await.unwrap();
        h.edit_body("Edited.md", "\nLocal work.\n").unwrap();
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
        assert!(h.read("Edited.md").unwrap().contains("Local work."));
    }
);

both_flavors!(
    a_page_that_leaves_the_scope_leaves_the_workspace,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Root", None, "<p>Root.</p>");
        h.mock
            .seed_page("1002", "Inside", Some("1001"), "<p>Inside.</p>");
        h.mock
            .seed_page("1003", "Elsewhere", None, "<p>Elsewhere.</p>");
        h.ws.state().set_meta("scope_root", "1001").unwrap();
        h.pull().await.unwrap();
        assert!(h.path("Root/Inside.md").exists());
        assert!(!h.path("Elsewhere.md").exists());

        h.mock
            .move_page_to(
                &PageId::new("1002"),
                MovePosition::Append,
                &PageId::new("1003"),
            )
            .await
            .unwrap();
        let outcome = h.pull().await.unwrap();
        assert!(!h.path("Root/Inside.md").exists(), "{outcome:?}");
        assert!(h.ws.state().get_page("1002").unwrap().is_none());
    }
);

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
        h.pull().await.unwrap();
        assert!(
            h.ws.state().get_page("1002").unwrap().is_some(),
            "the page in the folder"
        );
        assert!(h.ws.state().get_page("1003").unwrap().is_none());
    }
);

#[tokio::test]
async fn an_unpulled_page_deleted_on_the_server_is_not_reported() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Kept", None, "<p>k</p>");
    h.pull().await.unwrap();
    h.mock.seed_page("1002", "Short-lived", None, "<p>s</p>");
    h.fetch().await.unwrap();
    h.mock.delete_page_directly("1002");
    let outcome = h.pull().await.unwrap();
    assert!(outcome.deleted.is_empty(), "{:?}", outcome.deleted);
}
