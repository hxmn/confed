use crate::workspace_harness::{Harness, Result, COMMENTED};
use confed_api::{CommentKind, Flavor};
use confed_core::sync::PushOptions;
use confed_core::worktree::PageState;

fn dc_with_page(storage: &str) -> Result<Harness> {
    let h = Harness::new(Flavor::DataCenter)?;
    h.mock.inline_comments_bump_version(true);
    h.mock.seed_page("1001", "Onboarding", None, storage);
    Ok(h)
}

fn dc_push_opts() -> PushOptions {
    PushOptions {
        with_comments: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn data_center_without_a_version_bump() {
    let mut h = Harness::new(Flavor::DataCenter).unwrap();
    h.mock.seed_page("1001", "Onboarding", None, COMMENTED);
    h.pull().await.unwrap();
    let file = h.read("Onboarding.md").unwrap().replace(
        "ask questions",
        "ask <!--c new Who?-->questions<!--/c new-->",
    );
    h.write("Onboarding.md", &file).unwrap();
    let outcome = h.push().await.unwrap();
    assert_eq!(outcome.comments_added.len(), 1);
    let id = &outcome.comments_added[0];
    assert_eq!(h.mock.page_version("1001"), Some(1));
    let base = h.ws.state().get_page("1001").unwrap().unwrap();
    assert_eq!(base.version, 1);
    assert!(
        base.storage_body.contains(&format!("marker-{id}")),
        "the base has the marker"
    );
    assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
    assert!(h
        .read("Onboarding.md")
        .unwrap()
        .contains(&format!("questions<!--/c {id}-->")));
}

#[tokio::test]
async fn data_center_posts_a_body_draft_and_adopts_the_new_version() {
    let mut h = dc_with_page(COMMENTED).unwrap();
    h.pull().await.unwrap();
    let file = h.read("Onboarding.md").unwrap().replace(
        "ask questions",
        "ask <!--c new Who?-->questions<!--/c new-->",
    );
    h.write("Onboarding.md", &file).unwrap();

    let outcome = h.push().await.unwrap();
    assert_eq!(outcome.comments_added.len(), 1, "{outcome:?}");
    let id = &outcome.comments_added[0];
    assert_eq!(
        h.mock.page_version("1001"),
        Some(2),
        "DC saved a version for the comment"
    );

    let file = h.read("Onboarding.md").unwrap();
    assert!(
        file.contains(&format!("<!--c {id} ")),
        "the draft became the comment: {file}"
    );
    assert!(file.contains(&format!("questions<!--/c {id}-->")), "{file}");
    assert!(
        file.contains("version: 2"),
        "the file names the adopted version: {file}"
    );
    assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);

    let base = h.ws.state().get_page("1001").unwrap().unwrap();
    assert_eq!(base.version, 2);
    assert!(
        base.storage_body
            .contains(&format!("ac:ref=\"marker-{id}\"")),
        "base has the marker"
    );

    let plan = h.engine.plan_push(&h.ws, &dc_push_opts()).unwrap();
    assert!(plan.ops.is_empty(), "nothing to upload: {:?}", plan.ops);
    let again = h.push().await.unwrap();
    assert!(
        again.pushed.is_empty() && again.comments_added.is_empty(),
        "{again:?}"
    );
}

#[tokio::test]
async fn data_center_keeps_the_new_marker_through_an_unrelated_edit() {
    let storage = format!("{COMMENTED}<p>Second paragraph.</p>");
    let mut h = dc_with_page(&storage).unwrap();
    h.pull().await.unwrap();
    let file = h.read("Onboarding.md").unwrap().replace(
        "ask questions",
        "ask <!--c new Who?-->questions<!--/c new-->",
    );
    h.write("Onboarding.md", &file).unwrap();
    h.push().await.unwrap();
    let commented = h.mock.page_body("1001").unwrap();
    let block_end = commented.find("<p>Second").unwrap();

    h.write(
        "Onboarding.md",
        &h.read("Onboarding.md")
            .unwrap()
            .replace("Second paragraph.", "Edited."),
    )
    .unwrap();
    let outcome = h.push().await.unwrap();
    assert_eq!(outcome.pushed.len(), 1, "{outcome:?}");
    let after = h.mock.page_body("1001").unwrap();
    assert_eq!(
        &after[..block_end],
        &commented[..block_end],
        "the commented block is untouched"
    );
    assert!(after.contains("<p>Edited.</p>"));
}

#[tokio::test]
async fn data_center_refuses_a_draft_on_an_unpushed_edit() {
    let mut h = dc_with_page(COMMENTED).unwrap();
    h.pull().await.unwrap();
    h.mock
        .remote_edit("1001", &format!("{COMMENTED}<p>Added elsewhere.</p>"));
    let file = h.read("Onboarding.md").unwrap().replace(
        "and then ask questions.",
        "and then ask <!--c new Who?-->other questions<!--/c new-->.",
    );
    h.write("Onboarding.md", &file).unwrap();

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

#[tokio::test]
async fn data_center_pushes_the_edit_then_the_comment_on_it() {
    let mut h = dc_with_page(COMMENTED).unwrap();
    h.pull().await.unwrap();
    let file = h.read("Onboarding.md").unwrap().replace(
        "and then ask questions.",
        "and then ask <!--c new Who?-->other questions<!--/c new-->.",
    );
    h.write("Onboarding.md", &file).unwrap();
    let outcome = h.push().await.unwrap();
    assert_eq!(outcome.pushed.len(), 1);
    assert_eq!(outcome.comments_added.len(), 1);
    assert_eq!(
        h.mock.page_version("1001"),
        Some(3),
        "the edit, then the comment"
    );
    assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
}

#[tokio::test]
async fn data_center_sidecar_drafts_replies_and_resolve() {
    let mut h = dc_with_page("<p>team one</p><p>team two</p>").unwrap();
    let root = h
        .mock
        .seed_comment("1001", "<p>Root.</p>", CommentKind::Inline);
    h.pull().await.unwrap();

    let sidecar = h.read(".Onboarding/comments.md").unwrap()
        + &format!(
            "\n<!-- confed:new anchor=\"team\" occurrence=2 -->\nSecond team?\n\
         \n<!-- confed:new reply-to={root} -->\nAgreed.\n\
         \n<!-- confed:resolve id={root} -->\n"
        );
    h.write(".Onboarding/comments.md", &sidecar).unwrap();

    let outcome = h.push().await.unwrap();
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
        h.comment_drafts("1001").unwrap(),
        0,
        "posted drafts leave the sidecar"
    );
    let again = h.push().await.unwrap();
    assert!(
        again.comments_added.is_empty(),
        "nothing is posted twice: {again:?}"
    );
    assert_eq!(h.status("1001").unwrap(), PageState::Unchanged);
}

#[tokio::test]
async fn data_center_does_not_adopt_a_version_with_other_changes() {
    let mut h = dc_with_page(COMMENTED).unwrap();
    h.pull().await.unwrap();
    h.mock
        .remote_edit("1001", &COMMENTED.replace("questions", "questions twice"));
    let file = h.read("Onboarding.md").unwrap().replace(
        "first week checklist",
        "<!--c new Hm-->first week checklist<!--/c new-->",
    );
    h.write("Onboarding.md", &file).unwrap();

    h.push().await.unwrap();
    let base = h.ws.state().get_page("1001").unwrap().unwrap();
    assert_eq!(base.version, 1, "the base stays where it was");
    h.pull().await.unwrap();
    assert!(
        h.read("Onboarding.md").unwrap().contains("questions twice"),
        "pull brings the other edit"
    );
}
