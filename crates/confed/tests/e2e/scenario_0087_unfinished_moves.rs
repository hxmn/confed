use crate::instance_root::create_root;
use crate::invocation::{envelope, exit_code, run_in, stderr};
use crate::stateful_server::start_stateful_server;
use serde_json::json;

#[tokio::test]
async fn an_interrupted_move_is_reported_and_resumed_to_the_same_end() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    confluence.world().broken_updates.push("1004".into());

    let src = "DOCS:Team Handbook/Onboarding.md";
    let out = run_in(
        root.path(),
        &["instance", "mv", src, "ENG:", "-y", "-m", "move", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let hint = env["errors"][0]["hint"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(hint.contains("confed instance resume mv-"), "{env}");
    assert_eq!(
        confluence.world().pages["1002"].space,
        "ENG",
        "the server moved"
    );

    let out = run_in(&root.path().join("DOCS"), &["status", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let out = run_in(root.path(), &["instance", "status", "--json"]).unwrap();
    let env = envelope(&out, "instance").unwrap();
    assert!(
        env["warnings"].to_string().contains("unfinished move"),
        "{env}"
    );
    let out = run_in(root.path(), &["instance", "doctor", "--json"]).unwrap();
    let env = envelope(&out, "instance").unwrap();
    let journal = env["result"]["instance"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "journal")
        .unwrap()
        .clone();
    assert_eq!(journal["status"], "fail");
    assert!(
        journal["detail"]
            .as_str()
            .unwrap()
            .contains("after `local_src_removed`"),
        "{journal}"
    );

    let out = run_in(root.path(), &["instance", "abort", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));

    confluence.world().broken_updates.clear();
    let out = run_in(root.path(), &["instance", "resume", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["result"]["resumed_from"], "local_src_removed");
    assert!(confluence.world().pages["1004"]
        .body
        .contains(r#"ri:space-key="ENG""#));

    let out = run_in(root.path(), &["instance", "doctor", "--json"]).unwrap();
    let env = envelope(&out, "instance").unwrap();
    for check in env["result"]["instance"]["checks"].as_array().unwrap() {
        if ["journal", "pages tracked once", "page spaces"]
            .contains(&check["name"].as_str().unwrap())
        {
            assert_eq!(check["status"], "pass", "{check}");
        }
    }
    for key in ["DOCS", "ENG"] {
        let out = run_in(&root.path().join(key), &["status", "--json"]).unwrap();
        let pages = envelope(&out, "status").unwrap()["result"]["pages"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            pages.iter().all(|p| p["state"] == "unchanged"),
            "{key}: {pages:?}"
        );
    }
    let out = run_in(root.path(), &["instance", "resume", "--json"]).unwrap();
    assert_eq!(
        exit_code(&out),
        0,
        "nothing left to resume: {}",
        stderr(&out)
    );
}

#[tokio::test]
async fn a_refused_move_changes_nothing_and_can_be_aborted() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    confluence.world().refuse_moves = Some(403);

    let src = "DOCS:Team Handbook/Onboarding.md";
    let out = run_in(
        root.path(),
        &["instance", "mv", src, "ENG:", "-y", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["errors"][0]["kind"], json!("no_permission"), "{env}");
    let message = env["errors"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("HTTP 403") && message.contains("permission"),
        "{message}"
    );
    assert_eq!(confluence.world().pages["1002"].space, "DOCS");
    assert!(root
        .path()
        .join("DOCS/Team Handbook/Onboarding.md")
        .exists());

    for key in ["DOCS", "ENG"] {
        let out = run_in(&root.path().join(key), &["status", "--json"]).unwrap();
        let warnings = envelope(&out, "status").unwrap()["warnings"].to_string();
        assert!(
            warnings.contains("unfinished move") && warnings.contains("instance resume"),
            "{key}: {warnings}"
        );
    }

    let out = run_in(root.path(), &["instance", "journal", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let entries = envelope(&out, "instance").unwrap()["result"]["entries"].clone();
    assert_eq!(entries.as_array().unwrap().len(), 1, "{entries}");
    assert_eq!(entries[0]["finished"], json!(false));
    assert_eq!(entries[0]["source"], json!("DOCS"));
    let id = entries[0]["id"].as_str().unwrap().to_string();

    let out = run_in(root.path(), &["instance", "abort", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let out = run_in(
        root.path(),
        &["instance", "journal", "--discard", &id, "--json"],
    )
    .unwrap();
    assert_eq!(
        exit_code(&out),
        0,
        "a finished entry goes without --yes: {}",
        stderr(&out)
    );
    let out = run_in(root.path(), &["instance", "journal", "--json"]).unwrap();
    assert_eq!(
        envelope(&out, "instance").unwrap()["result"]["entries"],
        json!([])
    );
    let out = run_in(root.path(), &["instance", "doctor", "--offline", "--json"]).unwrap();
    let env = envelope(&out, "instance").unwrap();
    let journal = env["result"]["instance"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "journal")
        .unwrap()
        .clone();
    assert_eq!(journal["status"], "pass");
    let out = run_in(&root.path().join("DOCS"), &["status", "--json"]).unwrap();
    assert!(!envelope(&out, "status").unwrap()["warnings"]
        .to_string()
        .contains("unfinished move"));
}
