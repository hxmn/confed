use crate::docs_space::{init, mount_whoami, start_dc_server, CHILD_PAGE, ROOT_FILE, SPACE};
use crate::failure::{Failure, Result};
use crate::invocation::{confed, confed_authed, envelope, exit_code, read, run, stderr, stdout};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Output;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

async fn mount_space(server: &MockServer, key: &str, name: &str) {
    Mock::given(method("GET"))
        .and(path("/rest/api/space"))
        .and(query_param("spaceKey", key))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "id": 600, "key": key, "name": name, "type": "global" }],
            "size": 1, "start": 0, "limit": 1, "_links": {}
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/content"))
        .and(query_param("spaceKey", key))
        .and(query_param("type", "page"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [], "start": 0, "limit": 100, "size": 0, "_links": {}
        })))
        .mount(server)
        .await;
}

async fn mount_space_list(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/rest/api/space"))
        .respond_with(|req: &Request| {
            let start = req
                .url
                .query_pairs()
                .find(|(k, _)| k == "start")
                .and_then(|(_, v)| v.parse::<usize>().ok())
                .unwrap_or(0);
            let results: Vec<Value> = if start == 0 {
                (0..100)
                    .map(|i| json!({ "id": 700 + i, "key": format!("~user{i}"), "name": format!("User {i}"), "type": "personal" }))
                    .collect()
            } else {
                [("DOCS", "Documentation"), ("ENG", "Engineering"), ("OPS", "Operations")]
                    .iter()
                    .map(|(key, name)| json!({ "id": 500, "key": key, "name": name, "type": "global" }))
                    .collect()
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "results": results, "start": start, "limit": 100, "size": 0, "_links": {}
            }))
        })
        .with_priority(10)
        .mount(server)
        .await;
}

fn spaces_by_key(value: &Value) -> Result<BTreeMap<String, Value>> {
    let spaces = value["result"]["spaces"]
        .as_array()
        .ok_or_else(|| Failure::new(format!("result.spaces is not an array: {value}")))?;
    spaces
        .iter()
        .map(|space| match space["key"].as_str() {
            Some(key) => Ok((key.to_string(), space.clone())),
            None => Err(Failure::new(format!("a space without a key: {space}"))),
        })
        .collect()
}

fn check_no_token(outputs: &[&Output]) -> Result {
    for output in outputs {
        let text = format!("{}{}", stdout(output), stderr(output));
        if text.contains("pat-token") {
            return Err(Failure::new(format!(
                "the token leaked into output:\n{text}"
            )));
        }
    }
    Ok(())
}

fn walk(dir: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            out.extend(walk(&path)?);
        } else {
            out.push(path.to_string_lossy().to_string());
        }
    }
    Ok(out)
}

