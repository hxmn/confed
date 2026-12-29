use crate::instance_harness::{links_of, move_request, Harness};
use confed_core::crossmove::SpaceRef;

#[tokio::test]
async fn links_the_server_fixed_itself_are_left_to_it() {
    let mut h = Harness::new().await.unwrap();
    h.mock.refactor_links_on_move(true);
    let (_, plan) = h.run(&move_request("1002", "2002")).await.unwrap();
    assert!(
        plan.links_rewritten.is_empty(),
        "{:?}",
        plan.links_rewritten
    );
    assert_eq!(plan.links_by_server.len(), 3);
    assert!(plan
        .warnings
        .iter()
        .any(|w| w.contains("already changed the links")));
    assert!(h.clean("DOCS").unwrap() && h.clean("ENG").unwrap());
    assert!(h
        .read("DOCS", "Team Handbook/Policies.md")
        .unwrap()
        .contains("/display/ENG/Onboarding"));
}

#[tokio::test]
async fn a_link_the_server_broke_in_the_move_is_repaired() {
    let mut h = Harness::new().await.unwrap();
    h.mock.refactor_links_into_destination(true);
    let (_, plan) = h.run(&move_request("1002", "2002")).await.unwrap();
    let links = links_of(&h.mock, "1002").await.unwrap();
    assert!(
        links.iter().all(|(_, _, found)| *found),
        "{links:?}\n{plan:#?}"
    );
    assert!(
        links
            .iter()
            .any(|(space, title, _)| space == "DOCS" && title == "Team Handbook"),
        "{links:?}"
    );
    assert!(plan.links_lost.is_empty(), "{:?}", plan.links_lost);
    assert!(
        plan.verified.as_ref().is_some_and(|v| v.links_resolve),
        "{:?}",
        plan.verified
    );
}

#[tokio::test]
async fn there_and_back_every_link_still_reaches_its_page() {
    let mut h = Harness::new().await.unwrap();
    h.mock.refactor_links_silently(true);
    h.mock.lag_moves(3);
    h.mock.remote_edit(
        "1002",
        concat!(
            r#"<p><ac:link><ri:page ri:content-title="Team Handbook" /></ac:link></p>"#,
            r#"<p><ac:link><ri:page ri:space-key="DOCS" ri:content-title="Team Handbook" /></ac:link></p>"#,
            r#"<ac:structured-macro ac:name="info" ac:macro-id="9000000a-1"><ac:rich-text-body>"#,
            r#"<p><ac:link><ri:page ri:content-title="Team Handbook" /></ac:link></p>"#,
            r#"</ac:rich-text-body></ac:structured-macro>"#,
            r#"<p><ac:link><ri:page ri:content-title="Week One" /></ac:link></p>"#,
        ),
    );
    h.pull("DOCS").await.unwrap();

    let there = move_request("1002", "2002");
    let (_, plan) = h.run(&there).await.unwrap();
    for warning in plan
        .warnings
        .iter()
        .filter(|w| w.contains("without a new version"))
    {
        let list = warning.rsplit_once('(').map(|(_, l)| l).unwrap_or_default();
        let list = list.split(')').next().unwrap_or_default();
        let ids: Vec<&str> = list.split(", ").collect();
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(ids.len(), unique.len(), "{warning}");
    }
    assert!(
        plan.warnings
            .iter()
            .any(|w| w.contains("without a new version")),
        "{:?}",
        plan.warnings
    );
    for page in ["1002", "1004", "2002"] {
        for (space, title, found) in links_of(&h.mock, page).await.unwrap() {
            assert!(
                found,
                "after the move, page {page} links to {space}:{title}, which is not there"
            );
        }
    }
    assert!(h
        .mock
        .page_body("1002")
        .unwrap()
        .contains(r#"ac:macro-id="9000000a-1""#));
    let runbooks = h.read("ENG", "Engineering Home/Runbooks.md").unwrap();
    assert!(runbooks.contains("Runbooks/Onboarding/Week"), "{runbooks}");

    let mut back = move_request("1002", "1001");
    back.source = SpaceRef {
        key: "ENG".into(),
        dir: "ENG".into(),
        numeric: Some("2001".into()),
    };
    back.dest = SpaceRef {
        key: "DOCS".into(),
        dir: "DOCS".into(),
        numeric: Some("1001".into()),
    };
    h.run(&back).await.unwrap();
    for page in ["1002", "1004", "2002"] {
        for (space, title, found) in links_of(&h.mock, page).await.unwrap() {
            assert!(
                found,
                "after moving back, page {page} links to {space}:{title}, which is not there"
            );
        }
    }
    assert!(h.clean("DOCS").unwrap() && h.clean("ENG").unwrap());
}

#[tokio::test]
async fn a_link_broken_before_the_move_is_left_alone_and_reported() {
    let mut h = Harness::new().await.unwrap();
    h.mock.seed_page_in(
        "ENG",
        "2005",
        "Stray",
        Some("2001"),
        r#"<p><ac:link><ri:page ri:content-title="Team Handbook" /></ac:link></p>"#,
    );
    h.pull("ENG").await.unwrap();
    let mut request = move_request("2005", "1001");
    request.source = SpaceRef {
        key: "ENG".into(),
        dir: "ENG".into(),
        numeric: Some("2001".into()),
    };
    request.dest = SpaceRef {
        key: "DOCS".into(),
        dir: "DOCS".into(),
        numeric: Some("1001".into()),
    };
    let plan = h.plan(&request).await.unwrap();
    assert!(
        plan.links.is_empty(),
        "nothing to rewrite: {:?}",
        plan.links
    );
    h.run(&request).await.unwrap();
    assert_eq!(
        h.mock.page_body("2005").unwrap(),
        r#"<p><ac:link><ri:page ri:content-title="Team Handbook" /></ac:link></p>"#
    );
    assert!(links_of(&h.mock, "2005")
        .await
        .unwrap()
        .iter()
        .all(|(_, _, found)| *found));
}

#[tokio::test]
async fn a_renamed_page_is_linked_relatively_in_its_new_space() {
    let mut h = Harness::new().await.unwrap();
    let mut request = move_request("1003", "2002");
    request.new_title = Some("Week One Renamed".into());
    let (_, plan) = h.run(&request).await.unwrap();
    let runbooks = h.read("ENG", "Engineering Home/Runbooks.md").unwrap();
    assert!(
        !runbooks.contains("/display/"),
        "{runbooks}\n{:?}",
        plan.warnings
    );
    assert!(runbooks.contains("Week One Renamed.md"), "{runbooks}");
}
