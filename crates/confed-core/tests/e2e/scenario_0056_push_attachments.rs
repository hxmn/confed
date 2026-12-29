use crate::workspace_harness::{both_flavors, listed_files, push_attachments, Harness};
use confed_api::{ConfluenceClient, Flavor, PageId};
use confed_core::sync::PushOptions;
use confed_core::worktree::PageState;

#[tokio::test]
async fn attachments_are_uploaded_from_the_sidecar() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await.unwrap();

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
        .list_attachments(&PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(remote.len(), 1);
    assert_eq!(remote[0].filename, "diagram.png");
    let first_version = remote[0].version;

    let again = h.engine.push(&mut h.ws, &opts).await.expect("push");
    assert!(
        again.attachments_uploaded.is_empty(),
        "unchanged bytes are left alone"
    );

    std::fs::write(h.path(".Diagrams/diagram.png"), b"second version, longer").unwrap();
    let changed = h.engine.push(&mut h.ws, &opts).await.expect("push");
    assert_eq!(changed.attachments_uploaded.len(), 1);

    let remote = h
        .engine
        .client()
        .list_attachments(&PageId::new("1001"))
        .await
        .unwrap();
    assert_eq!(remote.len(), 1, "still one attachment, not a duplicate");
    assert!(remote[0].version > first_version, "it gained a version");
}

both_flavors!(
    a_new_page_takes_its_sidecar_files_with_it,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Parent", None, "<p>Parent page.</p>");
        h.pull().await.unwrap();

        std::fs::create_dir_all(h.path("Parent/.Child")).unwrap();
        h.write(
            "Parent/Child.md",
            "---\ntitle: Child\nlabels: []\n---\n\n![](.Child/a.png)\n\n![](.Child/b.png)\n",
        )
        .unwrap();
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
            .list_attachments(&PageId::new(page_id))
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

both_flavors!(
    an_empty_file_does_not_replace_an_attachment_with_content,
    |mut h: Harness| async move {
        h.mock
            .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
        h.mock.attach_directly("1001", "diagram.png", b"real bytes");
        h.pull().await.unwrap();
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
            .list_attachments(&PageId::new("1001"))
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

#[tokio::test]
async fn deleting_an_attachment_requires_allow_delete() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await.unwrap();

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
        .list_attachments(&PageId::new("1001"))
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
        .list_attachments(&PageId::new("1001"))
        .await
        .unwrap();
    assert!(gone.is_empty(), "with --allow-delete it is removed");
}

#[tokio::test]
async fn a_dry_run_reports_the_attachment_work_it_would_do() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await.unwrap();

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
            .list_attachments(&PageId::new("1001"))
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

#[tokio::test]
async fn a_refused_attachment_deletion_is_reported_not_dropped() {
    let mut h = Harness::new(Flavor::Cloud).unwrap();
    h.mock
        .seed_page("1001", "Diagrams", None, "<p>See the diagram.</p>");
    h.pull().await.unwrap();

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
        .list_attachments(&PageId::new("1001"))
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn an_uploaded_attachment_is_listed_in_the_page_file() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Diagrams", None, "<p>Body.</p>");
    h.pull().await.unwrap();
    std::fs::create_dir_all(h.path(".Diagrams")).unwrap();
    std::fs::write(h.path(".Diagrams/mine.png"), b"my file").unwrap();

    let pushed = h
        .engine
        .push(&mut h.ws, &push_attachments())
        .await
        .expect("push");
    assert_eq!(pushed.attachments_uploaded, [".Diagrams/mine.png"]);
    assert_eq!(listed_files(&h, "Diagrams.md").unwrap(), ["mine.png"]);

    let outcome = h.pull().await.unwrap();
    assert!(outcome.is_empty(), "{outcome:?}");
    assert_eq!(outcome.attachments_downloaded, 0);
}

both_flavors!(
    one_attachment_is_pushed_alone,
    |mut h: Harness| async move {
        h.mock.seed_page("1001", "Doc", None, "<p>Body.</p>");
        h.mock.attach_directly("1001", "a.txt", b"a");
        h.mock.attach_directly("1001", "b.txt", b"b");
        h.pull().await.unwrap();
        std::fs::remove_file(h.path(".Doc/a.txt")).unwrap();
        std::fs::remove_file(h.path(".Doc/b.txt")).unwrap();
        h.edit_body("Doc.md", "\nNot for now.\n").unwrap();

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
        let left = h.mock.list_attachments(&PageId::new("1001")).await.unwrap();
        assert_eq!(
            left.iter().map(|a| a.filename.as_str()).collect::<Vec<_>>(),
            ["b.txt"]
        );
        assert_eq!(
            h.status("1001").unwrap(),
            PageState::Modified,
            "the edit waits"
        );
    }
);
