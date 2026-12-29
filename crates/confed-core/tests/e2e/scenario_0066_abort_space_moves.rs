use crate::instance_harness::{move_request, Harness};
use confed_api::{BodyFormat, ConfluenceClient, MovePosition};
use confed_core::crossmove::{self, MovePlan, OnConflict};
use confed_core::instance::Step;

#[tokio::test]
async fn abort_renames_back_a_page_whose_rename_answer_was_lost() {
    let mut h = Harness::new().await.unwrap();
    h.mock
        .seed_page_in("ENG", "2003", "Onboarding", Some("2001"), "<p>Ours.</p>");
    h.pull("ENG").await.unwrap();
    let mut request = move_request("1002", "2002");
    request.on_conflict = OnConflict::Suffix;
    let mut plan = h.plan(&request).await.unwrap();
    assert_eq!(
        plan.pages[0].new_title.as_deref(),
        Some("Onboarding (DOCS)")
    );
    let id = h
        .instance
        .journal_begin(crossmove::OP, &serde_json::to_value(&plan).unwrap())
        .unwrap();
    h.mock.rename_page("1002", "Onboarding (DOCS)");
    assert!(plan.renamed.is_empty(), "the journal never heard of it");

    let client = h.client();
    crossmove::abort(&h.instance, &id, &client, &mut plan, Step::Planned)
        .await
        .unwrap();
    assert_eq!(h.mock.page_title("1002").as_deref(), Some("Onboarding"));
}

#[tokio::test]
async fn abort_is_refused_once_the_server_has_moved() {
    let mut h = Harness::new().await.unwrap();
    let (id, mut plan) = h.run(&move_request("1002", "2002")).await.unwrap();
    let client = h.client();
    let err = crossmove::abort(&h.instance, &id, &client, &mut plan, Step::ServerMoved)
        .await
        .unwrap_err();
    assert!(
        err.hint().unwrap().contains("confed instance mv"),
        "{err:?}"
    );
}

#[tokio::test]
async fn abort_is_refused_while_a_requested_move_is_still_running() {
    let mut h = Harness::new().await.unwrap();
    h.mock.lag_moves(1_000);
    let mut request = move_request("1002", "2002");
    request.wait_secs = 0;
    let mut plan = h.plan(&request).await.unwrap();
    let id = h
        .instance
        .journal_begin(crossmove::OP, &serde_json::to_value(&plan).unwrap())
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
    .unwrap_err();
    let entry = h.instance.journal_entry(&id).unwrap().unwrap();
    assert_eq!(entry.state, Step::Planned);
    let mut plan: MovePlan = serde_json::from_value(entry.plan).unwrap();
    assert!(!plan.requested.is_empty(), "the server took the request");

    let err = crossmove::abort(&h.instance, &id, &client, &mut plan, Step::Planned)
        .await
        .unwrap_err();
    assert!(
        err.hint().unwrap().contains("confed instance resume"),
        "{err:?}"
    );
    assert_eq!(
        h.instance.journal_entry(&id).unwrap().unwrap().state,
        Step::Planned
    );

    h.mock.lag_moves(0);
    for _ in 0..1_001 {
        let _ = client.get_page(&"1002".into(), BodyFormat::Storage).await;
    }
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
    assert!(h.spaces["ENG"]
        .absolute("Engineering Home/Runbooks/Onboarding.md")
        .exists());
    assert!(h.instance.journal_unfinished().unwrap().is_empty());
}

#[tokio::test]
async fn abort_asks_the_server_and_refuses_a_move_the_journal_missed() {
    let h = Harness::new().await.unwrap();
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
    let err = crossmove::abort(&h.instance, &id, &client, &mut plan, Step::Planned)
        .await
        .unwrap_err();
    assert!(
        err.hint().unwrap().contains("confed instance resume"),
        "{err:?}"
    );
    assert_eq!(
        h.instance.journal_entry(&id).unwrap().unwrap().state,
        Step::Planned
    );
}
