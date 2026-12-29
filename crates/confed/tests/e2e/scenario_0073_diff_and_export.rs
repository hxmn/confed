use crate::docs_space::{init, start_dc_server, CHILD_FILE, ROOT_FILE};
use crate::invocation::{confed, confed_authed, envelope, exit_code, read, run, stderr, stdout};
use serde_json::json;

#[tokio::test]
async fn an_edited_page_shows_as_modified_and_diff_signals_it_with_exit_code_10() {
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

    let output = run(confed_authed(dir.path(), &["status", "--json"])).unwrap();
    let value = envelope(&output, "status").unwrap();
    assert_eq!(value["result"]["clean"], json!(false));
    let edited = value["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == json!(ROOT_FILE))
        .expect("the edited page is listed");
    assert_eq!(edited["state"], json!("modified"));
    assert_eq!(edited["base_version"], json!(3));
    assert_eq!(edited["remote_version"], json!(3));

    let output = run(confed(dir.path(), &["diff", "--exit-code"])).unwrap();
    assert_eq!(
        exit_code(&output),
        10,
        "differences must exit 10: {}",
        stderr(&output)
    );
    assert!(
        stdout(&output).contains("An extra paragraph"),
        "{}",
        stdout(&output)
    );

    let output = run(confed(dir.path(), &["diff", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0);
    let value = envelope(&output, "diff").unwrap();
    let pages = value["result"]["pages"].as_array().unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0]["path"], json!(ROOT_FILE));
    assert!(pages[0]["additions"].as_u64().unwrap() > 0);

    let output = run(confed(dir.path(), &["diff", "--exit-code", CHILD_FILE])).unwrap();
    assert_eq!(
        exit_code(&output),
        0,
        "an unmodified page has no differences"
    );
}

#[tokio::test]
async fn diff_counts_new_and_deleted_pages_as_status_does() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    std::fs::write(
        dir.path().join("Brand new.md"),
        "---\ntitle: Brand new\n---\n\nNew text.\n",
    )
    .unwrap();
    std::fs::remove_file(dir.path().join(CHILD_FILE)).unwrap();

    let output = run(confed(dir.path(), &["diff", "--exit-code"])).unwrap();
    assert_eq!(exit_code(&output), 10, "{}", stdout(&output));
    let names = stdout(&run(confed(dir.path(), &["diff", "--name-only"])).unwrap());
    assert!(
        names.contains("Brand new.md") && names.contains(CHILD_FILE),
        "{names}"
    );

    let value = envelope(
        &run(confed(dir.path(), &["diff", "--json"])).unwrap(),
        "diff",
    )
    .unwrap();
    let changes: Vec<(&str, &str)> = value["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["path"].as_str().unwrap(), p["change"].as_str().unwrap()))
        .collect();
    assert!(changes.contains(&("Brand new.md", "added")), "{changes:?}");
    assert!(changes.contains(&(CHILD_FILE, "deleted")), "{changes:?}");
}

#[tokio::test]
async fn confluence_markup_is_saved_and_can_be_diffed() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"])).unwrap()),
        0
    );

    let markup = read(dir.path(), ".Team Handbook/storage.xml").unwrap();
    assert!(
        markup.contains('<'),
        "expected Confluence markup, got: {markup:?}"
    );

    let mut content = read(dir.path(), ROOT_FILE).unwrap();
    content.push_str("\nA sentence added locally.\n");
    std::fs::write(dir.path().join(ROOT_FILE), content).unwrap();

    let markdown = run(confed(dir.path(), &["diff"])).unwrap();
    assert_eq!(exit_code(&markdown), 0, "stderr: {}", stderr(&markdown));
    let markdown = String::from_utf8_lossy(&markdown.stdout).to_string();
    assert!(markdown.contains("A sentence added locally"));
    assert!(
        !markdown.contains("<p>"),
        "the default diff is Markdown: {markdown}"
    );

    for flag in ["--conf-format", "--storage"] {
        let output = run(confed(dir.path(), &["diff", flag])).unwrap();
        assert_eq!(exit_code(&output), 0, "{flag}: {}", stderr(&output));
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        assert!(
            text.contains("<p>A sentence added locally.</p>"),
            "{flag} should diff Confluence markup, got: {text}"
        );
    }
}

#[tokio::test]
async fn a_storage_diff_shows_the_blocks_that_change() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let path = dir.path().join(ROOT_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}\nA new paragraph.\n")).unwrap();

    let output = run(confed(dir.path(), &["diff", "--conf-format", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "diff").unwrap();
    let page = &value["result"]["pages"][0];
    assert_eq!(page["deletions"], json!(0), "{page}");
    assert_eq!(page["additions"], json!(1), "{page}");
}

#[tokio::test]
async fn exporting_a_path_that_names_no_page_is_not_found() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let output = run(confed(dir.path(), &["export", "nope.md", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 6, "{}", stderr(&output));
}

#[tokio::test]
async fn an_html_export_takes_the_pages_files_along() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let sidecar = dir.path().join(".Team Handbook");
    std::fs::create_dir_all(&sidecar).unwrap();
    std::fs::write(sidecar.join("report #1.png"), b"png").unwrap();

    let output = run(confed(
        dir.path(),
        &["export", "--format", "html", "--out", "site", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let site = dir.path().join("site");
    assert!(site.join("Team Handbook.html").exists());
    assert!(site.join(".Team Handbook/report #1.png").exists());
    assert!(!site.join(".Team Handbook/comments.md").exists());
}
