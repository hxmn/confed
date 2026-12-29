use crate::instance_harness::{move_request, Harness};
use confed_api::{ConfluenceClient, MovePosition};
use confed_core::crossmove::{self, MovePlan};
use confed_core::instance::Step;

#[tokio::test]
async fn an_interrupted_move_is_finished_by_running_it_again() {
    let mut h = Harness::new().await.unwrap();
    let mut plan = h.plan(&move_request("1002", "2002")).await.unwrap();
    let id = h
        .instance
        .journal_begin(crossmove::OP, &serde_json::to_value(&plan).unwrap())
        .unwrap();
    let client = h.client();

    let eng = h.spaces.remove("ENG").unwrap();
    let err = crossmove::execute(
        &h.instance,
        &id,
        &client,
        &mut h.spaces,
        &mut plan,
        Step::Planned,
        2,
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("ENG"), "{err}");
    let entry = h.instance.journal_entry(&id).unwrap().unwrap();
    assert_eq!(entry.state, Step::ServerMoved);
    assert!(entry.error.is_some());
    assert_eq!(h.mock.page_space("1002").as_deref(), Some("ENG"));
    h.spaces.insert("ENG".into(), eng);

    let mut plan: MovePlan = serde_json::from_value(entry.plan).unwrap();
    let moves_before = h
        .mock
        .calls()
        .iter()
        .filter(|c| c.starts_with("move_page_to"))
        .count();
    crossmove::execute(
        &h.instance,
        &id,
        &client,
        &mut h.spaces,
        &mut plan,
        entry.state,
        2,
    )
    .await
    .unwrap();
    let moves_after = h
        .mock
        .calls()
        .iter()
        .filter(|c| c.starts_with("move_page_to"))
        .count();
    assert_eq!(
        moves_before, moves_after,
        "the server is not asked to move twice"
    );

    assert!(h.spaces["ENG"]
        .absolute("Engineering Home/Runbooks/Onboarding.md")
        .exists());
    assert!(h.spaces["DOCS"].state().get_page("1002").unwrap().is_none());
    assert!(h.clean("DOCS").unwrap() && h.clean("ENG").unwrap());
    assert!(h.instance.journal_unfinished().unwrap().is_empty());
}

#[tokio::test]
async fn a_resume_before_the_server_moved_asks_the_server_first() {
    let mut h = Harness::new().await.unwrap();
    let mut plan = h.plan(&move_request("1002", "2002")).await.unwrap();
    let id = h
        .instance
        .journal_begin(crossmove::OP, &serde_json::to_value(&plan).unwrap())
        .unwrap();
    h.mock
        .move_page_to(&"1002".into(), MovePosition::Append, &"2002".into())
        .await
        .unwrap();
    let client = h.client();
    crossmove::execute(
        &h.instance,
        &id,
        &client,
        &mut h.spaces,
        &mut plan,
        Step::Planned,
        2,
    )
    .await
    .unwrap();
    let moves = h
        .mock
        .calls()
        .iter()
        .filter(|c| c.starts_with("move_page_to"))
        .count();
    assert_eq!(moves, 1);
    assert!(h.clean("DOCS").unwrap() && h.clean("ENG").unwrap());
}

