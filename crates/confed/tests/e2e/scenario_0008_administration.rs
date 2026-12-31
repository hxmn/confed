//! End-to-end tests for `confed admin`: the real binary against a [`wiremock`]
//! server impersonating Confluence Data Center. Admin commands need no
//! workspace, only a base URL and a credential, so none is created. Every
//! `--json` result is validated against `docs/reference/json/admin.schema.json`.

use crate::env;
use crate::schema;
use crate::TestResult;

use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// `confed admin …` against `server` as a Data Center administrator, with a
/// closed stdin so a stray prompt fails instead of hanging.
fn admin(dir: &Path, server: &MockServer, args: &[&str]) -> Command {
    let mut cmd = env::confed_command();
    cmd.env("CONFED_TOKEN", "pat-token");
    cmd.arg("-C").arg(dir);
    cmd.args([
        "--base-url",
        &server.uri(),
        "--flavor",
        "dc",
        "--space",
        "DOCS",
        "admin",
    ]);
    cmd.args(args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn run(mut cmd: Command) -> Output {
    cmd.output().expect("running the confed binary")
}

fn exit_code(output: &Output) -> i32 {
    output.status.code().expect("confed exited via a signal")
}

fn envelope(output: &Output) -> TestResult<Value> {
    let text = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(&text).map_err(|e| {
        format!(
            "stdout is not JSON ({e}):\n{text}\n--- stderr ---\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })?;
    schema::check("envelope", &value)?;
    assert_eq!(value["confed"]["command"], json!("admin"));
    if value["result"].is_object() {
        schema::check("admin", &value["result"])?;
    }
    Ok(value)
}

/// Every mutating request the mock server has seen, as `METHOD /path`.
async fn mutations(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| matches!(r.method.as_str(), "POST" | "PUT" | "DELETE" | "PATCH"))
        .map(|r| format!("{} {}", r.method.as_str(), r.url.path()))
        .collect()
}

#[tokio::test]
async fn a_group_is_created_and_reported() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/rest/api/admin/group"))
        .and(body_json(json!({ "type": "group", "name": "writers" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "name": "writers" })))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();

    let out = run(admin(
        dir.path(),
        &server,
        &["group", "create", "writers", "--json"],
    ));
    assert_eq!(
        exit_code(&out),
        0,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value = envelope(&out).unwrap();
    assert_eq!(value["result"]["action"], json!("group.create"));
    assert_eq!(value["result"]["group"]["name"], json!("writers"));
}

#[tokio::test]
async fn a_dry_run_says_what_it_would_do_and_sends_nothing() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();

    for args in [
        &["group", "delete", "writers", "--dry-run", "--json"][..],
        &[
            "group",
            "add",
            "writers",
            "alice.ng",
            "bob.lee",
            "--dry-run",
            "--json",
        ],
        &["user", "disable", "bob.lee", "--dry-run", "--json"],
        &[
            "perms",
            "grant",
            "group:writers",
            "--op",
            "space:read,page:create",
            "--dry-run",
            "--json",
        ],
    ] {
        let out = run(admin(dir.path(), &server, args));
        assert_eq!(
            exit_code(&out),
            0,
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let value = envelope(&out).unwrap();
        assert_eq!(value["result"]["dry_run"], json!(true), "{args:?}");
        assert!(
            !value["result"]["planned"].as_array().unwrap().is_empty(),
            "{args:?}"
        );
    }
    assert!(
        mutations(&server).await.is_empty(),
        "{:?}",
        mutations(&server).await
    );
}

#[tokio::test]
async fn an_unknown_operation_is_refused_before_anything_is_sent() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();

    let out = run(admin(
        dir.path(),
        &server,
        &["perms", "grant", "group:writers", "--op", "page:bogus"],
    ));
    assert_eq!(exit_code(&out), 2);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("space:read"),
        "the hint lists the valid operations: {stderr}"
    );
    assert!(
        mutations(&server).await.is_empty(),
        "{:?}",
        mutations(&server).await
    );
}

#[tokio::test]
async fn members_of_a_group_that_does_not_exist_exit_6() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/group/nobody/member"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [], "start": 0, "limit": 100, "size": 0, "_links": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/group/nobody"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "no group" })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();

    let out = run(admin(dir.path(), &server, &["group", "members", "nobody"]));
    assert_eq!(
        exit_code(&out),
        6,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Somebody the server does not know is exit 6 with kind `unknown_user`.
#[tokio::test]
async fn the_groups_of_an_unknown_user_are_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/user/memberof"))
        .respond_with(
            ResponseTemplate::new(404).set_body_string("No user found with username nobody"),
        )
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = run(admin(
        dir.path(),
        &server,
        &["user", "groups", "nobody", "--json"],
    ));
    assert_eq!(
        exit_code(&out),
        6,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value = envelope(&out).unwrap();
    assert_eq!(value["errors"][0]["kind"], json!("unknown_user"), "{value}");
}

#[tokio::test]
async fn a_role_on_data_center_exits_9() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();

    let out = run(admin(
        dir.path(),
        &server,
        &["perms", "grant", "group:writers", "--role", "Viewer"],
    ));
    assert_eq!(
        exit_code(&out),
        9,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        mutations(&server).await.is_empty(),
        "{:?}",
        mutations(&server).await
    );
}

