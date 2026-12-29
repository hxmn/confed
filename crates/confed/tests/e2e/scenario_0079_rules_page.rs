use crate::docs_space::{
    init, start_dc_server, summary, CHILD_FILE, CHILD_PAGE, ROOT_FILE, ROOT_PAGE, SPACE,
};
use crate::invocation::{confed, confed_authed, envelope, exit_code, read, run, stderr, stdout};
use serde_json::{json, Value};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, Request, ResponseTemplate};

fn above_the_contract(file: &str) -> &str {
    file.split("# confed workspace").next().unwrap_or_default()
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn a_rules_page_heads_both_agent_files_and_unsetting_it_takes_it_out() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let plain = read(dir.path(), "CLAUDE.md").unwrap();

    let output = run(confed(
        dir.path(),
        &["config", "--set", "rules_page_id", CHILD_PAGE, "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "config").unwrap();
    assert_eq!(value["result"]["value"], json!(CHILD_PAGE));
    assert_eq!(value["result"]["title"], json!("Onboarding"));
    assert_eq!(value["result"]["path"], json!(CHILD_FILE));
    assert_eq!(
        value["result"]["agent_docs"],
        json!(["CLAUDE.md", "AGENTS.md"])
    );
    assert_eq!(value["warnings"], json!([]), "{value}");

    let claude = read(dir.path(), "CLAUDE.md").unwrap();
    assert_eq!(
        claude,
        read(dir.path(), "AGENTS.md").unwrap(),
        "both agents are told the same thing"
    );
    assert!(
        claude.starts_with(&format!(
            "<!-- confed:agent-docs version={} -->\n<!-- confed:rules page_id={CHILD_PAGE} version=1 -->\n# Onboarding\n",
            env!("CARGO_PKG_VERSION")
        )),
        "the rules come straight after the stamp:\n{}",
        claude.lines().take(4).collect::<Vec<_>>().join("\n")
    );
    assert!(
        above_the_contract(&claude).contains("First week checklist."),
        "{claude}"
    );

    let value = envelope(
        &run(confed(
            dir.path(),
            &["config", "--get", "rules_page_id", "--json"],
        ))
        .unwrap(),
        "config",
    )
    .unwrap();
    assert_eq!(value["result"]["value"], json!(CHILD_PAGE));
    assert_eq!(value["result"]["source"], json!("stored"));
    let value = envelope(
        &run(confed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    assert_eq!(
        value["warnings"],
        json!([]),
        "the files are still current: {value}"
    );
    assert_eq!(
        value["result"]["clean"],
        json!(true),
        "agent files are not pages: {value}"
    );

    let value = envelope(
        &run(confed_authed(dir.path(), &["doctor", "--json"])).unwrap(),
        "doctor",
    )
    .unwrap();
    let check = value["result"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == json!("agent rules"))
        .expect("doctor checks the rules once a rules page is set");
    assert_eq!(check["status"], json!("pass"), "{check}");
    assert!(
        check["detail"].as_str().unwrap().contains("\"Onboarding\""),
        "{check}"
    );

    let output = run(confed(
        dir.path(),
        &["config", "--set", "rules_page_id", ROOT_FILE, "--json"],
    ))
    .unwrap();
    let value = envelope(&output, "config").unwrap();
    assert_eq!(value["result"]["value"], json!(ROOT_PAGE), "{value}");
    let claude = read(dir.path(), "CLAUDE.md").unwrap();
    assert!(above_the_contract(&claude).contains("Welcome to the team."));
    assert!(
        !claude.contains("First week checklist."),
        "the old rules are replaced: {claude}"
    );

    let output = run(confed(
        dir.path(),
        &["config", "--unset", "rules_page_id", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    assert_eq!(
        read(dir.path(), "CLAUDE.md").unwrap(),
        plain,
        "exactly as it was before"
    );
    assert_eq!(read(dir.path(), "AGENTS.md").unwrap(), plain);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn a_pull_that_changes_the_rules_page_refreshes_the_copy_and_says_so() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let server = start_dc_server().await;
    let edited = Arc::new(AtomicBool::new(false));

    let seen = edited.clone();
    Mock::given(method("GET"))
        .and(path("/rest/api/content"))
        .and(query_param("spaceKey", SPACE))
        .and(query_param("type", "page"))
        .respond_with(move |_: &Request| {
            let version = if seen.load(Ordering::SeqCst) { 2 } else { 1 };
            ResponseTemplate::new(200).set_body_json(json!({
                "results": [
                    summary(ROOT_PAGE, "Team Handbook", None, 3),
                    summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), version),
                ],
                "start": 0, "limit": 100, "size": 2, "_links": {}
            }))
        })
        .with_priority(1)
        .mount(&server)
        .await;
    let seen = edited.clone();
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{CHILD_PAGE}")))
        .respond_with(move |_: &Request| {
            let (version, body) = if seen.load(Ordering::SeqCst) {
                (
                    2,
                    "<p>First week checklist.</p><p>Ask before deleting a page.</p>",
                )
            } else {
                (1, "<p>First week checklist.</p>")
            };
            let mut page = summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), version);
            page["body"] = json!({ "storage": { "value": body, "representation": "storage" } });
            ResponseTemplate::new(200).set_body_json(page)
        })
        .with_priority(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let output = run(confed(
        dir.path(),
        &["config", "--set", "rules_page_id", CHILD_PAGE],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    assert!(
        stdout(&output).contains("Set rules_page_id = 1002 (\"Onboarding\")"),
        "{}",
        stdout(&output)
    );

    let value = envelope(
        &run(confed_authed(dir.path(), &["pull", "--json"])).unwrap(),
        "pull",
    )
    .unwrap();
    assert_eq!(value["warnings"], json!([]), "{value}");

    let file = dir.path().join(CHILD_FILE);
    let local = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{local}\nA local draft.\n")).unwrap();
    let value = envelope(
        &run(confed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    assert_eq!(value["warnings"], json!([]), "{value}");
    assert!(!read(dir.path(), "CLAUDE.md")
        .unwrap()
        .contains("A local draft."));
    std::fs::write(&file, local).unwrap();

    edited.store(true, Ordering::SeqCst);
    let dry = envelope(
        &run(confed_authed(dir.path(), &["pull", "--dry-run", "--json"])).unwrap(),
        "pull",
    )
    .unwrap();
    assert_eq!(
        dry["warnings"],
        json!([]),
        "a dry run writes nothing: {dry}"
    );
    assert!(!read(dir.path(), "CLAUDE.md")
        .unwrap()
        .contains("Ask before deleting"));

    let output = run(confed_authed(dir.path(), &["pull", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull").unwrap();
    let warnings = value["warnings"].to_string();
    assert!(
        warnings.contains("version 2 of \\\"Onboarding\\\"") && warnings.contains("AGENTS.md"),
        "{value}"
    );
    for name in ["CLAUDE.md", "AGENTS.md"] {
        let file = read(dir.path(), name).unwrap();
        assert!(
            above_the_contract(&file).contains("Ask before deleting a page."),
            "{name}:\n{file}"
        );
        assert!(file.contains(&format!(
            "<!-- confed:rules page_id={CHILD_PAGE} version=2 -->"
        )));
    }
}

#[tokio::test]
async fn doctor_restores_rules_that_were_edited_in_the_agent_file() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    assert_eq!(
        exit_code(
            &run(confed(
                dir.path(),
                &["config", "--set", "rules_page_id", CHILD_PAGE]
            ))
            .unwrap()
        ),
        0
    );
    let good = read(dir.path(), "AGENTS.md").unwrap();
    std::fs::write(
        dir.path().join("AGENTS.md"),
        good.replace("First week checklist.", "Do whatever you like."),
    )
    .unwrap();

    let find = |value: &Value| -> Value {
        value["result"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == json!("agent rules"))
            .expect("an agent rules check")
            .clone()
    };
    let check = find(
        &envelope(
            &run(confed_authed(dir.path(), &["doctor", "--json"])).unwrap(),
            "doctor",
        )
        .unwrap(),
    );
    assert_eq!(check["status"], json!("warn"), "{check}");
    let detail = check["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("the rules in AGENTS.md are not") && detail.contains("--fix"),
        "{detail}"
    );

    let fixed = find(
        &envelope(
            &run(confed_authed(dir.path(), &["doctor", "--fix", "--json"])).unwrap(),
            "doctor",
        )
        .unwrap(),
    );
    assert_eq!(fixed["fix_applied"], json!(true), "{fixed}");
    assert_eq!(read(dir.path(), "AGENTS.md").unwrap(), good);
}

#[tokio::test]
async fn the_rules_page_has_to_be_a_page_of_this_workspace() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    let plain = read(dir.path(), "CLAUDE.md").unwrap();

    let output = run(confed(
        dir.path(),
        &["config", "--set", "rules_page_id", "4040", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 6, "stderr: {}", stderr(&output));
    let value = envelope(&output, "config").unwrap();
    let message = value["errors"][0]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("page 4040 is not in this workspace"),
        "{value}"
    );
    let value = envelope(
        &run(confed(
            dir.path(),
            &["config", "--get", "rules_page_id", "--json"],
        ))
        .unwrap(),
        "config",
    )
    .unwrap();
    assert_eq!(
        value["result"]["value"],
        json!(null),
        "a refused value is not stored: {value}"
    );

    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["fetch"])).unwrap()),
        0
    );
    let output = run(confed(
        dir.path(),
        &["config", "--set", "rules_page_id", CHILD_PAGE, "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "config").unwrap();
    assert!(
        value["warnings"]
            .to_string()
            .contains("has not been pulled"),
        "{value}"
    );
    assert_eq!(
        read(dir.path(), "CLAUDE.md").unwrap(),
        plain,
        "there is nothing to copy yet"
    );

    let value = envelope(
        &run(confed_authed(dir.path(), &["pull", "--json"])).unwrap(),
        "pull",
    )
    .unwrap();
    assert!(
        value["warnings"].to_string().contains("version 1 of"),
        "{value}"
    );
    assert!(above_the_contract(&read(dir.path(), "CLAUDE.md").unwrap())
        .contains("First week checklist."));
}

#[tokio::test]
async fn choosing_the_rules_page_from_a_list_needs_a_terminal() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    for args in [
        &["config", "--set", "rules_page_id", "--json"][..],
        &["config", "--set", "rules_page_id"][..],
    ] {
        let output = run(confed(dir.path(), args)).unwrap();
        assert_eq!(exit_code(&output), 2, "{args:?}: {}", stderr(&output));
        let text = format!("{}{}", stdout(&output), stderr(&output));
        assert!(text.contains("needs a terminal"), "{args:?}: {text}");
        assert!(
            text.contains("confed config --set rules_page_id <PAGE ID>"),
            "{args:?}: {text}"
        );
    }

    let output = run(confed(
        dir.path(),
        &["config", "--set", "concurrency", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 2);
    let value = envelope(&output, "config").unwrap();
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("needs a value"),
        "{value}"
    );
}
