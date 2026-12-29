use crate::docs_space::{init, start_dc_server, summary, CHILD_FILE, CHILD_PAGE, ROOT_PAGE};
use crate::failure::{Failure, Result};
use crate::invocation::{confed_authed, envelope, exit_code, run, stderr};
use serde_json::json;
use std::process::{Command, Output};
use std::time::{Duration, Instant};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn interrupt_after(mut cmd: Command, after: Duration) -> Result<(Output, Duration)> {
    let child = cmd.spawn()?;
    std::thread::sleep(after);
    let sent = Instant::now();
    let status = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()?;
    if !status.success() {
        return Err(Failure::new(format!("kill -INT: {status}")));
    }
    let output = child.wait_with_output()?;
    Ok((output, sent.elapsed()))
}

#[tokio::test]
async fn ctrl_c_ends_a_command_that_cannot_stop_between_pages() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/user/current"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "username": "tester", "displayName": "Test" }))
                .set_delay(Duration::from_secs(5)),
        )
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = confed_authed(dir.path(), &["whoami", "--json"]);
    cmd.args(["--base-url", &server.uri(), "--flavor", "dc"]);
    let (output, took) = interrupt_after(cmd, Duration::from_millis(500)).unwrap();
    assert_eq!(exit_code(&output), 130, "stderr: {}", stderr(&output));
    assert!(
        took < Duration::from_secs(3),
        "it did not wait for the answer: {took:?}"
    );
}

#[tokio::test]
async fn ctrl_c_stops_a_pull_between_pages_and_keeps_its_outcome() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{CHILD_PAGE}")))
        .respond_with({
            let mut page = summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), 1);
            page["body"] =
                json!({ "storage": { "value": "<p>Slow.</p>", "representation": "storage" } });
            ResponseTemplate::new(200)
                .set_body_json(page)
                .set_delay(Duration::from_secs(2))
        })
        .with_priority(1)
        .mount(&server)
        .await;

    let cmd = confed_authed(dir.path(), &["pull", "--json"]);
    let (output, _) = interrupt_after(cmd, Duration::from_millis(700)).unwrap();
    assert_eq!(exit_code(&output), 130, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull").unwrap();
    assert_eq!(value["confed"]["exit_code"], json!(130), "{value}");
    assert_eq!(value["result"]["interrupted"], json!(true), "{value}");
    assert!(
        value["warnings"].to_string().contains("interrupted"),
        "{value}"
    );

    let output = run(confed_authed(dir.path(), &["pull", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    assert!(dir.path().join(CHILD_FILE).exists());
}