#[tokio::test]
async fn a_new_user_needs_a_password_or_notify_and_the_password_is_never_logged() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/rest/api/admin/user"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "userKey": "ff80a1" })))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let create = [
        "user",
        "create",
        "alice.ng",
        "--full-name",
        "Alice Ng",
        "--email",
        "alice@example.com",
    ];

    let out = run(admin(dir.path(), &server, &create));
    assert_eq!(exit_code(&out), 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("--password-stdin"));

    let mut cmd = admin(dir.path(), &server, &create);
    cmd.args(["--password-stdin", "--json", "--log", "confed::http=trace"]);
    cmd.stdin(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"s3cret-Pass\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        exit_code(&out),
        0,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value = envelope(&out).unwrap();
    assert_eq!(value["result"]["user"]["userkey"], json!("ff80a1"));

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("<redacted>"),
        "the request is traced, its body is not: {stderr}"
    );
    assert!(!stderr.contains("s3cret-Pass"), "{stderr}");
    let requests = server.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
    assert_eq!(body["password"], json!("s3cret-Pass"));
}

#[tokio::test]
async fn without_a_terminal_a_delete_goes_ahead() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/rest/api/admin/user/bob.lee"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();

    let out = run(admin(
        dir.path(),
        &server,
        &["user", "delete", "bob.lee", "--json"],
    ));
    assert_eq!(
        exit_code(&out),
        0,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        envelope(&out).unwrap()["result"]["username"],
        json!("bob.lee")
    );
}

/// A group's members as the server lists them.
fn members(names: &[(&str, &str, &str)]) -> ResponseTemplate {
    let results: Vec<Value> = names
        .iter()
        .map(|(username, key, name)| {
            json!({ "username": username, "userKey": key, "displayName": name })
        })
        .collect();
    ResponseTemplate::new(200).set_body_json(json!({
        "results": results, "start": 0, "limit": 100, "size": names.len(), "_links": {}
    }))
}

/// The members read back after a change are the group as it is after it —
/// Cloud's listing trails a change by a second or few, so it is read again
/// until it shows the change.
#[tokio::test]
async fn the_members_read_back_show_the_change() {
    let server = MockServer::start().await;
    let bob = ("bob.lee", "ff80b2", "Bob Lee");
    let alice = ("alice.ng", "ff80a1", "Alice Ng");
    Mock::given(method("GET"))
        .and(path("/rest/api/group/writers/member"))
        .respond_with(members(&[bob]))
        .up_to_n_times(2)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/group/writers/member"))
        .respond_with(members(&[bob, alice]))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/rest/api/user/alice.ng/group/writers"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let out = run(admin(
        dir.path(),
        &server,
        &["group", "add", "writers", "alice.ng", "--json"],
    ));
    assert_eq!(
        exit_code(&out),
        0,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value = envelope(&out).unwrap();
    let listed: Vec<&str> = value["result"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["username"].as_str())
        .collect();
    assert!(listed.contains(&"alice.ng"), "{value}");
}

