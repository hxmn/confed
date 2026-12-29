use crate::docs_space::{init, mount_whoami, start_dc_server, ROOT_FILE, SPACE};
use crate::invocation::{confed, confed_authed, envelope, exit_code, read, run, stderr, stdout};
use serde_json::{json, Value};
use wiremock::MockServer;

#[tokio::test]
async fn init_creates_the_workspace_and_reports_it_in_the_envelope() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();

    let output = init(dir.path(), &server).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));

    let value = envelope(&output, "init").unwrap();
    assert_eq!(value["confed"]["schema"], json!(2));
    assert_eq!(value["confed"]["ok"], json!(true));
    assert_eq!(value["errors"], json!([]));
    assert!(value["warnings"].is_array());

    let result = &value["result"];
    assert_eq!(result["flavor"], json!("datacenter"));
    assert_eq!(result["space"]["key"], json!(SPACE));
    assert_eq!(result["space"]["name"], json!("Documentation"));
    assert_eq!(result["user"]["display_name"], json!("Test User"));
    assert_eq!(result["credential_store"], json!("sqlite"));

    for name in [
        ".state.db",
        ".session.db",
        ".gitignore",
        "CLAUDE.md",
        "AGENTS.md",
    ] {
        assert!(
            dir.path().join(name).exists(),
            "`confed init` did not create {name}"
        );
    }

    let claude = read(dir.path(), "CLAUDE.md").unwrap();
    assert!(
        claude.contains(SPACE),
        "the agent contract does not name the space"
    );
    assert_eq!(
        claude,
        read(dir.path(), "AGENTS.md").unwrap(),
        "both agent files must be identical"
    );
    assert!(
        claude.starts_with(&format!(
            "<!-- confed:agent-docs version={} -->",
            env!("CARGO_PKG_VERSION")
        )),
        "the agent contract is not stamped with the confed that wrote it:\n{}",
        claude.lines().next().unwrap_or_default()
    );
    assert!(
        claude.contains("confed version --changelog --since"),
        "the agent contract does not say how to read what changed after an upgrade"
    );

    let gitignore = read(dir.path(), ".gitignore").unwrap();
    for entry in [".state.db", ".session.db", ".confed.lock"] {
        assert!(gitignore.contains(entry), ".gitignore is missing {entry}");
    }

    assert!(
        !stdout(&output).contains("pat-token"),
        "the token leaked into stdout"
    );
    assert!(
        !stderr(&output).contains("pat-token"),
        "the token leaked into stderr"
    );
}

