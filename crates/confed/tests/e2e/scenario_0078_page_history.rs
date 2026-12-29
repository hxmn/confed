use crate::docs_space::{
    init, start_dc_server, summary, CHILD_FILE, CHILD_PAGE, ROOT_FILE, ROOT_PAGE, SPACE,
};
use crate::invocation::{confed, confed_authed, envelope, exit_code, read, run, stderr, stdout};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn log_without_a_page_reports_recent_activity_across_the_space() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"])).unwrap()),
        0
    );

    let output = run(confed_authed(dir.path(), &["log", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "log").unwrap();

    let result = &value["result"];
    assert_eq!(result["space"], json!(SPACE));
    assert_eq!(
        result["cql"],
        json!("space = \"DOCS\" and type = page order by lastmodified desc"),
        "the server must do the ordering, so --limit means the N most recent"
    );

    let pages = result["pages"].as_array().expect("pages is a list");
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0]["title"], json!("Onboarding"));
    assert_eq!(pages[0]["page_id"], json!(CHILD_PAGE));
    assert_eq!(pages[0]["when"], json!("2026-08-30T09:00:00Z"));
    assert_eq!(
        pages[0]["author"],
        json!("Alice Ng"),
        "expanded version, not a bare stub"
    );
    assert_eq!(pages[0]["version"], json!(1));
    assert_eq!(
        pages[0]["local_path"],
        json!(CHILD_FILE),
        "a pulled page says where to edit it"
    );
    assert_eq!(pages[1]["title"], json!("Team Handbook"));

    let requests = server.received_requests().await.unwrap_or_default();
    let search = requests
        .iter()
        .find(|r| r.url.path() == "/rest/api/search")
        .expect("confed log queried the search endpoint");
    let expand = search
        .url
        .query_pairs()
        .find(|(k, _)| k == "expand")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    assert!(
        expand.contains("content.version"),
        "search was not expanded: {expand}"
    );

    let output = run(confed_authed(dir.path(), &["log"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("Onboarding"), "{text}");
    assert!(text.contains(CHILD_FILE), "{text}");
}

#[tokio::test]
async fn a_local_log_spans_the_space_and_needs_no_credentials() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"])).unwrap()),
        0
    );

    let mut content = read(dir.path(), ROOT_FILE).unwrap();
    content.push_str("\nAn extra paragraph.\n");
    std::fs::write(dir.path().join(ROOT_FILE), content).unwrap();
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["push", "--json"])).unwrap()),
        0
    );

    let output = run(confed(dir.path(), &["log", "--local", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "log").unwrap();

    let result = &value["result"];
    assert_eq!(result["space"], json!(SPACE));
    let entries = result["entries"].as_array().expect("entries is a list");
    assert!(
        entries
            .iter()
            .any(|e| e["op"] == json!("push-update") && e["page"] == json!(ROOT_FILE)),
        "a space-wide log says which page each entry is about: {entries:?}"
    );

    let output = run(confed(
        dir.path(),
        &["log", CHILD_FILE, "--local", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "log").unwrap();
    assert_eq!(value["result"]["page_id"], json!(CHILD_PAGE));
    assert!(
        value["result"]["space"].is_null(),
        "a page log is not a space log"
    );
    for entry in value["result"]["entries"].as_array().unwrap() {
        assert_eq!(entry["page_id"], json!(CHILD_PAGE), "{entry}");
    }
}

#[tokio::test]
async fn an_old_version_is_shown_compared_and_restored() {
    let server = start_dc_server().await;
    let mut old = summary(ROOT_PAGE, "Team Handbook", None, 2);
    old["body"] =
        json!({ "storage": { "value": "<p>The old welcome.</p>", "representation": "storage" } });
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{ROOT_PAGE}")))
        .and(query_param("version", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(old))
        .with_priority(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );

    let shown = envelope(
        &run(confed_authed(
            dir.path(),
            &["log", ROOT_FILE, "--show", "2", "--json"],
        ))
        .unwrap(),
        "log",
    )
    .unwrap();
    assert_eq!(shown["result"]["version"], json!(2));
    assert!(
        shown["result"]["markdown"]
            .as_str()
            .unwrap()
            .contains("The old welcome."),
        "{shown}"
    );

    let output = run(confed_authed(
        dir.path(),
        &["diff", ROOT_FILE, "--version", "2", "--exit-code", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 10, "{}", stderr(&output));
    let diff = envelope(&output, "diff").unwrap();
    assert_eq!(
        diff["result"]["pages"][0]["change"],
        json!("differs_from_version"),
        "{diff}"
    );

    let restored = run(confed_authed(
        dir.path(),
        &["restore", ROOT_FILE, "--version", "2", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&restored), 0, "{}", stderr(&restored));
    envelope(&restored, "restore").unwrap();
    assert!(read(dir.path(), ROOT_FILE)
        .unwrap()
        .contains("The old welcome."));
    assert!(
        read(dir.path(), ROOT_FILE).unwrap().contains("version: 3"),
        "still based on the current version"
    );
    let status = envelope(
        &run(confed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    let root = status["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == json!(ROOT_FILE))
        .unwrap()
        .clone();
    assert_eq!(root["state"], json!("modified"), "{root}");

    let pushed = run(confed_authed(
        dir.path(),
        &["restore", ROOT_FILE, "--version", "2", "--push", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&pushed), 0, "{}", stderr(&pushed));
    let pushed = envelope(&pushed, "restore").unwrap();
    assert_eq!(
        pushed["result"]["push"]["pushed"].as_array().map(Vec::len),
        Some(1),
        "{pushed}"
    );
}

#[tokio::test]
async fn open_prints_a_url_with_no_credential_at_all() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    std::fs::remove_file(dir.path().join(".session.db")).unwrap();

    let output = run(confed(dir.path(), &["open", CHILD_FILE, "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stdout(&output));
    let value = envelope(&output, "open").unwrap();
    assert!(
        value["result"]["url"]
            .as_str()
            .unwrap()
            .contains(CHILD_PAGE),
        "{value}"
    );
}