#[tokio::test]
async fn adding_several_users_reports_the_ones_that_failed() {
    let server = MockServer::start().await;
    let bob = ("bob.lee", "ff80b2", "Bob Lee");
    Mock::given(method("GET"))
        .and(path("/rest/api/group/writers/member"))
        .respond_with(members(&[bob]))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/group/writers/member"))
        .respond_with(members(&[bob, ("alice.ng", "ff80a1", "Alice Ng")]))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/rest/api/user/alice.ng/group/writers"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/rest/api/user/nobody/group/writers"))
        .respond_with(ResponseTemplate::new(404).set_body_string("no such user"))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();

    let out = run(admin(
        dir.path(),
        &server,
        &[
            "group", "add", "writers", "alice.ng", "bob.lee", "nobody", "--json",
        ],
    ));
    assert_eq!(
        exit_code(&out),
        8,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value = envelope(&out).unwrap();
    assert_eq!(value["result"]["users"], json!(["alice.ng"]));
    assert_eq!(
        value["result"]["already_members"],
        json!(["bob.lee"]),
        "nothing is sent for him"
    );
    assert_eq!(value["result"]["unknown_users"], json!(["nobody"]));
    assert_eq!(value["errors"].as_array().unwrap().len(), 1);
    assert_eq!(value["errors"][0]["kind"], json!("unknown_user"));
    assert_eq!(value["errors"][0]["code"], json!("NOT_FOUND"));
    assert_eq!(
        mutations(&server).await.len(),
        2,
        "{:?}",
        mutations(&server).await
    );
}

#[tokio::test]
async fn space_permissions_are_listed_with_who_holds_them() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/space/DOCS/permissions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "operation": { "targetType": "space", "operationKey": "read" },
              "subject": { "type": "group", "name": "writers" } },
            { "operation": { "targetType": "page", "operationKey": "create" },
              "subject": { "type": "group", "name": "writers" } },
            { "operation": { "targetType": "space", "operationKey": "administer" },
              "subject": { "type": "user", "userKey": "ff80a1" } }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/api/user"))
        .and(query_param("key", "ff80a1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "alice.ng", "userKey": "ff80a1", "displayName": "Alice Ng"
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();

    let out = run(admin(dir.path(), &server, &["perms", "list", "--json"]));
    assert_eq!(
        exit_code(&out),
        0,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value = envelope(&out).unwrap();
    assert_eq!(value["result"]["mode"], json!("permissions"));
    assert_eq!(value["result"]["permissions"].as_array().unwrap().len(), 3);
    assert_eq!(
        value["result"]["permissions"][2]["subject"]["name"],
        json!("Alice Ng")
    );

    let human = run(admin(dir.path(), &server, &["perms", "list"]));
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(
        text.contains("group:writers") && text.contains("space:read page:create"),
        "{text}"
    );
}

/// On Cloud, accounts belong to the organization: a dry run of a user change
/// is refused as the real run is (exit 9), not approved, and the message
/// reads as one sentence.
#[tokio::test]
async fn cloud_user_changes_are_refused_in_a_dry_run_too() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &[
            "user",
            "create",
            "dana",
            "--full-name",
            "Dana",
            "--email",
            "dana@example.com",
            "--notify",
            "--dry-run",
            "--json",
        ][..],
        &["user", "disable", "dana", "--dry-run", "--json"][..],
        &["user", "delete", "dana", "--dry-run", "--json"][..],
    ] {
        let mut cmd = env::confed_command();
        cmd.env("CONFED_TOKEN", "api-token")
            .env("CONFED_USERNAME", "tester@example.com");
        cmd.arg("-C").arg(dir.path());
        cmd.args([
            "--base-url",
            &format!("{}/wiki", server.uri()),
            "--flavor",
            "cloud",
            "--space",
            "DOCS",
            "admin",
        ]);
        cmd.args(args);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = run(cmd);
        assert_eq!(
            exit_code(&output),
            9,
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let said = String::from_utf8_lossy(&output.stdout).to_string();
        assert!(
            said.contains("is not available on Confluence cloud"),
            "{said}"
        );
        assert!(!said.contains("not through Confluence is"), "{said}");
    }
    assert!(
        mutations(&server).await.is_empty(),
        "{:?}",
        mutations(&server).await
    );
}