#[tokio::test]
async fn init_over_plain_http_warns_unless_the_server_is_this_machine() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    let output = init(dir.path(), &server).unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "init").unwrap();
    assert!(
        !value["warnings"].to_string().contains("plain http"),
        "{value}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_session_database_is_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;

    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    let mode = std::fs::metadata(dir.path().join(".session.db"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "found mode {:o}", mode & 0o777);
}

#[tokio::test]
async fn the_stored_token_is_never_sent_to_another_server() {
    let server = start_dc_server().await;
    let other = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    let mut cmd = confed(dir.path(), &["pull", "--json"]);
    cmd.env("CONFED_BASE_URL", other.uri());
    let output = run(cmd).unwrap();
    assert_eq!(exit_code(&output), 2, "stderr: {}", stderr(&output));
    assert!(
        stdout(&output).contains("not the server this workspace"),
        "{}",
        stdout(&output)
    );
    let seen = other.received_requests().await.unwrap_or_default();
    assert!(seen.is_empty(), "the other server was contacted: {seen:?}");

    let mut cmd = confed_authed(dir.path(), &["whoami", "--json"]);
    cmd.env("CONFED_BASE_URL", other.uri());
    assert_eq!(exit_code(&run(cmd).unwrap()), 0);
}

#[tokio::test]
async fn a_missing_value_fails_fast_with_exit_2_instead_of_prompting() {
    let dir = tempfile::tempdir().unwrap();

    let output = run(confed(dir.path(), &["--json", "whoami"])).unwrap();
    assert_eq!(exit_code(&output), 2, "stderr: {}", stderr(&output));

    let value = envelope(&output, "whoami").unwrap();
    let error = &value["errors"][0];
    assert_eq!(error["code"], json!("USAGE"));
    assert!(
        error["message"].as_str().unwrap().contains("API token"),
        "{error}"
    );
    let hint = error["hint"].as_str().unwrap();
    assert!(hint.contains("--token"), "the hint names the flag: {hint}");
    assert!(
        hint.contains("CONFED_TOKEN"),
        "the hint names the env var: {hint}"
    );

    let output = run(confed(dir.path(), &["--non-interactive", "whoami"])).unwrap();
    assert_eq!(exit_code(&output), 2);
    assert!(
        stderr(&output).contains("CONFED_TOKEN"),
        "{}",
        stderr(&output)
    );

    let output = run(confed(dir.path(), &["init", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 2, "stderr: {}", stderr(&output));
    let value = envelope(&output, "init").unwrap();
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("CONFED_BASE_URL"),
        "{}",
        value["errors"][0]
    );
}

#[tokio::test]
async fn a_rejected_token_exits_3_and_leaves_no_workspace_behind() {
    let server = MockServer::start().await;
    mount_whoami(&server, 401, json!({ "message": "PAT rejected" })).await;

    let dir = tempfile::tempdir().unwrap();
    let output = init(dir.path(), &server).unwrap();
    assert_eq!(exit_code(&output), 3, "stderr: {}", stderr(&output));

    let value = envelope(&output, "init").unwrap();
    assert_eq!(value["confed"]["ok"], json!(false));
    let error = &value["errors"][0];
    assert_eq!(error["code"], json!("AUTH"));
    assert!(
        error["hint"].as_str().unwrap().contains("CONFED_TOKEN"),
        "{error}"
    );

    assert!(
        !dir.path().join(".state.db").exists(),
        "a failed init must not leave a half-built workspace"
    );
}

#[tokio::test]
async fn commands_outside_a_workspace_exit_7_and_say_how_to_fix_it() {
    let dir = tempfile::tempdir().unwrap();

    let output = run(confed(dir.path(), &["status", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 7, "stderr: {}", stderr(&output));

    let value = envelope(&output, "status").unwrap();
    assert_eq!(value["confed"]["ok"], json!(false));
    assert_eq!(value["result"], Value::Null);
    let error = &value["errors"][0];
    assert_eq!(error["code"], json!("STATE"));
    assert!(
        error["message"].as_str().unwrap().contains(".state.db"),
        "{error}"
    );
    assert!(
        error["hint"].as_str().unwrap().contains("confed init"),
        "{error}"
    );

    let output = run(confed(dir.path(), &["status"])).unwrap();
    assert_eq!(exit_code(&output), 7);
    assert!(stdout(&output).is_empty(), "errors belong on stderr");
    assert!(stderr(&output).contains("error:"), "{}", stderr(&output));
    assert!(stderr(&output).contains("hint:"), "{}", stderr(&output));
}

#[tokio::test]
async fn a_workspace_that_cannot_be_opened_says_why() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    std::fs::write(dir.path().join(".state.db"), "this is not a database").unwrap();

    let output = run(confed(dir.path(), &["status", "--json"])).unwrap();
    let value = envelope(&output, "status").unwrap();
    let message = value["errors"][0]["message"].as_str().unwrap();
    assert!(message.contains("could not be opened"), "{message}");
    assert!(!message.contains("not a confed workspace"), "{message}");
    assert_ne!(exit_code(&output), 0);
}

#[tokio::test]
async fn whoami_reports_the_server_capabilities() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    let output = run(confed_authed(dir.path(), &["whoami", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));

    let value = envelope(&output, "whoami").unwrap();
    assert_eq!(value["result"]["flavor"], json!("datacenter"));
    assert_eq!(value["result"]["user"]["display_name"], json!("Test User"));
    assert_eq!(
        value["result"]["capabilities"]["inline_comment_create"],
        json!(true),
        "Data Center creates inline comments through its plugin API"
    );
}

#[tokio::test]
async fn the_credential_store_can_be_switched_from_the_command_line() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    let output = run(confed(dir.path(), &["config", "--no-keychain", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "config").unwrap();
    assert_eq!(value["result"]["credential_store"], json!("sqlite"));

    let again = run(confed(dir.path(), &["config", "--no-keychain", "--json"])).unwrap();
    assert_eq!(exit_code(&again), 0);
    assert_eq!(
        envelope(&again, "config").unwrap()["result"]["changed"],
        json!(false)
    );

    let pull = run(confed(dir.path(), &["pull", "--json"])).unwrap();
    assert_eq!(exit_code(&pull), 0, "stderr: {}", stderr(&pull));
    assert!(read(dir.path(), ROOT_FILE)
        .unwrap()
        .contains("Team Handbook"));

    for output in [&output, &again, &pull] {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            stderr(output)
        );
        assert!(!text.contains("pat-token"), "the token leaked into output");
    }
}

#[tokio::test]
async fn switching_the_credential_store_outside_a_workspace_explains_itself() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(confed(dir.path(), &["config", "--no-keychain", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 7);
    let value = envelope(&output, "config").unwrap();
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap_or_default()
            .contains("confed init"),
        "got {value}"
    );
}
