use crate::docs_space::{init, start_dc_server, SPACE};
use crate::invocation::{confed, confed_authed, envelope, exit_code, read, run, stderr};
use serde_json::json;

#[tokio::test]
async fn a_hand_written_claude_md_keeps_its_text_through_init_and_doctor_fix() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    let own = "# House rules\n\nAlways run the linter.\n";
    std::fs::write(dir.path().join("CLAUDE.md"), own).unwrap();

    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    let after_init = read(dir.path(), "CLAUDE.md").unwrap();
    assert!(after_init.starts_with(own), "{after_init}");
    assert!(
        after_init.contains("# confed workspace"),
        "the contract is added: {after_init}"
    );

    let output = run(confed(dir.path(), &["status", "--json"])).unwrap();
    let value = envelope(&output, "status").unwrap();
    assert!(
        !value["warnings"].to_string().contains("CLAUDE.md"),
        "{value}"
    );

    std::fs::write(dir.path().join("CLAUDE.md"), own).unwrap();
    let output = run(confed_authed(dir.path(), &["doctor", "--fix", "--json"])).unwrap();
    envelope(&output, "doctor").unwrap();
    let fixed = read(dir.path(), "CLAUDE.md").unwrap();
    assert!(fixed.starts_with(own), "{fixed}");
    assert_eq!(fixed.matches("# confed workspace").count(), 1, "{fixed}");

    run(confed_authed(dir.path(), &["doctor", "--fix", "--json"])).unwrap();
    assert_eq!(read(dir.path(), "CLAUDE.md").unwrap(), fixed);
}

#[tokio::test]
async fn doctor_reports_an_agent_contract_written_by_another_confed_and_fixes_it() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);

    let stale = format!(
        "<!-- confed:agent-docs version=0.0.1 -->\n# confed workspace\n\nrules for {SPACE}\n"
    );
    std::fs::write(dir.path().join("CLAUDE.md"), &stale).unwrap();

    let output = run(confed_authed(dir.path(), &["doctor", "--json"])).unwrap();
    let value = envelope(&output, "doctor").unwrap();
    let check = value["result"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == json!("agent docs"))
        .expect("doctor has no agent docs check");
    assert_eq!(check["status"], json!("warn"), "{check}");
    let detail = check["detail"].as_str().unwrap();
    assert!(
        detail.contains("0.0.1") && detail.contains(env!("CARGO_PKG_VERSION")),
        "{detail}"
    );
    assert_eq!(
        read(dir.path(), "CLAUDE.md").unwrap(),
        stale,
        "doctor without --fix must not write"
    );

    let output = run(confed_authed(dir.path(), &["doctor", "--fix", "--json"])).unwrap();
    let value = envelope(&output, "doctor").unwrap();
    let check = value["result"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == json!("agent docs"))
        .expect("doctor has no agent docs check");
    assert_eq!(check["fix_applied"], json!(true), "{check}");
    let rewritten = read(dir.path(), "CLAUDE.md").unwrap();
    assert!(
        rewritten.starts_with(&format!(
            "<!-- confed:agent-docs version={} -->",
            env!("CARGO_PKG_VERSION")
        )),
        "--fix did not restamp the contract:\n{}",
        rewritten.lines().next().unwrap_or_default()
    );
    assert_eq!(rewritten, read(dir.path(), "AGENTS.md").unwrap());
}

#[tokio::test]
async fn a_stale_agent_guide_is_flagged_on_every_command() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    let guide = dir.path().join("CLAUDE.md");
    let text = std::fs::read_to_string(&guide).expect("init writes CLAUDE.md");
    let first = text.lines().next().unwrap().to_string();
    std::fs::write(
        &guide,
        text.replacen(&first, "<!-- confed:agent-docs version=0.4.0 -->", 1),
    )
    .unwrap();

    let value = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    let warnings = value["warnings"].to_string();
    assert!(
        warnings.contains("confed 0.4.0") && warnings.contains("doctor --fix"),
        "{value}"
    );

    run(confed_authed(dir.path(), &["doctor", "--fix"])).unwrap();
    let value = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    assert_eq!(value["warnings"], json!([]), "{value}");
}

#[tokio::test]
async fn version_reports_the_compatibility_contract_and_the_release_notes() {
    let dir = tempfile::tempdir().unwrap();

    let output = run(confed(dir.path(), &["version", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "version").unwrap();
    let result = &value["result"];
    assert_eq!(result["version"], json!(env!("CARGO_PKG_VERSION")));
    assert_eq!(result["version"], value["confed"]["version"]);
    assert_eq!(result["json_schema"], value["confed"]["schema"]);
    assert!(result["state_schema"].as_u64().unwrap() >= 1);
    assert_eq!(
        result["changelog"],
        json!([]),
        "the notes are printed only on request"
    );

    let output = run(confed(dir.path(), &["version", "--changelog", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "version").unwrap();
    let entry = &value["result"]["changelog"][0];
    assert_eq!(
        entry["version"],
        json!(env!("CARGO_PKG_VERSION")),
        "{}",
        value["result"]
    );
    assert!(
        entry["date"].is_string(),
        "a released section carries its date"
    );
    assert_ne!(entry["notes"].as_str().unwrap(), "");

    let output = run(confed(
        dir.path(),
        &[
            "version",
            "--changelog",
            "--since",
            env!("CARGO_PKG_VERSION"),
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0);
    assert!(
        stderr(&output).contains("nothing newer"),
        "{}",
        stderr(&output)
    );

    let output = run(confed(
        dir.path(),
        &["version", "--changelog", "--since", "latest", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 2);
    assert_eq!(
        envelope(&output, "version").unwrap()["errors"][0]["code"],
        json!("USAGE")
    );
}
