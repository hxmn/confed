use crate::binary::confed_command;
use crate::docs_space::{init, start_dc_server, CHILD_FILE, ROOT_FILE, ROOT_PAGE};
use crate::invocation::{confed, confed_authed, envelope, exit_code, run, stderr, stdout};
use crate::schema;
use serde_json::{json, Value};

#[tokio::test]
async fn help_and_a_bare_invocation_behave_like_a_normal_cli() {
    let dir = tempfile::tempdir().unwrap();

    let output = run(confed(dir.path(), &["--help"])).unwrap();
    assert_eq!(exit_code(&output), 0);
    let help = stdout(&output);
    for command in [
        "init", "clone", "pull", "push", "status", "diff", "resolve", "doctor",
    ] {
        assert!(
            help.contains(command),
            "`--help` does not mention `{command}`"
        );
    }

    let output = run(confed_command()).unwrap();
    assert_eq!(exit_code(&output), 2, "a bare invocation is a usage error");
    assert!(stderr(&output).contains("Usage"), "{}", stderr(&output));

    let output = run(confed(dir.path(), &["--version"])).unwrap();
    assert_eq!(exit_code(&output), 0);
    assert!(
        stdout(&output).starts_with("confed "),
        "{}",
        stdout(&output)
    );
}

#[tokio::test]
async fn usage_errors_come_back_in_the_envelope_under_json() {
    let dir = tempfile::tempdir().unwrap();
    for (args, command) in [
        (vec!["--json", "nosuch"], "confed"),
        (vec!["pull", "--json", "--no-such-flag"], "pull"),
    ] {
        let output = run(confed(dir.path(), &args)).unwrap();
        assert_eq!(exit_code(&output), 2, "{args:?}: {}", stderr(&output));
        let value = envelope(&output, command).unwrap();
        assert_eq!(value["errors"][0]["code"], json!("USAGE"), "{value}");
    }
    let mut cmd = confed(dir.path(), &["nosuch"]);
    cmd.env("CONFED_JSON", "1");
    let output = run(cmd).unwrap();
    envelope(&output, "confed").unwrap();

    let output = run(confed(dir.path(), &["nosuch"])).unwrap();
    assert_eq!(exit_code(&output), 2);
    assert!(stdout(&output).is_empty() && stderr(&output).contains("nosuch"));
}

