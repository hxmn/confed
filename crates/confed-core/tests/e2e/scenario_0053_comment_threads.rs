use crate::workspace_harness::{Harness, COMMENTED};
use confed_api::{CommentKind, ConfluenceClient, Flavor, PageId};
use confed_core::sync::{PullOptions, PushOptions};
use confed_core::worktree::PageState;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one thread followed from edit to pruned marker"
)]
async fn comments_are_edited_and_deleted_on_the_server() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
    let id = h
        .mock
        .seed_comment("1001", "<p>Link the template?</p>", CommentKind::Inline);
    h.pull().await.unwrap();
    assert!(h
        .read("Onboarding.md")
        .unwrap()
        .contains(&format!("<!--c {id} Alice Ng: Link the template?")));

    h.engine
        .edit_comment(&mut h.ws, &id.0, "Link the **new** template?")
        .await
        .unwrap();
    assert!(h.mock.calls().contains(&format!("update_comment:{id}")));
    let listed = h
        .engine
        .client()
        .list_comments(&PageId::new("1001"))
        .await
        .unwrap();
    assert!(
        listed[0].body_storage.contains("<strong>new</strong>"),
        "{:?}",
        listed[0]
    );
    assert!(h
        .read(".Onboarding/comments.md")
        .unwrap()
        .contains("Link the **new** template?"));
    assert!(
        h.read("Onboarding.md")
            .unwrap()
            .contains("Link the **new** template?"),
        "the preview follows"
    );

    let reply = h
        .engine
        .client()
        .add_inline_reply(&PageId::new("1001"), &id, "<p>ok</p>")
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
    assert!(
        h.ws.state().page_comments("1001").unwrap().is_empty(),
        "the comments are forgotten"
    );
    assert!(h.mock.calls().contains(&format!("delete_comment:{id}")));
    assert!(
        !h.read("Onboarding.md").unwrap().contains("<!--c"),
        "its mark leaves the body"
    );
    assert!(!h
        .read(".Onboarding/comments.md")
        .unwrap()
        .contains("template"));
    assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
    let orphans = confed_core::sync::orphan_markers(&h.ws, "1001").unwrap();
    assert_eq!(
        orphans,
        vec![("marker-1".to_string(), "first week checklist".to_string())]
    );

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
    assert!(
        confed_core::sync::orphan_markers(&h.ws, "1001")
            .unwrap()
            .is_empty(),
        "the orphan is pruned"
    );
    assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);

    let err = h.engine.delete_comment(&mut h.ws, "999").await.unwrap_err();
    assert_eq!(err.exit_code(), confed_core::error::ExitCode::NotFound);
}

#[tokio::test]
async fn comment_work_on_a_page_deleted_on_the_server() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Gone", None, "<p>Gone soon.</p>");
    h.mock.seed_page("1002", "Kept", None, "<p>Still here.</p>");
    h.pull().await.unwrap();
    for page in ["Gone", "Kept"] {
        let path = format!(".{page}/comments.md");
        let existing = std::fs::read_to_string(h.path(&path)).unwrap_or_default();
        h.write(
            &path,
            &format!("{existing}\n<!-- confed:new -->\nA note.\n"),
        )
        .unwrap();
    }
    h.mock.delete_page_directly("1001");

    let outcome = h.push().await.unwrap();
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
        h.read(".Gone/comments.md").unwrap().contains("A note."),
        "the draft is kept"
    );
}

#[tokio::test]
async fn a_reply_to_a_reply_goes_where_the_thread_allows() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
    let inline = h
        .mock
        .seed_comment("1001", "<p>Root.</p>", CommentKind::Inline);
    let footer = h
        .mock
        .seed_comment("1001", "<p>Page root.</p>", CommentKind::Footer);
    let client = h.mock.clone();
    let page = PageId::new("1001");
    let inline_reply = client
        .add_inline_reply(&page, &inline, "<p>r1</p>")
        .await
        .unwrap();
    let footer_reply = client
        .add_footer_comment(&page, "<p>f1</p>", Some(&footer))
        .await
        .unwrap();
    h.pull().await.unwrap();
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

    let sidecar = h.read(".Onboarding/comments.md").unwrap();
    h.write(
        ".Onboarding/comments.md",
        &format!(
            "{sidecar}\n<!-- confed:new reply-to={} -->\nOn the inline reply.\n\
             \n<!-- confed:new reply-to={} -->\nOn the page reply.\n",
            inline_reply.id, footer_reply.id
        ),
    )
    .unwrap();
    let outcome = h.push().await.unwrap();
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

#[tokio::test]
async fn comment_work_on_an_untracked_page_is_reported() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Probe", None, "<p>Probe.</p>");
    h.mock.seed_page("1002", "Kept", None, "<p>Kept.</p>");
    h.pull().await.unwrap();
    for page in ["Probe", "Kept"] {
        let path = format!(".{page}/comments.md");
        let existing = std::fs::read_to_string(h.path(&path)).unwrap_or_default();
        h.write(
            &path,
            &format!("{existing}\n<!-- confed:new -->\nA note.\n"),
        )
        .unwrap();
    }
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
    let outcome = h.push().await.unwrap();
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
    assert!(
        h.read(".Probe/comments.md").unwrap().contains("A note."),
        "kept"
    );
}

#[tokio::test]
async fn a_comment_push_sends_only_that_pages_comments() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Mine", None, "<p>Mine.</p>");
    h.mock.seed_page("1002", "Other", None, "<p>Other.</p>");
    h.pull().await.unwrap();
    h.edit_body("Mine.md", "\nAn unpushed edit.\n").unwrap();
    h.edit_body("Other.md", "\nAnother unpushed edit.\n")
        .unwrap();
    for page in ["Mine", "Other"] {
        let path = format!(".{page}/comments.md");
        let existing = std::fs::read_to_string(h.path(&path)).unwrap_or_default();
        h.write(
            &path,
            &format!("{existing}\n<!-- confed:new -->\nOn {page}.\n"),
        )
        .unwrap();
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
        h.status("1001").unwrap(),
        PageState::Modified,
        "the edit is still local"
    );
    assert!(
        h.read(".Other/comments.md").unwrap().contains("On Other."),
        "the other draft waits"
    );
}

#[tokio::test]
async fn unsent_drafts_on_a_page_deleted_on_the_server() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Parent", None, "<p>p</p>");
    h.mock
        .seed_page("1002", "Probe", Some("1001"), "<p>Probe.</p>");
    h.pull().await.unwrap();
    let sidecar = "Parent/.Probe/comments.md";
    let existing = std::fs::read_to_string(h.path(sidecar)).unwrap_or_default();
    h.write(
        sidecar,
        &format!("{existing}\n<!-- confed:new -->\nUnsent.\n"),
    )
    .unwrap();
    h.mock.delete_page_directly("1002");
    h.fetch().await.unwrap();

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
    assert!(h.read(sidecar).unwrap().contains("Unsent."));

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
