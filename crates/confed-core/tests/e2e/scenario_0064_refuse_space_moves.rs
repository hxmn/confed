use crate::instance_harness::{move_request, Harness};
use confed_core::crossmove::{self, OnConflict};
use confed_core::instance::Step;

#[tokio::test]
async fn a_dirty_page_a_taken_title_and_the_home_page_are_all_refused_together() {
    let mut h = Harness::new().await.unwrap();
    let week = h.spaces["DOCS"].absolute("Team Handbook/Onboarding/Week One.md");
    let mut text = std::fs::read_to_string(&week).unwrap();
    text.push_str("\nAn unpushed line.\n");
    std::fs::write(&week, text).unwrap();
    h.mock
        .seed_page_in("ENG", "2003", "Onboarding", Some("2001"), "<p>Ours.</p>");
    h.pull("ENG").await.unwrap();

    let err = h.plan(&move_request("1002", "2002")).await.unwrap_err();
    assert_eq!(err.exit_code(), confed_core::ExitCode::State);
    let message = err.to_string();
    assert!(
        message.contains("Week One.md: has local changes"),
        "{message}"
    );
    assert!(message.contains(r#"title "Onboarding""#), "{message}");
    assert!(
        h.mock.mutating_calls().is_empty(),
        "nothing was written: {:?}",
        h.mock.mutating_calls()
    );

    let err = h.plan(&move_request("1001", "2002")).await.unwrap_err();
    assert!(err.to_string().contains("home page of space DOCS"), "{err}");
}

#[tokio::test]
async fn new_titles_are_checked_in_the_source_and_against_each_other() {
    let h = Harness::new().await.unwrap();
    let mut request = move_request("1002", "2002");
    request.on_conflict = OnConflict::Map([("1002".to_string(), "Policies".to_string())].into());
    let err = h.plan(&request).await.unwrap_err();
    assert!(err.to_string().contains("\"Policies\""), "{err}");

    request.on_conflict = OnConflict::Map(
        [
            ("1002".to_string(), "Same".to_string()),
            ("1003".to_string(), "Same".to_string()),
        ]
        .into(),
    );
    let err = h.plan(&request).await.unwrap_err();
    assert!(err.to_string().contains("both be titled \"Same\""), "{err}");
}

#[tokio::test]
async fn a_home_page_below_a_moved_root_is_refused() {
    let h = Harness::new().await.unwrap();
    h.mock.set_homepage("DOCS", "1003");
    let err = h.plan(&move_request("1002", "2002")).await.unwrap_err();
    assert!(err.to_string().contains("home page of space DOCS"), "{err}");
    assert!(err.to_string().contains("Week One"), "{err}");
}

#[tokio::test]
async fn restrictions_and_permissions_are_reported_before_anything_moves() {
    let h = Harness::new().await.unwrap();
    h.mock.restrict_page("1003", &["read"]);
    let plan = h.plan(&move_request("1002", "2002")).await.unwrap();
    assert!(
        plan.warnings
            .iter()
            .any(|w| w.contains("read restrictions")),
        "{:?}",
        plan.warnings
    );
    assert_eq!(plan.pages[1].restricted, ["read"]);

    h.mock.deny("2002", "create");
    let err = h.plan(&move_request("1002", "2002")).await.unwrap_err();
    assert!(
        err.to_string().contains("may not add pages in space ENG"),
        "{err}"
    );
}

#[tokio::test]
async fn a_server_that_refuses_the_move_leaves_everything_as_it_was() {
    let mut h = Harness::new().await.unwrap();
    for (status, code) in [
        (403, confed_core::ExitCode::State),
        (409, confed_core::ExitCode::Conflict),
    ] {
        h.mock.refuse_moves(Some(status));
        let mut plan = h.plan(&move_request("1002", "2002")).await.unwrap();
        let id = h
            .instance
            .journal_begin(crossmove::OP, &serde_json::to_value(&plan).unwrap())
            .unwrap();
        let client = h.client();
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
        assert_eq!(err.exit_code(), code, "{status}: {err}");
        assert_eq!(
            h.instance.journal_entry(&id).unwrap().unwrap().state,
            Step::Planned
        );
        assert!(h.spaces["DOCS"].state().get_page("1002").unwrap().is_some());
        crossmove::abort(&h.instance, &id, &client, &mut plan, Step::Planned)
            .await
            .unwrap();
    }
    assert!(h.instance.journal_unfinished().unwrap().is_empty());

    h.mock.refuse_moves(None);
    h.mock.without_move_endpoint(true);
    let mut plan = h.plan(&move_request("1002", "2002")).await.unwrap();
    assert!(plan
        .blocked
        .as_deref()
        .unwrap()
        .contains("cannot move pages between spaces"));
    assert_eq!(plan.pages.len(), 2);
    let id = h
        .instance
        .journal_begin(crossmove::OP, &serde_json::to_value(&plan).unwrap())
        .unwrap();
    let client = h.client();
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
    assert_eq!(err.exit_code(), confed_core::ExitCode::Unsupported);
    assert!(!h
        .mock
        .calls()
        .iter()
        .any(|c| c.starts_with("create_page") || c.starts_with("delete_page")));
}