#[tokio::test]
async fn the_command_tree_is_printed_for_a_program_with_no_workspace_and_no_network() {
    let dir = tempfile::tempdir().unwrap();

    let output = run(confed(dir.path(), &["commands", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "commands").unwrap();
    let names: Vec<&str> = value["result"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    for name in ["pull", "push", "admin", "instance", "commands"] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }

    let output = run(confed(
        dir.path(),
        &[
            "commands",
            "admin",
            "perms",
            "copy",
            "--select",
            "commands.0.flags.*.long",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let flags: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(
        flags,
        json!(["--from", "--to", "--subject", "--as", "--dry-run"])
    );

    let output = run(confed(
        dir.path(),
        &["commands", "admin", "nosuch", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 2);
    let value = envelope(&output, "commands").unwrap();
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("perms"),
        "{value}"
    );
}

#[tokio::test]
async fn every_command_publishes_a_result_schema() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(confed(dir.path(), &["commands", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "commands").unwrap();
    let names: Vec<&str> = value["result"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(
        names.len() > 20,
        "the command tree lists every command: {names:?}"
    );

    let missing: Vec<&&str> = names
        .iter()
        .filter(|name| schema::load(name).unwrap().is_none())
        .collect();
    assert!(
        missing.is_empty(),
        "no docs/reference/json/<command>.schema.json for {missing:?}: write one describing \
         the command's `--json` result"
    );
}

#[tokio::test]
async fn local_commands_results_match_their_schemas() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );

    let ok = |args: &[&str], command: &str| -> Value {
        let output = run(confed_authed(dir.path(), args)).unwrap();
        assert_eq!(exit_code(&output), 0, "{args:?}: {}", stderr(&output));
        envelope(&output, command).unwrap()
    };

    let created = ok(&["new", "Team Handbook/Checklist", "--json"], "new");
    assert_eq!(
        created["result"]["would_create_under"]["parent_id"],
        json!(ROOT_PAGE)
    );
    ok(&["new", "Top Level", "--json"], "new");
    let opened = ok(&["open", CHILD_FILE, "--json"], "open");
    assert_eq!(opened["result"]["opened"], json!(false));
    ok(&["open", "--json"], "open");
    let exported = ok(&["export", "--json"], "export");
    assert!(
        !exported["result"]["exported"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{exported}"
    );
    ok(
        &["export", "--format", "storage", ROOT_FILE, "--json"],
        "export",
    );
    ok(&["completion", "bash", "--json"], "completion");
    ok(&["config", "--json"], "config");
    ok(&["config", "--get", "space", "--json"], "config");
    ok(&["attach", CHILD_FILE, "--list", "--json"], "attach");
    ok(&["comment", "list", CHILD_FILE, "--json"], "comment");
    let planned = ok(&["rm", CHILD_FILE, "--dry-run", "--json"], "rm");
    assert_eq!(planned["result"]["dry_run"], json!(true));
    ok(&["rm", CHILD_FILE, "--json"], "rm");
    assert!(!dir.path().join(CHILD_FILE).exists());
}

#[tokio::test]
async fn config_refuses_values_that_cannot_work() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    for (key, value) in [
        ("flavor", "bogus"),
        ("concurrency", "lots"),
        ("concurrency", "0"),
        ("base_url", "not a url"),
        ("base_url", "https://staging.example.test"),
    ] {
        let output = run(confed(
            dir.path(),
            &["config", "--set", key, value, "--json"],
        ))
        .unwrap();
        assert_eq!(exit_code(&output), 2, "{key}={value}: {}", stdout(&output));
    }
    for (key, value) in [("flavor", "dc"), ("concurrency", "4")] {
        let output = run(confed(
            dir.path(),
            &["config", "--set", key, value, "--json"],
        ))
        .unwrap();
        assert_eq!(exit_code(&output), 0, "{key}={value}: {}", stdout(&output));
    }
    let output = run(confed(
        dir.path(),
        &[
            "config",
            "--set",
            "base_url",
            "https://staging.example.test",
            "--force",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stdout(&output));
}

#[tokio::test]
async fn an_unset_setting_reads_the_same_in_get_and_list() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    let got = envelope(
        &run(confed(
            dir.path(),
            &["config", "--get", "scope_root", "--json"],
        ))
        .unwrap(),
        "config",
    )
    .unwrap();
    assert_eq!(got["confed"]["schema"], json!(2));
    assert_eq!(got["result"]["value"], json!(null), "{got}");
    assert_eq!(got["result"]["source"], json!("unset"), "{got}");
    let listed = envelope(
        &run(confed(dir.path(), &["config", "--json"])).unwrap(),
        "config",
    )
    .unwrap();
    let entry = listed["result"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == json!("scope_root"))
        .unwrap()
        .clone();
    assert_eq!(entry["value"], json!(null), "{entry}");
    assert_eq!(entry["source"], json!("unset"), "{entry}");
}

#[tokio::test]
async fn boolean_environment_variables_take_1_and_0() {
    let dir = tempfile::tempdir().unwrap();

    for on in ["1", "true", "yes", "on"] {
        let mut cmd = confed(dir.path(), &["status"]);
        cmd.env("CONFED_JSON", on)
            .env("CONFED_SILENT", on)
            .env("CONFED_NON_INTERACTIVE", on);
        let output = run(cmd).unwrap();
        assert_eq!(
            exit_code(&output),
            7,
            "CONFED_JSON={on}: {}",
            stderr(&output)
        );
        envelope(&output, "status").unwrap();
    }

    for off in ["0", "false", "no", "off"] {
        let mut cmd = confed(dir.path(), &["status"]);
        cmd.env("CONFED_JSON", off);
        let output = run(cmd).unwrap();
        assert_eq!(
            exit_code(&output),
            7,
            "CONFED_JSON={off}: {}",
            stderr(&output)
        );
        assert!(
            stdout(&output).is_empty(),
            "CONFED_JSON={off} must not turn JSON on"
        );
    }
}

#[tokio::test]
async fn the_tui_refuses_to_run_without_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(confed(dir.path(), &["tui"])).unwrap();

    assert_eq!(exit_code(&output), 2, "stderr: {}", stderr(&output));
    assert!(stdout(&output).is_empty(), "nothing may be drawn to a pipe");
    let stderr = stderr(&output);
    assert!(stderr.contains("interactive terminal"), "{stderr}");
    assert!(stderr.contains("hint:"), "{stderr}");

    let value = envelope(&run(confed(dir.path(), &["tui", "--json"])).unwrap(), "tui").unwrap();
    assert_eq!(value["errors"][0]["code"], json!("USAGE"));
}

#[tokio::test]
async fn progress_never_pollutes_redirected_output() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    for args in [
        vec!["pull", "--json"],
        vec!["pull", "--silent", "--json"],
        vec!["pull", "--silent"],
        vec!["fetch"],
    ] {
        let output = run(confed_authed(dir.path(), &args)).unwrap();
        assert_eq!(exit_code(&output), 0, "{args:?}: {}", stderr(&output));

        let noise = stderr(&output);
        assert!(
            !noise.contains('\r'),
            "{args:?} wrote a progress line: {noise:?}"
        );
        assert!(
            !noise.contains("\x1b["),
            "{args:?} wrote escape codes: {noise:?}"
        );

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.contains('\r'),
            "{args:?} put progress on stdout: {stdout:?}"
        );
    }
}

#[tokio::test]
async fn silent_is_accepted_with_the_flags_it_overlaps() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    for args in [
        vec!["pull", "--silent", "--quiet"],
        vec!["pull", "--silent", "--dry-run", "--json"],
        vec!["status", "--silent"],
    ] {
        let output = run(confed_authed(dir.path(), &args)).unwrap();
        assert_eq!(exit_code(&output), 0, "{args:?}: {}", stderr(&output));
    }
}
