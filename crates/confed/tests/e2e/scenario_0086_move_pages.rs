use crate::instance_root::create_root;
use crate::invocation::{envelope, exit_code, read, run_in, stderr};
use crate::stateful_server::{start_stateful_server, Page};
use serde_json::json;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn a_page_tree_moves_to_another_space_and_both_end_clean() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();

    let src = "DOCS:Team Handbook/Onboarding.md";
    let dst = "ENG:Engineering Home/Runbooks.md";
    let out = run_in(
        root.path(),
        &["instance", "mv", src, dst, "--dry-run", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let plan = &env["result"];
    let pages: Vec<&str> = plan["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["page_id"].as_str().unwrap())
        .collect();
    assert_eq!(pages, ["1002", "1003"], "the whole subtree");
    let linkers: Vec<&str> = plan["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["page_id"].as_str().unwrap())
        .collect();
    assert!(
        linkers.contains(&"1004") && linkers.contains(&"2002") && linkers.contains(&"1002"),
        "{linkers:?}"
    );
    assert!(
        confluence.world().writes.is_empty(),
        "a dry run writes nothing"
    );

    let out = run_in(root.path(), &["instance", "mv", src, dst, "--json"]).unwrap();
    assert_eq!(exit_code(&out), 2, "{}", stderr(&out));

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            src,
            dst,
            "-m",
            "Engineering owns onboarding",
            "-y",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let result = &env["result"];
    assert!(result["journal_id"].as_str().unwrap().starts_with("mv-"));
    let moved: Vec<&str> = result["moved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["page_id"].as_str().unwrap())
        .collect();
    assert_eq!(moved, ["1002", "1003"], "same ids");
    assert_eq!(
        result["moved"][0]["to"]["path"],
        "Engineering Home/Runbooks/Onboarding.md"
    );

    {
        let world = confluence.world();
        assert_eq!(world.pages["1002"].space, "ENG");
        assert_eq!(world.pages["1003"].space, "ENG");
        assert!(world.pages["1004"]
            .body
            .contains(r#"ri:space-key="ENG" ri:content-title="Onboarding""#));
        assert!(world.pages["2002"]
            .body
            .contains(r#"ri:space-key="ENG" ri:content-title="Week One""#));
    }

    let moved_file = read(root.path(), "ENG/Engineering Home/Runbooks/Onboarding.md").unwrap();
    assert!(moved_file.contains("space_key: ENG"), "{moved_file}");
    assert!(root
        .path()
        .join("ENG/Engineering Home/Runbooks/Onboarding/Week One.md")
        .exists());
    assert!(!root
        .path()
        .join("DOCS/Team Handbook/Onboarding.md")
        .exists());
    assert!(!root.path().join("DOCS/Team Handbook/Onboarding").exists());

    for key in ["DOCS", "ENG"] {
        let out = run_in(&root.path().join(key), &["status", "--json"]).unwrap();
        assert_eq!(exit_code(&out), 0, "{key}: {}", stderr(&out));
        let pages = envelope(&out, "status").unwrap()["result"]["pages"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            pages.iter().all(|p| p["state"] == "unchanged"),
            "{key}: {pages:?}"
        );
    }
    let out = run_in(root.path(), &["instance", "doctor", "--json"]).unwrap();
    let env = envelope(&out, "instance").unwrap();
    let checks = env["result"]["instance"]["checks"].as_array().unwrap();
    for name in ["pages tracked once", "journal", "page spaces"] {
        let check = checks.iter().find(|c| c["name"] == name).unwrap();
        assert_eq!(check["status"], "pass", "{check}");
    }
}

#[tokio::test]
async fn a_dry_run_move_of_an_unpushed_file_moves_nothing() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let draft = root.path().join("DOCS/Team Handbook/Draft.md");
    std::fs::write(&draft, "---\ntitle: Draft\n---\n\nNot pushed yet.\n").unwrap();
    let src = "DOCS:Team Handbook/Draft.md";

    let out = run_in(
        root.path(),
        &["instance", "mv", src, "ENG:", "--dry-run", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["result"]["dry_run"], json!(true), "{env}");
    assert!(draft.exists(), "a dry run moves nothing");
    assert!(!root.path().join("ENG/Draft.md").exists());

    let out = run_in(root.path(), &["instance", "mv", src, "ENG:", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 2, "{}", stderr(&out));
    assert!(draft.exists());
    let out = run_in(
        root.path(),
        &["instance", "mv", src, "ENG:", "--yes", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert!(!draft.exists() && root.path().join("ENG/Draft.md").exists());
}

#[tokio::test]
async fn a_dry_run_move_with_push_first_is_refused_before_any_write() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let file = root.path().join("DOCS/Team Handbook/Onboarding.md");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}\nAn unpushed line.\n")).unwrap();

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "1002",
            "ENG:",
            "--push-first",
            "-m",
            "tidy",
            "--dry-run",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 2, "{}", stderr(&out));
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );
}

#[tokio::test]
async fn push_first_moves_a_page_without_children() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let file = root.path().join("DOCS/Team Handbook/Policies.md");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}\nAn unpushed line.\n")).unwrap();

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "1004",
            "ENG:",
            "--push-first",
            "-m",
            "tidy",
            "-y",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(
        exit_code(&out),
        0,
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        stderr(&out)
    );
    let world = confluence.world();
    assert!(
        world.pages["1004"].body.contains("An unpushed line."),
        "pushed first"
    );
    assert_eq!(world.pages["1004"].space, "ENG");
}

#[tokio::test]
async fn a_move_into_a_workspace_that_will_not_open_says_why() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    std::fs::remove_file(root.path().join("ENG/.state.db")).unwrap();

    for args in [
        &["instance", "mv", "1002", "ENG:", "--dry-run", "--json"][..],
        &[
            "instance",
            "mv",
            "--children-of",
            "DOCS:Team Handbook.md",
            "ENG:",
            "--dry-run",
            "--json",
        ],
    ] {
        let out = run_in(root.path(), args).unwrap();
        assert_eq!(
            exit_code(&out),
            7,
            "{args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            stderr(&out)
        );
        let env = envelope(&out, "instance").unwrap();
        let message = env["errors"][0]["message"].as_str().unwrap_or_default();
        assert!(message.contains("ENG"), "{env}");
    }
}

#[tokio::test]
async fn moves_that_cannot_be_made_are_refused_before_any_write() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();

    let out = run_in(
        root.path(),
        &["instance", "mv", "1001", "ENG:", "--dry-run", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    assert!(envelope(&out, "instance").unwrap()["errors"][0]["message"]
        .as_str()
        .unwrap()
        .contains("home page"));

    let week = root
        .path()
        .join("DOCS/Team Handbook/Onboarding/Week One.md");
    let mut text = std::fs::read_to_string(&week).unwrap();
    text.push_str("\nUnpushed.\n");
    std::fs::write(&week, text).unwrap();
    {
        let mut world = confluence.world();
        world.pages.insert(
            "2005".into(),
            Page {
                title: "Onboarding".into(),
                space: "ENG".into(),
                parent: Some("2001".into()),
                version: 1,
                body: "<p/>".into(),
            },
        );
    }
    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "DOCS:Team Handbook/Onboarding.md",
            "ENG:",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let message = envelope(&out, "instance").unwrap()["errors"][0]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        message.contains("Week One.md: has local changes"),
        "{message}"
    );
    assert!(message.contains(r#"title "Onboarding""#), "{message}");

    let held = std::fs::File::create(root.path().join("ENG/.confed.lock")).unwrap();
    held.lock().unwrap();
    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "DOCS:Team Handbook/Policies.md",
            "ENG:",
            "-y",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    drop(held);

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "DOCS:Team Handbook/Policies.md",
            "DOCS:",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 2, "{}", stderr(&out));
    let out = run_in(
        root.path(),
        &["instance", "mv", "NOPE:x.md", "ENG:", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 2, "{}", stderr(&out));

    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );
}

#[tokio::test]
async fn single_space_commands_point_at_instance_mv_for_another_space() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let docs = root.path().join("DOCS");

    let out = run_in(
        &docs,
        &[
            "mv",
            "Team Handbook/Policies.md",
            "../ENG/Engineering Home/Policies.md",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 2, "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("confed instance mv \"DOCS:Team Handbook/Policies.md\" \"ENG:Engineering Home/Policies.md\""), "{err}");
    assert!(docs.join("Team Handbook/Policies.md").exists());

    let path = docs.join("Team Handbook/Policies.md");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("parent_id: '1001'", "parent_id: '2001'");
    std::fs::write(&path, text).unwrap();
    let out = run_in(&docs, &["push", "-m", "move it", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "push").unwrap();
    let message = env["errors"][0]["message"].as_str().unwrap();
    assert!(
        message.contains(r#"confed instance mv "DOCS:Team Handbook/Policies.md" 2001"#),
        "the hint is a command that works as it is: {message}"
    );
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );
}

#[tokio::test]
async fn a_move_beside_a_sibling_needs_no_destination() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "DOCS:Team Handbook/Policies.md",
            "--before",
            "ENG:Engineering Home/Runbooks.md",
            "--dry-run",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["result"]["dest"], "ENG", "{env}");
    assert_eq!(env["result"]["position"], "before", "{env}");
    assert_eq!(confluence.world().writes, [""; 0]);
}
