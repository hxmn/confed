use crate::instance_harness::{move_request, Harness, BASE};
use confed_core::crossmove::{self, OnConflict};
use confed_core::instance::Step;
use confed_core::worktree;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one move, checked on the server and in both workspaces"
)]
async fn a_subtree_moves_with_its_ids_comments_and_attachments() {
    let mut h = Harness::new().await.unwrap();
    let comments_before = h.spaces["DOCS"]
        .state()
        .page_comments("1002")
        .unwrap()
        .len();
    let attachments_before = h.spaces["DOCS"]
        .state()
        .page_attachments("1003")
        .unwrap()
        .len();
    assert_eq!((comments_before, attachments_before), (1, 1));

    let (id, plan) = h.run(&move_request("1002", "2002")).await.unwrap();

    assert_eq!(h.mock.page_space("1002").as_deref(), Some("ENG"));
    assert_eq!(h.mock.page_space("1003").as_deref(), Some("ENG"));
    assert_eq!(h.mock.page_parent("1002").as_deref(), Some("2002"));
    assert!(h
        .mock
        .calls()
        .iter()
        .any(|c| c == "move_page_to:1002:append:2002"));

    for page in ["1002", "1003"] {
        assert!(
            h.spaces["DOCS"].state().get_page(page).unwrap().is_none(),
            "{page} left DOCS"
        );
        assert!(
            h.spaces["ENG"].state().get_page(page).unwrap().is_some(),
            "{page} is in ENG"
        );
    }
    assert_eq!(
        h.spaces["ENG"].state().page_comments("1002").unwrap().len(),
        comments_before
    );
    assert_eq!(
        h.spaces["ENG"]
            .state()
            .page_attachments("1003")
            .unwrap()
            .len(),
        attachments_before
    );

    let moved = "Engineering Home/Runbooks/Onboarding.md";
    let child = "Engineering Home/Runbooks/Onboarding/Week One.md";
    assert!(h.spaces["ENG"].absolute(moved).exists());
    assert!(h.spaces["ENG"].absolute(child).exists());
    assert!(h.spaces["ENG"]
        .absolute("Engineering Home/Runbooks/Onboarding/.Week One/plan.txt")
        .exists());
    assert!(!h.spaces["DOCS"]
        .absolute("Team Handbook/Onboarding.md")
        .exists());
    assert!(
        !h.spaces["DOCS"]
            .absolute("Team Handbook/Onboarding")
            .exists(),
        "the empty directory went too"
    );

    let file = h.read("ENG", moved).unwrap();
    assert!(file.contains("space_key: ENG"), "{file}");
    assert!(file.contains("parent_id: '2002'"), "{file}");
    assert!(h.read("ENG", child).unwrap().contains("План работ"));

    assert!(
        file.contains(&format!(
            "[Team Handbook]({BASE}/display/DOCS/Team%20Handbook)"
        )),
        "{file}"
    );
    assert!(
        file.contains("[Week One](<Onboarding/Week One.md>)"),
        "{file}"
    );

    assert!(h
        .mock
        .page_body("1004")
        .unwrap()
        .contains(r#"ri:space-key="ENG" ri:content-title="Onboarding""#));
    assert!(h
        .mock
        .page_body("2002")
        .unwrap()
        .contains(r#"ri:space-key="ENG" ri:content-title="Week One""#));
    assert!(h
        .mock
        .page_body("1002")
        .unwrap()
        .contains(r#"ri:space-key="DOCS" ri:content-title="Team Handbook""#));
    let policies = h.read("DOCS", "Team Handbook/Policies.md").unwrap();
    assert!(
        policies.contains(&format!("{BASE}/display/ENG/Onboarding")),
        "{policies}"
    );
    let runbooks = h.read("ENG", "Engineering Home/Runbooks.md").unwrap();
    assert!(runbooks.contains("Runbooks/Onboarding/Week"), "{runbooks}");

    assert!(
        h.clean("DOCS").unwrap() && h.clean("ENG").unwrap(),
        "both workspaces are clean"
    );
    assert_eq!(
        h.instance.journal_entry(&id).unwrap().unwrap().state,
        Step::Done
    );
    assert!(crossmove::duplicates(&h.spaces).unwrap().is_empty());

    let ids: Vec<&str> = plan.moved.iter().map(|m| m.page_id.as_str()).collect();
    assert_eq!(ids, ["1002", "1003"]);
    assert_eq!(plan.links_rewritten.len(), 3, "{:?}", plan.links_rewritten);
}

#[tokio::test]
async fn state_rows_and_the_cache_move_without_downloading_anything() {
    let mut h = Harness::new().await.unwrap();
    let listings_before = h.mock.attachment_listings().len();
    let cached = h.spaces["DOCS"]
        .page_store()
        .unwrap()
        .versions("1003")
        .unwrap();
    assert!(!cached.is_empty(), "the version is cached");

    let (_, _) = h.run(&move_request("1002", "2002")).await.unwrap();
    assert_eq!(
        h.spaces["ENG"]
            .page_store()
            .unwrap()
            .versions("1003")
            .unwrap(),
        cached
    );
    assert!(
        h.spaces["DOCS"]
            .page_store()
            .unwrap()
            .versions("1003")
            .unwrap()
            .is_empty(),
        "the cache moved too"
    );
    let record = h.spaces["ENG"].state().get_page("1003").unwrap().unwrap();
    assert_eq!(
        record.local_path,
        "Engineering Home/Runbooks/Onboarding/Week One.md"
    );
    assert!(
        !record.render_key.is_empty(),
        "the closing pull rendered it again"
    );
    let downloaded = h.mock.attachment_listings().len() - listings_before;
    assert!(downloaded <= 4, "listed {downloaded} times");
}

#[tokio::test]
async fn a_taken_title_can_take_the_source_key_instead() {
    let mut h = Harness::new().await.unwrap();
    h.mock
        .seed_page_in("ENG", "2003", "Onboarding", Some("2001"), "<p>Ours.</p>");
    h.pull("ENG").await.unwrap();
    let mut request = move_request("1002", "2002");
    request.on_conflict = OnConflict::Suffix;
    let (_, plan) = h.run(&request).await.unwrap();
    assert_eq!(
        plan.pages[0].new_title.as_deref(),
        Some("Onboarding (DOCS)")
    );
    assert_eq!(
        h.mock.page_title("1002").as_deref(),
        Some("Onboarding (DOCS)")
    );
    assert!(h
        .mock
        .page_body("1004")
        .unwrap()
        .contains(r#"ri:content-title="Onboarding (DOCS)""#));
    assert!(h.spaces["ENG"]
        .absolute("Engineering Home/Runbooks/Onboarding (DOCS).md")
        .exists());
    assert!(h.clean("DOCS").unwrap() && h.clean("ENG").unwrap());
}

#[tokio::test]
async fn a_move_the_server_finishes_later_is_waited_for_not_called_a_failure() {
    let mut h = Harness::new().await.unwrap();
    h.mock.lag_moves(6);
    let (_, plan) = h.run(&move_request("1002", "2002")).await.unwrap();
    assert_eq!(plan.moved.len(), 2);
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
async fn an_edit_made_after_the_plan_arrives_in_the_destination() {
    let mut h = Harness::new().await.unwrap();
    let mut plan = h.plan(&move_request("1002", "2002")).await.unwrap();
    let id = h
        .instance
        .journal_begin(crossmove::OP, &serde_json::to_value(&plan).unwrap())
        .unwrap();

    let path = "Team Handbook/Onboarding/Week One.md";
    let edited = h
        .read("DOCS", path)
        .unwrap()
        .replace("день за днём.", "день за днём. Ещё строка.");
    std::fs::write(h.spaces["DOCS"].absolute(path), &edited).unwrap();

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
    .expect("move");

    let moved = "Engineering Home/Runbooks/Onboarding/Week One.md";
    assert!(
        h.read("ENG", moved).unwrap().contains("Ещё строка."),
        "{}",
        h.read("ENG", moved).unwrap()
    );
    let status = worktree::scan(&h.spaces["ENG"]).unwrap();
    assert_eq!(
        status.find("1003").unwrap().state,
        worktree::PageState::Modified
    );
}

#[tokio::test]
async fn a_parent_id_in_another_space_is_refused_by_push() {
    let mut h = Harness::new().await.unwrap();
    let path = "Team Handbook/Policies.md";
    let text = h
        .read("DOCS", path)
        .unwrap()
        .replace("parent_id: '1001'", "parent_id: '2002'");
    std::fs::write(h.spaces["DOCS"].absolute(path), text).unwrap();

    let engine = h.engine("DOCS").unwrap();
    let outcome = engine
        .push(
            h.spaces.get_mut("DOCS").unwrap(),
            &confed_core::sync::PushOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(outcome.cross_space.len(), 1, "{outcome:?}");
    assert!(outcome.pushed.is_empty());
    let reason = &outcome.cross_space[0].reason;
    assert!(
        reason.contains("space ENG") && reason.contains("confed instance mv"),
        "{reason}"
    );
    assert!(outcome.skipped.iter().any(|s| s.path == path));
    assert!(!h.mock.calls().iter().any(|c| c == "update_page:1004"));
    assert_eq!(h.mock.page_parent("1004").as_deref(), Some("1001"));

    let text = h
        .read("DOCS", path)
        .unwrap()
        .replace("parent_id: '2002'", "parent_id: '1002'");
    std::fs::write(h.spaces["DOCS"].absolute(path), text).unwrap();
    let outcome = engine
        .push(
            h.spaces.get_mut("DOCS").unwrap(),
            &confed_core::sync::PushOptions::default(),
        )
        .await
        .unwrap();
    assert!(outcome.cross_space.is_empty());
    assert_eq!(outcome.pushed.len(), 1);
}
