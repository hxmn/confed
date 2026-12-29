use crate::instance_root::{add_page, create_root};
use crate::invocation::{confed, envelope, exit_code, run_in, stderr};
use crate::stateful_server::start_stateful_server;
use serde_json::{json, Value};

#[tokio::test]
async fn locate_and_tree_name_pages_by_id_url_and_path() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    add_page(&confluence, "2003", "Platform", "ENG", "2001");

    let url = format!("{}/display/DOCS/Week+One", server.uri());
    let out = run_in(root.path(), &["instance", "locate", "1002", &url, "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let pages = env["result"]["pages"].as_array().unwrap();
    assert_eq!(pages[0]["file"], "DOCS/Team Handbook/Onboarding.md");
    assert_eq!(pages[0]["local"], true);
    assert_eq!(pages[0]["state"], "unchanged");
    assert_eq!(pages[1]["page_id"], "1003");

    let out = run_in(root.path(), &["instance", "locate", "2003", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 6, "{}", stderr(&out));
    let out = run_in(
        root.path(),
        &["instance", "locate", "2003", "--remote", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let page = &env["result"]["pages"][0];
    assert_eq!(
        (page["space"].clone(), page["local"].clone()),
        (json!("ENG"), json!(false))
    );
    assert_eq!(page["remote_version"], 1);

    let out = run_in(
        root.path(),
        &["instance", "tree", "1001", "--depth", "1", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let ids: Vec<&str> = env["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["page_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["1002", "1004"],
        "children only, not the files beside them"
    );

    let out = run_in(
        root.path(),
        &["instance", "tree", "ENG:", "--remote", "--json"],
    )
    .unwrap();
    let env = envelope(&out, "instance").unwrap();
    let platform = env["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["page_id"] == "2003")
        .cloned()
        .unwrap();
    assert_eq!(
        (platform["local"].clone(), platform["depth"].clone()),
        (json!(false), json!(1))
    );

    let out = run_in(
        &root.path().join("DOCS"),
        &["tree", "Team Handbook/Onboarding.md", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "tree").unwrap()["result"]["pages"][0]["page_id"],
        "1003"
    );
}

#[tokio::test]
async fn status_summarizes_and_select_prints_just_what_is_asked() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();

    let out = run_in(root.path(), &["instance", "status", "--summary", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let docs = &env["result"]["spaces"][0]["result"];
    assert_eq!(docs["counts_by_state"], json!({ "unchanged": 4 }));
    assert!(docs.get("pages").is_none());

    let out = run_in(
        root.path(),
        &[
            "instance",
            "status",
            "--summary",
            "--select",
            "spaces.*.result.clean",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let selected: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(selected, json!([true, true]));

    let select = |path: &str| -> Value {
        let out = run_in(
            root.path(),
            &["instance", "status", "--summary", "--select", path],
        )
        .unwrap();
        assert_eq!(exit_code(&out), 0, "{path}: {}", stderr(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    };
    assert_eq!(select("spaces[space_key=ENG].dir"), json!(["ENG"]));
    assert_eq!(
        select("spaces.0.result.counts_by_state.*"),
        json!({ "unchanged": 4 })
    );

    let out = run_in(
        root.path(),
        &["instance", "status", "--select", "spaces[space_key=ENG"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 2, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert!(
        env["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("--select"),
        "{env}"
    );
}

#[tokio::test]
async fn old_agent_docs_are_named_by_every_instance_command() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    for file in ["CLAUDE.md", "DOCS/CLAUDE.md"] {
        let path = root.path().join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        let (_, rest) = text.split_once('\n').unwrap();
        std::fs::write(
            &path,
            format!("<!-- confed:agent-docs version=0.0.1 -->\n{rest}"),
        )
        .unwrap();
    }
    let out = run_in(root.path(), &["instance", "status", "--json"]).unwrap();
    let env = envelope(&out, "instance").unwrap();
    let warning = env["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|w| w.contains("instance doctor --fix"))
        .unwrap_or_else(|| panic!("{env}"))
        .to_string();
    assert!(
        warning.contains("CLAUDE.md (confed 0.0.1)") && warning.contains("DOCS/CLAUDE.md"),
        "{warning}"
    );

    let out = run_in(
        root.path(),
        &["instance", "doctor", "--fix", "--offline", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let out = run_in(root.path(), &["instance", "status", "--json"]).unwrap();
    assert_eq!(envelope(&out, "instance").unwrap()["warnings"], json!([]));
}

#[tokio::test]
async fn progress_can_be_read_as_json_lines_and_a_closed_pipe_is_no_panic() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let out = run_in(
        root.path(),
        &["instance", "pull", "--progress", "jsonl", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let events: Vec<Value> = stderr(&out)
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "stage_done" && e["stage"] == "Listing pages"),
        "{events:?}"
    );
    assert!(events.iter().all(|e| e["elapsed_ms"].is_u64()));

    let mut child = confed(root.path(), &["instance", "status", "--json"])
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    assert!(!stderr(&out).contains("panicked"), "{}", stderr(&out));
}