#[tokio::test]
async fn clone_root_syncs_only_the_subtree() {
    let server = start_dc_server().await;
    let parent = tempfile::tempdir().unwrap();
    let first = parent.path().join("first");
    std::fs::create_dir(&first).unwrap();
    assert_eq!(exit_code(&init(&first, &server).unwrap()), 0);

    let output = run(confed(
        parent.path(),
        &[
            "clone", SPACE, "part", "--from", "first", "--root", CHILD_PAGE, "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "clone").unwrap();
    assert_eq!(
        value["result"]["scope"]["root"],
        json!(CHILD_PAGE),
        "{value}"
    );
    let part = parent.path().join("part");
    let files = |dir: &Path| -> Vec<String> {
        walk(dir)
            .unwrap()
            .into_iter()
            .filter(|p| {
                Path::new(p).extension().is_some_and(|e| e == "md")
                    && !p.ends_with("CLAUDE.md")
                    && !p.ends_with("AGENTS.md")
            })
            .collect()
    };
    let pulled = files(&part);
    assert_eq!(pulled.len(), 1, "only the subtree: {pulled:?}");
    assert!(pulled[0].ends_with("Onboarding.md"), "{pulled:?}");

    assert_eq!(
        exit_code(&run(confed(&part, &["pull", "--json"])).unwrap()),
        0
    );
    assert_eq!(files(&part).len(), 1, "a later pull keeps to it");
    let config = envelope(
        &run(confed(&part, &["config", "--get", "scope_root", "--json"])).unwrap(),
        "config",
    )
    .unwrap();
    assert_eq!(config["result"]["value"], json!(CHILD_PAGE), "{config}");

    assert_eq!(
        exit_code(&run(confed(&part, &["config", "--set", "rate", "2", "--json"])).unwrap()),
        0
    );
    let config = envelope(
        &run(confed(&part, &["config", "--get", "rate", "--json"])).unwrap(),
        "config",
    )
    .unwrap();
    assert_eq!(config["result"]["value"], json!("2"), "{config}");
}

#[tokio::test]
async fn clone_from_reuses_the_credential_of_another_workspace() {
    let server = start_dc_server().await;
    let parent = tempfile::tempdir().unwrap();
    let first = parent.path().join("first");
    std::fs::create_dir(&first).unwrap();
    assert_eq!(exit_code(&init(&first, &server).unwrap()), 0);

    let output = run(confed(
        parent.path(),
        &["clone", SPACE, "second", "--from", "first", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "clone").unwrap();
    let result = &value["result"]["init"];
    assert_eq!(result["base_url"], json!(server.uri()));
    assert_eq!(result["flavor"], json!("datacenter"));
    assert_eq!(
        result["credential_store"],
        json!("sqlite"),
        "kept the way the source keeps it"
    );
    let second = parent.path().join("second");
    assert!(read(&second, ROOT_FILE).unwrap().contains("Team Handbook"));

    let pull = run(confed(&second, &["pull", "--json"])).unwrap();
    assert_eq!(exit_code(&pull), 0, "stderr: {}", stderr(&pull));

    let third = run(confed(
        parent.path(),
        &[
            "clone",
            SPACE,
            "third",
            "--base-url",
            &server.uri(),
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&third), 2, "stderr: {}", stderr(&third));
    assert!(!parent.path().join("third").exists());

    check_no_token(&[&output, &pull, &third]).unwrap();
}

#[tokio::test]
async fn clone_from_refuses_another_instance_or_flavor() {
    let server = start_dc_server().await;
    let parent = tempfile::tempdir().unwrap();
    let first = parent.path().join("first");
    std::fs::create_dir(&first).unwrap();
    assert_eq!(exit_code(&init(&first, &server).unwrap()), 0);

    for extra in [
        ["--base-url", "https://wiki.example.test"],
        ["--flavor", "cloud"],
    ] {
        let mut args = vec!["clone", SPACE, "second", "--from", "first", "--json"];
        args.extend(extra);
        let output = run(confed(parent.path(), &args)).unwrap();
        assert_eq!(exit_code(&output), 2, "{extra:?}: {}", stderr(&output));
        let value = envelope(&output, "clone").unwrap();
        assert_eq!(value["errors"][0]["code"], json!("USAGE"));
        assert!(
            !parent.path().join("second").exists(),
            "{extra:?} created a folder"
        );
        check_no_token(&[&output]).unwrap();
    }

    let output = run(confed(
        parent.path(),
        &[
            "clone",
            "https://wiki.example.test/display/DOCS",
            "--from",
            "first",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 2, "stderr: {}", stderr(&output));
    assert!(
        stdout(&output).contains("belongs to"),
        "{}",
        stdout(&output)
    );

    let output = run(confed(
        parent.path(),
        &[
            "clone",
            SPACE,
            "second",
            "--from",
            "first",
            "--base-url",
            &format!("{}/", server.uri()),
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
}

#[tokio::test]
async fn a_revoked_source_token_exits_3_before_any_folder_is_created() {
    let server = start_dc_server().await;
    let parent = tempfile::tempdir().unwrap();
    let first = parent.path().join("first");
    std::fs::create_dir(&first).unwrap();
    assert_eq!(exit_code(&init(&first, &server).unwrap()), 0);

    server.reset().await;
    mount_whoami(&server, 401, json!({ "message": "PAT rejected" })).await;

    for args in [
        vec!["clone", SPACE, "second", "--from", "first", "--json"],
        vec!["clone", "--all", "spaces", "--from", "first", "--json"],
    ] {
        let output = run(confed(parent.path(), &args)).unwrap();
        assert_eq!(exit_code(&output), 3, "{args:?}: {}", stderr(&output));
        assert_eq!(
            envelope(&output, "clone").unwrap()["errors"][0]["code"],
            json!("AUTH")
        );
        check_no_token(&[&output]).unwrap();
    }
    assert!(!parent.path().join("second").exists());
    assert!(!parent.path().join("spaces").exists());
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn clone_all_clones_every_space_and_reports_each() {
    let server = start_dc_server().await;
    mount_space(&server, "ENG", "Engineering").await;
    mount_space(&server, "OPS", "Operations").await;
    mount_space_list(&server).await;

    let root = tempfile::tempdir().unwrap();
    let docs = root.path().join(SPACE);
    std::fs::create_dir(&docs).unwrap();
    assert_eq!(exit_code(&init(&docs, &server).unwrap()), 0);
    assert_eq!(exit_code(&run(confed(&docs, &["pull"])).unwrap()), 0);
    std::fs::create_dir(root.path().join("OPS")).unwrap();
    std::fs::write(root.path().join("OPS/notes.txt"), "mine").unwrap();

    let output = run(confed(
        root.path(),
        &["clone", "--all", "--from", SPACE, "--json"],
    ))
    .unwrap();
    assert_eq!(
        exit_code(&output),
        8,
        "a failed space makes the run partial: {}",
        stderr(&output)
    );
    let value = envelope(&output, "clone").unwrap();
    let spaces = spaces_by_key(&value).unwrap();
    assert_eq!(
        spaces.keys().collect::<Vec<_>>(),
        ["DOCS", "ENG", "OPS"],
        "global spaces only"
    );
    assert_eq!(spaces["DOCS"]["status"], json!("skipped"));
    assert_eq!(spaces["DOCS"]["pages"], json!(2));
    assert_eq!(spaces["ENG"]["status"], json!("cloned"));
    assert_eq!(spaces["ENG"]["pages"], json!(0));
    assert_eq!(spaces["OPS"]["status"], json!("failed"));
    assert!(
        spaces["OPS"]["error"]
            .as_str()
            .unwrap()
            .contains("not empty"),
        "{}",
        spaces["OPS"]
    );
    assert_eq!(
        read(root.path(), "OPS/notes.txt").unwrap(),
        "mine",
        "the folder in the way is untouched"
    );
    for name in [".state.db", ".session.db", "AGENTS.md"] {
        assert!(
            root.path().join("ENG").join(name).exists(),
            "ENG has no {name}"
        );
    }

    let again = run(confed(
        root.path(),
        &[
            "clone",
            "--all",
            "--from",
            SPACE,
            "--pull",
            "--exclude",
            "ops",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&again), 0, "stderr: {}", stderr(&again));
    let spaces = spaces_by_key(&envelope(&again, "clone").unwrap()).unwrap();
    assert_eq!(spaces.keys().collect::<Vec<_>>(), ["DOCS", "ENG"]);
    assert!(
        spaces.values().all(|s| s["status"] == json!("pulled")),
        "{spaces:?}"
    );

    let named = run(confed(
        root.path(),
        &[
            "clone",
            "--all",
            "--from",
            SPACE,
            "--include",
            "ENG",
            "--include",
            "NOPE",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&named), 8, "stderr: {}", stderr(&named));
    let spaces = spaces_by_key(&envelope(&named, "clone").unwrap()).unwrap();
    assert_eq!(spaces["ENG"]["status"], json!("skipped"));
    assert_eq!(spaces["NOPE"]["status"], json!("failed"));
    assert_eq!(spaces["NOPE"]["code"], json!("NOT_FOUND"));

    let human = run(confed(
        root.path(),
        &["clone", "--all", "--from", SPACE, "--exclude", "OPS"],
    ))
    .unwrap();
    assert_eq!(exit_code(&human), 0, "stderr: {}", stderr(&human));
    let text = stdout(&human);
    assert!(text.contains("2 spaces in"), "{text}");
    assert!(text.contains("--pull updates it"), "{text}");

    check_no_token(&[&output, &again, &named, &human]).unwrap();
}

#[tokio::test]
async fn clone_takes_the_base_url_from_a_space_url() {
    let server = start_dc_server().await;
    let parent = tempfile::tempdir().unwrap();
    let url = format!("{}/display/{SPACE}/Team+Handbook", server.uri());
    let output = run(confed_authed(
        parent.path(),
        &[
            "clone",
            &url,
            "--flavor",
            "dc",
            "--credential-store",
            "sqlite",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stdout(&output));
    assert_eq!(
        envelope(&output, "clone").unwrap()["result"]["init"]["base_url"],
        json!(server.uri())
    );
    assert!(read(&parent.path().join(SPACE), ROOT_FILE)
        .unwrap()
        .contains("Team Handbook"));
}
