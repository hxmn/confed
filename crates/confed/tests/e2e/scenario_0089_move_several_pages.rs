use crate::instance_root::{add_page, create_root};
use crate::invocation::{envelope, exit_code, run_in, stderr};
use crate::stateful_server::start_stateful_server;
use serde_json::json;

#[tokio::test]
async fn every_page_under_the_home_page_moves_in_one_plan_and_is_verified() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let dst = "ENG:Engineering Home/Runbooks.md";

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "--children-of",
            "DOCS:",
            dst,
            "--dry-run",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(
        env["result"]["roots"],
        json!(["1002", "1004"]),
        "in their order, home page left"
    );
    assert_eq!(env["result"]["summary"]["pages"], 3);
    assert_eq!(confluence.world().writes, [""; 0]);

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "--children-of",
            "DOCS:",
            dst,
            "-y",
            "-m",
            "hand over",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let result = envelope(&out, "instance").unwrap()["result"].clone();
    assert!(
        result["journal_id"].as_str().unwrap().starts_with("mv-"),
        "one journal entry"
    );
    assert_eq!(
        result["verified"],
        json!({
            "pages": 3,
            "at_destination": 3,
            "source_remaining": ["Team Handbook.md"],
            "source_remaining_count": 1,
            "links_resolve": true,
            "workspaces_clean": true,
        })
    );
    let world = confluence.world();
    let moves: Vec<&String> = world
        .writes
        .iter()
        .filter(|w| w.contains("/move/"))
        .collect();
    assert_eq!(
        moves,
        [
            "PUT /rest/api/content/1002/move/append/2002",
            "PUT /rest/api/content/1004/move/append/2002"
        ],
        "appended in their old order"
    );
    for id in ["1002", "1003", "1004"] {
        assert_eq!(world.pages[id].space, "ENG", "{id}");
    }
    assert_eq!(world.pages["1004"].parent.as_deref(), Some("2002"));
    drop(world);

    let out = run_in(root.path(), &["instance", "doctor", "--json"]).unwrap();
    let env = envelope(&out, "instance").unwrap();
    for check in env["result"]["instance"]["checks"].as_array().unwrap() {
        if ["journal", "pages tracked once", "page spaces"]
            .contains(&check["name"].as_str().unwrap())
        {
            assert_eq!(check["status"], "pass", "{check}");
        }
    }
}

#[tokio::test]
async fn several_sources_move_together_and_a_nested_one_is_refused() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "1004",
            "1002",
            "ENG:",
            "--dry-run",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "instance").unwrap()["result"]["roots"],
        json!(["1004", "1002"]),
        "as named"
    );

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "1002",
            "1003",
            "ENG:",
            "--dry-run",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["result"]["blocking"][0]["kind"], "nested_source");

    let out = run_in(
        root.path(),
        &["instance", "mv", "1002", "2002", "OPS:", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 2, "{}", stderr(&out));
    assert_eq!(confluence.world().writes, [""; 0]);
}

#[tokio::test]
async fn a_dry_run_that_cannot_run_still_shows_the_whole_plan_and_what_to_rename() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    add_page(&confluence, "2005", "Onboarding", "ENG", "2001");
    let src = "DOCS:Team Handbook/Onboarding.md";

    let out = run_in(
        root.path(),
        &["instance", "mv", src, "ENG:", "--dry-run", "--json"],
    )
    .unwrap();
    assert_eq!(
        exit_code(&out),
        7,
        "still a failure for scripts: {}",
        stderr(&out)
    );
    let env = envelope(&out, "instance").unwrap();
    let result = &env["result"];
    assert_eq!(result["summary"]["pages"], 2, "the plan is there: {result}");
    assert_eq!(result["pages"].as_array().unwrap().len(), 2);
    let blocker = &result["blocking"][0];
    assert_eq!(blocker["kind"], "title_taken");
    assert_eq!(blocker["existing_page_id"], "2005");
    assert_eq!(blocker["suggested_title"], "Onboarding (DOCS)");
    assert!(env["errors"][0]["message"]
        .as_str()
        .unwrap()
        .contains(r#"title "Onboarding""#));

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            src,
            "ENG:",
            "--on-conflict",
            "suffix",
            "--dry-run",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "instance").unwrap()["result"]["renamed"],
        json!([{
            "page_id": "1002",
            "from_title": "Onboarding",
            "to_title": "Onboarding (DOCS)",
            "reason": "conflict_suffix",
        }]),
        "only the page renamed, not the pages under it"
    );
    assert_eq!(confluence.world().writes, [""; 0]);
}

#[tokio::test]
async fn a_destination_given_by_url_and_not_pulled_yet_is_pulled_alone() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    add_page(&confluence, "2003", "Platform", "ENG", "2001");
    add_page(&confluence, "2004", "Unrelated", "ENG", "2001");
    let dest = format!("{}/spaces/ENG/pages/2003/Platform", server.uri());
    let source = format!("{}/pages/viewpage.action?pageId=1004", server.uri());

    let out = run_in(
        root.path(),
        &["instance", "mv", &source, &dest, "--dry-run", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["result"]["new_parent_id"], "2003");
    assert_eq!(
        env["result"]["pulled"],
        json!([{ "space": "ENG", "page_id": "2003", "path": "Engineering Home/Platform.md" }])
    );
    assert!(root
        .path()
        .join("ENG/Engineering Home/Platform.md")
        .exists());
    assert!(
        !root
            .path()
            .join("ENG/Engineering Home/Unrelated.md")
            .exists(),
        "only what it needs"
    );
    assert_eq!(confluence.world().writes, [""; 0]);

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "https://wiki.example.test/pages/viewpage.action?pageId=1004",
            "ENG:",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 2, "{}", stderr(&out));
}