#[tokio::test]
async fn a_failed_link_fix_is_retried_though_the_page_has_a_dead_link() {
    let mut h = Harness::new().await.unwrap();
    h.mock.remote_edit(
        "1002",
        r#"<p>Start with <ac:link><ri:page ri:content-title="Team Handbook" /></ac:link>, not <ac:link><ri:page ri:content-title="Nowhere" /></ac:link>.</p>"#,
    );
    h.pull("DOCS").await.unwrap();
    let mut plan = h.plan(&move_request("1002", "2002")).await.unwrap();
    let id = h
        .instance
        .journal_begin(crossmove::OP, &serde_json::to_value(&plan).unwrap())
        .unwrap();
    let client = h.client();
    h.mock.break_update("1002", true);
    crossmove::execute(
        &h.instance,
        &id,
        &client,
        &mut h.spaces,
        &mut plan,
        Step::Planned,
        2,
    )
    .await
    .unwrap_err();
    assert!(!h
        .mock
        .page_body("1002")
        .unwrap()
        .contains(r#"ri:space-key="DOCS""#));

    h.mock.break_update("1002", false);
    let entry = h.instance.journal_entry(&id).unwrap().unwrap();
    let mut plan: MovePlan = serde_json::from_value(entry.plan).unwrap();
    crossmove::execute(
        &h.instance,
        &id,
        &client,
        &mut h.spaces,
        &mut plan,
        entry.state,
        2,
    )
    .await
    .expect("the resume finishes");
    let body = h.mock.page_body("1002").unwrap();
    assert!(
        body.contains(r#"ri:space-key="DOCS" ri:content-title="Team Handbook""#),
        "{body}"
    );
    assert_eq!(
        plan.links_broken.len(),
        1,
        "the dead link is reported once: {:?}",
        plan.links_broken
    );
}

#[tokio::test]
async fn a_fetch_of_the_source_between_the_move_and_the_resume_strands_nothing() {
    let mut h = Harness::new().await.unwrap();
    let mut plan = h.plan(&move_request("1002", "2002")).await.unwrap();
    let id = h
        .instance
        .journal_begin(crossmove::OP, &serde_json::to_value(&plan).unwrap())
        .unwrap();
    let client = h.client();
    let eng = h.spaces.remove("ENG").unwrap();
    let _ = crossmove::execute(
        &h.instance,
        &id,
        &client,
        &mut h.spaces,
        &mut plan,
        Step::Planned,
        2,
    )
    .await
    .unwrap_err();
    h.spaces.insert("ENG".into(), eng);
    let engine = h.engine("DOCS").unwrap();
    engine
        .fetch(
            h.spaces.get_mut("DOCS").unwrap(),
            &confed_core::sync::FetchOptions::default(),
        )
        .await
        .unwrap();
    assert!(
        h.spaces["DOCS"]
            .state()
            .get_remote("1002")
            .unwrap()
            .unwrap()
            .deleted
    );

    let entry = h.instance.journal_entry(&id).unwrap().unwrap();
    let mut plan: MovePlan = serde_json::from_value(entry.plan).unwrap();
    crossmove::execute(
        &h.instance,
        &id,
        &client,
        &mut h.spaces,
        &mut plan,
        entry.state,
        2,
    )
    .await
    .unwrap();
    assert!(h.spaces["DOCS"].state().get_page("1002").unwrap().is_none());
    assert!(h.spaces["ENG"]
        .absolute("Engineering Home/Runbooks/Onboarding.md")
        .exists());
    assert!(h.clean("DOCS").unwrap() && h.clean("ENG").unwrap());
}

#[tokio::test]
async fn a_pull_of_the_source_between_the_move_and_the_resume_strands_nothing() {
    let mut h = Harness::new().await.unwrap();
    let mut plan = h.plan(&move_request("1002", "2002")).await.unwrap();
    let id = h
        .instance
        .journal_begin(crossmove::OP, &serde_json::to_value(&plan).unwrap())
        .unwrap();
    let client = h.client();
    let eng = h.spaces.remove("ENG").unwrap();
    let _ = crossmove::execute(
        &h.instance,
        &id,
        &client,
        &mut h.spaces,
        &mut plan,
        Step::Planned,
        2,
    )
    .await
    .unwrap_err();
    h.spaces.insert("ENG".into(), eng);

    h.pull("DOCS").await.unwrap();
    assert!(h.spaces["DOCS"].state().get_page("1002").unwrap().is_none());
    assert!(!h.spaces["DOCS"]
        .absolute("Team Handbook/Onboarding.md")
        .exists());

    let entry = h.instance.journal_entry(&id).unwrap().unwrap();
    let mut plan: MovePlan = serde_json::from_value(entry.plan).unwrap();
    crossmove::execute(
        &h.instance,
        &id,
        &client,
        &mut h.spaces,
        &mut plan,
        entry.state,
        2,
    )
    .await
    .expect("resume finishes");
    assert!(h.spaces["ENG"]
        .absolute("Engineering Home/Runbooks/Onboarding.md")
        .exists());
    assert!(h.spaces["ENG"]
        .absolute("Engineering Home/Runbooks/Onboarding/Week One.md")
        .exists());
    assert!(h.instance.journal_unfinished().unwrap().is_empty());
    assert!(h.clean("DOCS").unwrap() && h.clean("ENG").unwrap());
}
