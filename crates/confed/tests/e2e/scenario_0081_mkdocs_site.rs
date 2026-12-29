use crate::docs_space::{init, start_dc_server, ROOT_FILE};
use crate::invocation::{confed, confed_authed, envelope, exit_code, read, run, stderr, stdout};

#[tokio::test]
async fn mkdocs_scaffolds_a_site_over_the_workspace() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"])).unwrap()),
        0
    );

    let output = run(confed(dir.path(), &["mkdocs", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "mkdocs").unwrap();

    for name in ["mkdocs.yml", "pyproject.toml", "Makefile"] {
        assert!(dir.path().join(name).exists(), "{name} was not generated");
    }
    assert!(value["result"]["pages_in_nav"].as_u64().unwrap() >= 1);

    let link = dir.path().join("docs").join(ROOT_FILE);
    assert!(
        link.symlink_metadata().unwrap().file_type().is_symlink(),
        "docs/ holds symlinks"
    );
    assert_eq!(
        std::fs::read_to_string(&link).unwrap(),
        read(dir.path(), ROOT_FILE).unwrap(),
        "the link resolves to the real page"
    );

    let config = read(dir.path(), "mkdocs.yml").unwrap();
    assert!(config.contains("docs_dir: docs"));
    assert!(config.contains("nav:"));
    assert!(read(dir.path(), "Makefile")
        .unwrap()
        .contains("$(UV) run mkdocs serve"));
    assert!(read(dir.path(), "pyproject.toml")
        .unwrap()
        .contains("mkdocs-material"));

    let gitignore = read(dir.path(), ".gitignore").unwrap();
    for entry in ["site/", ".venv/", "docs/"] {
        assert!(gitignore.contains(entry), "{entry} is not ignored");
    }
}

#[tokio::test]
async fn mkdocs_refuses_to_replace_a_docs_folder_it_did_not_make() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"])).unwrap()),
        0
    );
    std::fs::create_dir_all(dir.path().join("docs/.Style guide")).unwrap();
    std::fs::write(dir.path().join("docs/Style guide.md"), "# Unpushed edit\n").unwrap();
    std::fs::write(dir.path().join("docs/.Style guide/notes.txt"), "kept\n").unwrap();

    for args in [&["mkdocs", "--json"][..], &["mkdocs", "--force", "--json"]] {
        let output = run(confed(dir.path(), args)).unwrap();
        assert_ne!(exit_code(&output), 0, "{}", stdout(&output));
        assert!(stdout(&output).contains("docs/"), "{}", stdout(&output));
    }
    assert_eq!(
        read(dir.path(), "docs/Style guide.md").unwrap(),
        "# Unpushed edit\n"
    );
    assert_eq!(
        read(dir.path(), "docs/.Style guide/notes.txt").unwrap(),
        "kept\n"
    );

    std::fs::remove_dir_all(dir.path().join("docs")).unwrap();
    assert_eq!(
        exit_code(&run(confed(dir.path(), &["mkdocs", "--json"])).unwrap()),
        0
    );
    assert_eq!(
        exit_code(&run(confed(dir.path(), &["mkdocs", "--force", "--json"])).unwrap()),
        0
    );
}

#[tokio::test]
async fn mkdocs_leaves_edited_config_alone_without_force() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"])).unwrap()),
        0
    );
    assert_eq!(
        exit_code(&run(confed(dir.path(), &["mkdocs", "--json"])).unwrap()),
        0
    );

    std::fs::write(dir.path().join("mkdocs.yml"), "site_name: Mine\n").unwrap();

    let output = run(confed(dir.path(), &["mkdocs", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0);
    let value = envelope(&output, "mkdocs").unwrap();
    assert!(
        value["result"]["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "mkdocs.yml"),
        "an existing config is reported as skipped: {value}"
    );
    assert_eq!(
        read(dir.path(), "mkdocs.yml").unwrap(),
        "site_name: Mine\n",
        "the edit survives"
    );

    let forced = run(confed(dir.path(), &["mkdocs", "--force", "--json"])).unwrap();
    assert_eq!(exit_code(&forced), 0);
    assert!(
        read(dir.path(), "mkdocs.yml")
            .unwrap()
            .contains("docs_dir: docs"),
        "--force regenerates"
    );
}
