use crate::docs_space::{
    init, mutations, start_dc_server, summary, CHILD_FILE, CHILD_PAGE, ROOT_FILE, ROOT_PAGE, SPACE,
};
use crate::invocation::{confed, confed_authed, envelope, exit_code, read, run, stderr, stdout};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn pull_materializes_the_hierarchy_and_status_is_then_clean() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    let output = run(confed_authed(dir.path(), &["pull", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull").unwrap();

    let created = value["result"]["created"]
        .as_array()
        .expect("created is a list");
    let mut paths: Vec<&str> = created
        .iter()
        .map(|c| c["path"].as_str().unwrap())
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, [ROOT_FILE, CHILD_FILE]);
    assert_eq!(value["result"]["dry_run"], json!(false));

    assert!(dir.path().join(ROOT_FILE).exists());
    assert!(dir.path().join(CHILD_FILE).exists());

    let child = read(dir.path(), CHILD_FILE).unwrap();
    assert!(child.contains("title: Onboarding"), "{child}");
    assert!(child.contains("First week checklist"), "{child}");
    assert!(
        child.contains("page_id: '1002'"),
        "the managed block records the page id: {child}"
    );

    let output = run(confed_authed(dir.path(), &["status", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "status").unwrap();
    assert_eq!(
        value["result"]["clean"],
        json!(true),
        "a fresh pull must leave a clean tree"
    );
    assert_eq!(value["result"]["space"], json!(SPACE));
    assert_eq!(value["result"]["pages"].as_array().unwrap().len(), 2);
    for page in value["result"]["pages"].as_array().unwrap() {
        assert_eq!(page["state"], json!("unchanged"), "{page}");
    }
}

#[tokio::test]
async fn a_pull_filter_that_matches_nothing_pulls_nothing() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let edited = read(dir.path(), ROOT_FILE)
        .unwrap()
        .replace("Welcome", "Welcome, edited locally,");
    std::fs::write(dir.path().join(ROOT_FILE), &edited).unwrap();

    Mock::given(method("GET"))
        .and(path("/rest/api/search"))
        .and(wiremock::matchers::query_param_contains(
            "cql",
            "nosuchlabel",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [], "start": 0, "limit": 25, "size": 0, "_links": {}
        })))
        .with_priority(1)
        .mount(&server)
        .await;

    for args in [
        &["pull", "--label", "nosuchlabel", "--reset", "--json"][..],
        &[
            "pull",
            "--cql",
            "title = \"nosuchlabel\"",
            "--reset",
            "--json",
        ],
    ] {
        let output = run(confed_authed(dir.path(), args)).unwrap();
        assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
        let value = envelope(&output, "pull").unwrap();
        assert_eq!(value["result"]["updated"], json!([]), "{value}");
        assert_eq!(value["result"]["discarded"], json!([]), "{value}");
        assert!(
            value["warnings"].to_string().contains("no page matches"),
            "{value}"
        );
        assert_eq!(
            read(dir.path(), ROOT_FILE).unwrap(),
            edited,
            "the local edit is untouched"
        );
    }
}

#[tokio::test]
async fn a_folder_scope_selects_its_pages_and_a_typo_exits_6() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let edited = read(dir.path(), CHILD_FILE)
        .unwrap()
        .replace("checklist", "checklist, edited");
    std::fs::write(dir.path().join(CHILD_FILE), edited).unwrap();

    let folder = CHILD_FILE.rsplit_once('/').unwrap().0.to_string();
    for scope in [folder.clone(), format!("{folder}/"), ".".to_string()] {
        let output = run(confed(dir.path(), &["diff", "--json", &scope])).unwrap();
        let value = envelope(&output, "diff").unwrap();
        assert!(
            value.to_string().contains("checklist, edited"),
            "{scope}: {value}"
        );
        let output = run(confed_authed(
            dir.path(),
            &["push", "--dry-run", "--json", &scope],
        ))
        .unwrap();
        assert_eq!(exit_code(&output), 0, "{scope}: {}", stdout(&output));
        let value = envelope(&output, "push").unwrap();
        assert_eq!(
            value["result"]["pushed"].as_array().map(Vec::len),
            Some(1),
            "{scope}: {value}"
        );
    }

    for args in [
        &["diff", "--exit-code", "nosuch.md"][..],
        &["push", "--dry-run", "nosuch.md"],
        &["pull", "--dry-run", "nosuch.md"],
    ] {
        let output = run(confed_authed(dir.path(), args)).unwrap();
        assert_eq!(exit_code(&output), 6, "{args:?}: {}", stderr(&output));
        assert!(
            stderr(&output).contains("nosuch.md"),
            "{args:?}: {}",
            stderr(&output)
        );
    }
}

