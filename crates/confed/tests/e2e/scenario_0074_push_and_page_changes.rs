use crate::docs_space::{
    init, last_body, mutations, start_dc_server, summary, CHILD_FILE, CHILD_PAGE, ROOT_FILE,
    ROOT_PAGE,
};
use crate::invocation::{confed, confed_authed, envelope, exit_code, read, run, stderr, stdout};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn a_dry_run_push_reports_the_page_without_sending_anything() {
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

    let output = run(confed_authed(dir.path(), &["push", "--dry-run", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "push").unwrap();
    assert_eq!(value["result"]["dry_run"], json!(true));
    let pushed = value["result"]["pushed"].as_array().unwrap();
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed[0]["path"], json!(ROOT_FILE));
    assert_eq!(pushed[0]["from_version"], json!(3));
    assert_eq!(
        pushed[0]["to_version"],
        json!(4),
        "a dry run predicts the next version"
    );
    assert_eq!(pushed[0]["ops"], json!(["body"]));

    assert_eq!(
        mutations(&server).await,
        Vec::<String>::new(),
        "--dry-run must not mutate anything"
    );

    let output = run(confed_authed(
        dir.path(),
        &["push", "--json", "-m", "from the test"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "push").unwrap();
    assert_eq!(value["result"]["dry_run"], json!(false));
    let pushed = value["result"]["pushed"].as_array().unwrap();
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed[0]["to_version"], json!(4));

    assert_eq!(
        mutations(&server).await,
        vec![format!("PUT /rest/api/content/{ROOT_PAGE}")],
        "push sends exactly one update"
    );

    let sent = last_body(&server, "PUT").await.unwrap();
    assert_eq!(sent["version"]["number"], json!(4), "push sends base + 1");
    assert_eq!(sent["version"]["message"], json!("from the test"));
    let storage = sent["body"]["storage"]["value"].as_str().unwrap();
    assert!(
        storage.contains("An extra paragraph"),
        "the edit reached the server: {storage}"
    );
    assert!(
        storage.contains("Welcome to the team"),
        "untouched content survives: {storage}"
    );

    let value = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    assert_eq!(value["result"]["clean"], json!(true));
    assert!(read(dir.path(), ROOT_FILE).unwrap().contains("version: 4"));
}

#[tokio::test]
async fn push_shortcuts_fail_when_the_server_refuses() {
    let server = start_dc_server().await;
    for (verb, route) in [
        ("DELETE", format!("/rest/api/content/{CHILD_PAGE}")),
        ("POST", "/rest/api/content".to_string()),
        (
            "POST",
            format!("/rest/api/content/{ROOT_PAGE}/child/attachment"),
        ),
    ] {
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(
                ResponseTemplate::new(400)
                    .set_body_json(json!({ "statusCode": 400, "message": "refused" })),
            )
            .mount(&server)
            .await;
    }
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let file = dir.path().join("diagram.png");
    std::fs::write(&file, b"png").unwrap();

    for (command, args) in [
        ("rm", vec!["rm", CHILD_FILE, "--push", "--yes", "--json"]),
        (
            "new",
            vec!["new", "Team Handbook/Fresh", "--push", "--json"],
        ),
        (
            "attach",
            vec![
                "attach",
                ROOT_FILE,
                file.to_str().unwrap(),
                "--push",
                "--json",
            ],
        ),
    ] {
        let output = run(confed_authed(dir.path(), &args)).unwrap();
        assert_ne!(exit_code(&output), 0, "{command}: {}", stdout(&output));
        let value = envelope(&output, command).unwrap();
        assert_eq!(value["confed"]["ok"], json!(false), "{command}: {value}");
        assert!(
            !value["errors"].as_array().unwrap().is_empty(),
            "{command}: {value}"
        );
    }
}

#[tokio::test]
async fn new_with_push_keeps_the_fields_of_new() {
    let server = start_dc_server().await;
    let mut created = summary("3001", "Fresh", Some(ROOT_PAGE), 1);
    created["body"] = json!({ "storage": { "value": "", "representation": "storage" } });
    Mock::given(method("POST"))
        .and(path("/rest/api/content"))
        .respond_with(ResponseTemplate::new(200).set_body_json(created))
        .with_priority(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );

    let output = run(confed_authed(
        dir.path(),
        &["new", "Team Handbook/Fresh", "--push", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "new").unwrap();
    assert_eq!(
        value["result"]["created_file"],
        json!("Team Handbook/Fresh.md"),
        "{value}"
    );
    assert_eq!(
        value["result"]["push"]["created"][0]["page_id"],
        json!("3001"),
        "{value}"
    );
}

#[tokio::test]
async fn new_takes_the_workspace_lock() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    let held = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.path().join(".confed.lock"))
        .unwrap();
    held.lock().unwrap();
    let output = run(confed(dir.path(), &["new", "Draft", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 7, "{}", stderr(&output));
    assert!(!dir.path().join("Draft.md").exists());
    held.unlock().unwrap();
    let output = run(confed(dir.path(), &["new", "Draft", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
}

#[tokio::test]
async fn moving_into_a_folder_keeps_the_name() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    std::fs::create_dir_all(dir.path().join("Archive")).unwrap();

    let output = run(confed(
        dir.path(),
        &["mv", CHILD_FILE, "Archive/", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "mv").unwrap();
    assert_eq!(
        value["result"]["to"],
        json!("Archive/Onboarding.md"),
        "{value}"
    );
    assert_eq!(value["result"]["title_changed"], json!(false), "{value}");
    assert!(read(dir.path(), "Archive/Onboarding.md")
        .unwrap()
        .contains("title: Onboarding"));

    let output = run(confed(
        dir.path(),
        &["mv", "Archive/Onboarding.md", "Team Handbook", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert_eq!(
        envelope(&output, "mv").unwrap()["result"]["to"],
        json!(CHILD_FILE)
    );
}

#[tokio::test]
async fn rm_previews_and_deletes_only_what_it_names() {
    let server = start_dc_server().await;
    Mock::given(method("DELETE"))
        .and(path(format!("/rest/api/content/{CHILD_PAGE}")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let root = read(dir.path(), ROOT_FILE).unwrap();
    std::fs::write(
        dir.path().join(ROOT_FILE),
        root.replace("Welcome", "Unpushed"),
    )
    .unwrap();

    let dry = envelope(
        &run(confed_authed(
            dir.path(),
            &["rm", CHILD_FILE, "--push", "--dry-run", "--json"],
        ))
        .unwrap(),
        "rm",
    )
    .unwrap();
    assert_eq!(dry["result"]["dry_run"], json!(true), "{dry}");
    assert!(
        dir.path().join(CHILD_FILE).exists(),
        "a dry run removes nothing"
    );
    assert_eq!(mutations(&server).await, [""; 0]);

    let output = run(confed_authed(
        dir.path(),
        &["rm", CHILD_FILE, "--push", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 2, "{}", stdout(&output));
    assert!(
        dir.path().join(CHILD_FILE).exists(),
        "the file is untouched"
    );
    assert!(
        mutations(&server).await.is_empty(),
        "the server is untouched"
    );

    let output = run(confed_authed(
        dir.path(),
        &["rm", CHILD_FILE, "--push", "--yes", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "rm").unwrap();
    assert_eq!(
        value["result"]["removed"][0]["server_deleted"],
        json!(true),
        "{value}"
    );
    assert_eq!(
        mutations(&server).await,
        vec![format!("DELETE /rest/api/content/{CHILD_PAGE}")],
        "only the named page; the edited root was not pushed"
    );

    let local = run(confed_authed(
        dir.path(),
        &["log", "--local", CHILD_PAGE, "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&local), 0, "{}", stderr(&local));
    let live = run(confed_authed(
        dir.path(),
        &["comment", "list", CHILD_PAGE, "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&live), 0, "{}", stderr(&live));
    let live = envelope(&live, "comment").unwrap();
    assert_eq!(live["result"]["source"], json!("server"), "{live}");
}

#[tokio::test]
async fn local_moves_and_removals_need_no_credentials() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    std::fs::remove_file(dir.path().join(".session.db")).unwrap();
    drop(server);

    let output = run(confed(
        dir.path(),
        &["mv", CHILD_FILE, "Week One.md", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "mv").unwrap();
    assert_eq!(value["result"]["to"], json!("Week One.md"), "{value}");
    assert!(dir.path().join("Week One.md").exists());
    assert!(!dir.path().join(CHILD_FILE).exists());

    let output = run(confed(
        dir.path(),
        &["rm", "Week One.md", "--dry-run", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert!(
        dir.path().join("Week One.md").exists(),
        "a dry run removes nothing"
    );

    let output = run(confed(dir.path(), &["rm", "Week One.md", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert!(!dir.path().join("Week One.md").exists());

    let status = envelope(
        &run(confed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    assert!(
        status.to_string().contains("deleted"),
        "the next push has a deletion to send: {status}"
    );

    let file = dir.path().join("diagram.txt");
    std::fs::write(&file, "Фраза 1.").unwrap();
    let output = run(confed(
        dir.path(),
        &["attach", ROOT_FILE, file.to_str().unwrap(), "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "attach: {}", stderr(&output));
    let output = run(confed(
        dir.path(),
        &["comment", "add", ROOT_FILE, "-m", "Фраза 2.", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "comment add: {}", stderr(&output));
}