#[tokio::test]
async fn pull_adopts_the_files_of_a_workspace_whose_state_was_rebuilt() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"])).unwrap()),
        0
    );

    let mut content = read(dir.path(), ROOT_FILE).unwrap();
    content.push_str("\nWork I have not pushed yet.\n");
    std::fs::write(dir.path().join(ROOT_FILE), content).unwrap();

    std::fs::remove_file(dir.path().join(".state.db")).unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    let value = envelope(
        &run(confed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    let page = value["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == json!(ROOT_FILE))
        .expect("the file is still listed");
    assert_eq!(page["state"], json!("untracked"));

    let output = run(confed_authed(dir.path(), &["pull", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "pull").unwrap();
    assert!(
        value["result"]["adopted"].to_string().contains(ROOT_FILE),
        "{value}"
    );
    assert!(read(dir.path(), ROOT_FILE)
        .unwrap()
        .contains("Work I have not pushed yet"));
    let value = envelope(
        &run(confed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    for page in value["result"]["pages"].as_array().unwrap() {
        let expected = if page["path"] == json!(ROOT_FILE) {
            "modified"
        } else {
            "unchanged"
        };
        assert_eq!(page["state"], json!(expected), "{page}");
    }
}

#[tokio::test]
async fn fetch_refreshes_remote_state_without_touching_working_files() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    let output = run(confed_authed(dir.path(), &["fetch", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));

    let value = envelope(&output, "fetch").unwrap();
    assert_eq!(value["result"]["fetched"], json!(2));
    assert_eq!(value["result"]["failed"], json!([]));

    assert!(
        !dir.path().join(ROOT_FILE).exists(),
        "`fetch` must not write page files"
    );

    let value = envelope(
        &run(confed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    assert_eq!(value["result"]["clean"], json!(false));
    for page in value["result"]["pages"].as_array().unwrap() {
        assert_eq!(page["state"], json!("remote_new"), "{page}");
    }
}

#[tokio::test]
async fn status_fetch_warns_about_a_page_it_could_not_read() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );

    Mock::given(method("GET"))
        .and(path("/rest/api/content"))
        .and(query_param("spaceKey", SPACE))
        .and(query_param("type", "page"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                summary(ROOT_PAGE, "Team Handbook", None, 4),
                summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), 1),
            ],
            "start": 0, "limit": 100, "size": 2, "_links": {}
        })))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{ROOT_PAGE}")))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .with_priority(1)
        .mount(&server)
        .await;

    let output = run(confed_authed(dir.path(), &["status", "--fetch", "--json"])).unwrap();
    let value = envelope(&output, "status").unwrap();
    let warnings = value["warnings"].to_string();
    assert!(
        warnings.contains("could not be read") && warnings.contains("Team Handbook"),
        "{value}"
    );
}

#[tokio::test]
async fn status_names_a_file_moved_by_hand() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    std::fs::rename(dir.path().join(CHILD_FILE), dir.path().join("Moved.md")).unwrap();

    let output = run(confed(dir.path(), &["status"])).unwrap();
    let text = stdout(&output);
    assert!(!text.contains("Everything is in sync"), "{text}");
    assert!(
        text.contains("Moved locally") && text.contains(CHILD_FILE),
        "{text}"
    );
    let output = run(confed(dir.path(), &["status", "--json"])).unwrap();
    assert_eq!(
        envelope(&output, "status").unwrap()["result"]["clean"],
        json!(false)
    );
}

#[tokio::test]
async fn status_counts_attachments_waiting_to_be_pushed() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let output = run(confed(dir.path(), &["status", "--exit-code", "--json"])).unwrap();
    assert_eq!(
        exit_code(&output),
        0,
        "clean after a pull: {}",
        stderr(&output)
    );

    let sidecar = dir.path().join(".Team Handbook");
    std::fs::create_dir_all(&sidecar).unwrap();
    std::fs::write(sidecar.join("diagram.png"), b"png").unwrap();
    let output = run(confed(dir.path(), &["status", "--exit-code", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 10, "{}", stderr(&output));
    let value = envelope(&output, "status").unwrap();
    assert_eq!(value["result"]["clean"], json!(false), "{value}");
    let page = value["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == json!(ROOT_FILE))
        .unwrap();
    assert_eq!(page["attachments_pending"], json!(1), "{page}");
    let short = run(confed(dir.path(), &["status", "--short"])).unwrap();
    assert!(
        stdout(&short).contains("+1 attachment"),
        "{}",
        stdout(&short)
    );
}

#[tokio::test]
async fn page_paths_resolve_from_the_current_directory() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let sub = dir.path().join("Team Handbook");

    for reference in [
        "Onboarding.md",
        "Onboarding",
        "./Onboarding.md",
        CHILD_FILE,
        "1002",
    ] {
        let output = run(confed_authed(
            &sub,
            &["comment", "list", reference, "--json"],
        ))
        .unwrap();
        assert_eq!(exit_code(&output), 0, "{reference}: {}", stderr(&output));
        assert_eq!(
            envelope(&output, "comment").unwrap()["result"]["page_id"],
            json!(CHILD_PAGE)
        );
    }
    let output = run(confed_authed(
        &sub,
        &["comment", "list", "../Team Handbook.md", "--json"],
    ))
    .unwrap();
    assert_eq!(
        envelope(&output, "comment").unwrap()["result"]["page_id"],
        json!(ROOT_PAGE)
    );

    let output = run(confed_authed(&sub, &["comment", "list", "Onbaording.md"])).unwrap();
    assert_eq!(exit_code(&output), 6);
    let err = stderr(&output);
    assert!(
        err.contains("Team Handbook/Onbaording.md"),
        "says where it looked: {err}"
    );
    assert!(
        err.contains("did you mean `Team Handbook/Onboarding.md`"),
        "suggests: {err}"
    );
    let output = run(confed_authed(&sub, &["comment", "list", "Onbaording.md"])).unwrap();
    assert!(
        stderr(&output).contains("did you mean"),
        "a swap: {}",
        stderr(&output)
    );
    let output = run(confed_authed(
        dir.path(),
        &["comment", "list", "Taem Handbook.md"],
    ))
    .unwrap();
    assert!(
        stderr(&output).contains("did you mean `Team Handbook.md`"),
        "a swap at the root: {}",
        stderr(&output)
    );

    std::fs::write(
        sub.join("Onboarding.md"),
        read(dir.path(), CHILD_FILE)
            .unwrap()
            .replace("First week checklist.", "Edited."),
    )
    .unwrap();
    let output = run(confed_authed(
        &sub,
        &["diff", "--name-only", "Onboarding.md"],
    ))
    .unwrap();
    assert!(stdout(&output).contains(CHILD_FILE), "{}", stdout(&output));
}

#[tokio::test]
async fn paths_outside_the_workspace_and_ids_that_climb_are_refused() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );

    let escape = outside.path().join("Escaped.md");
    for path in ["../Escaped.md", escape.to_str().unwrap()] {
        let output = run(confed(dir.path(), &["new", path, "--json"])).unwrap();
        assert_eq!(exit_code(&output), 2, "{path}: {}", stderr(&output));
    }
    assert!(!escape.exists());
    assert!(!dir.path().parent().unwrap().join("Escaped.md").exists());

    let output = run(confed(
        dir.path(),
        &["mv", CHILD_FILE, "../Escaped.md", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 2, "{}", stderr(&output));
    assert!(dir.path().join(CHILD_FILE).exists());

    let output = run(confed_authed(
        dir.path(),
        &["comment", "edit", "1/../../admin", "-m", "x"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 2, "{}", stderr(&output));
    assert!(
        stderr(&output).contains("is not a comment id"),
        "{}",
        stderr(&output)
    );
    assert_eq!(mutations(&server).await, [""; 0]);
}
