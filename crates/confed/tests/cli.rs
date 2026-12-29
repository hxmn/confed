//! End-to-end tests for the `confed` binary.
//!
//! Every test runs the real executable (`env!("CARGO_BIN_EXE_confed")`) against a
//! [`wiremock`] server impersonating Confluence Data Center (REST v1 — the same
//! request/response shapes `crates/confed-api/tests/dc.rs` pins down). Nothing
//! here sleeps, nothing reaches the network, and each test gets its own
//! `tempfile::tempdir()` plus its own mock server, so the whole file is safe to
//! run in parallel with the rest of the workspace.
//!
//! The JSON envelope produced by each `--json` run is validated against the
//! schemas in `docs/reference/json/`, so those files cannot drift from the code.

mod env;
mod schema;

use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const SPACE: &str = "DOCS";
const ROOT_PAGE: &str = "1001";
const CHILD_PAGE: &str = "1002";
const ROOT_FILE: &str = "Team Handbook.md";
const CHILD_FILE: &str = "Team Handbook/Onboarding.md";

// ------------------------------------------------------------ the fixture ---

/// A Data Center instance holding a two-page space: `Team Handbook` and its
/// child `Onboarding`.
async fn dc_server() -> MockServer {
    let server = MockServer::start().await;
    mount_whoami(
        &server,
        200,
        json!({
            "type": "known",
            "username": "tester",
            "userKey": "ff8081",
            "displayName": "Test User",
            "email": "tester@corp.example",
        }),
    )
    .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/space"))
        .and(query_param("spaceKey", SPACE))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": 500, "key": SPACE, "name": "Documentation", "type": "global",
                "homepage": { "id": ROOT_PAGE, "type": "page", "title": "Team Handbook" }
            }],
            "size": 1, "start": 0, "limit": 1, "_links": {}
        })))
        .mount(&server)
        .await;

    // A page's labels, read on their own when a pull or fetch names it: none.
    Mock::given(method("GET"))
        .and(path_regex(r"^/rest/api/content/[0-9]+/label$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [], "start": 0, "limit": 200, "size": 0, "_links": {}
        })))
        .with_priority(10)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/content"))
        .and(query_param("spaceKey", SPACE))
        .and(query_param("type", "page"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                summary(ROOT_PAGE, "Team Handbook", None, 3),
                summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), 1),
            ],
            "start": 0, "limit": 100, "size": 2, "_links": {}
        })))
        .mount(&server)
        .await;

    mount_page(
        &server,
        ROOT_PAGE,
        "Team Handbook",
        None,
        3,
        "<p>Welcome to the team.</p>",
    )
    .await;
    mount_page(
        &server,
        CHILD_PAGE,
        "Onboarding",
        Some(ROOT_PAGE),
        1,
        "<p>First week checklist.</p>",
    )
    .await;

    for id in [ROOT_PAGE, CHILD_PAGE] {
        mount_empty_collection(&server, &format!("/rest/api/content/{id}/child/attachment")).await;
        mount_empty_collection(&server, &format!("/rest/api/content/{id}/child/comment")).await;
    }

    // CQL search, as `confed log` (no page) and `confed search` use it. The
    // server does the ordering: the child was edited most recently.
    Mock::given(method("GET"))
        .and(path("/rest/api/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                search_hit(CHILD_PAGE, "Onboarding", 1, "2026-08-30T09:00:00Z"),
                search_hit(ROOT_PAGE, "Team Handbook", 3, "2026-08-01T00:00:00Z"),
            ],
            "start": 0, "limit": 25, "size": 2, "_links": {}
        })))
        .mount(&server)
        .await;

    // `push` updates the root page; the response echoes what was sent so the
    // test can assert the edit really left the machine.
    Mock::given(method("PUT"))
        .and(path(format!("/rest/api/content/{ROOT_PAGE}")))
        .respond_with(|req: &Request| {
            let sent: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            ResponseTemplate::new(200).set_body_json(json!({
                "id": ROOT_PAGE,
                "type": "page",
                "status": "current",
                "title": sent["title"],
                "space": { "key": SPACE },
                "version": { "number": sent["version"]["number"] },
                "body": { "storage": { "value": sent["body"]["storage"]["value"] } }
            }))
        })
        .mount(&server)
        .await;

    server
}

fn summary(id: &str, title: &str, parent: Option<&str>, version: u32) -> Value {
    json!({
        "id": id,
        "type": "page",
        "status": "current",
        "title": title,
        "space": { "id": 500, "key": SPACE, "name": "Documentation" },
        "version": {
            "number": version,
            "when": "2026-08-01T00:00:00Z",
            "by": { "displayName": "Alice Ng" }
        },
        "ancestors": parent.map(|p| json!([{ "id": p, "type": "page" }])).unwrap_or(json!([])),
        "metadata": { "labels": { "results": [] } },
        "history": { "createdDate": "2026-01-01T00:00:00Z" }
    })
}

/// One `/rest/api/search` hit, shaped the way `expand=content.version` makes it.
fn search_hit(id: &str, title: &str, version: u32, when: &str) -> Value {
    json!({
        "content": {
            "id": id,
            "type": "page",
            "status": "current",
            "title": title,
            "space": { "id": 500, "key": SPACE, "name": "Documentation" },
            "version": { "number": version, "when": when, "by": { "displayName": "Alice Ng" } }
        },
        "title": title,
        "url": format!("/pages/viewpage.action?pageId={id}"),
        "lastModified": when
    })
}

async fn mount_page(
    server: &MockServer,
    id: &str,
    title: &str,
    parent: Option<&str>,
    version: u32,
    body: &str,
) {
    let mut page = summary(id, title, parent, version);
    page["body"] = json!({ "storage": { "value": body, "representation": "storage" } });
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(page))
        .mount(server)
        .await;
}

async fn mount_empty_collection(server: &MockServer, route: &str) {
    Mock::given(method("GET"))
        .and(path(route.to_string()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [], "start": 0, "limit": 100, "size": 0, "_links": {}
        })))
        .mount(server)
        .await;
}

async fn mount_whoami(server: &MockServer, status: u16, body: Value) {
    Mock::given(method("GET"))
        .and(path("/rest/api/user/current"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

// ------------------------------------------------------- running the tool ---

/// A `confed` invocation rooted at `dir`, with a clean environment and a closed
/// stdin (so a stray prompt would fail rather than hang).
fn confed(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = env::confed_command();
    cmd.arg("-C").arg(dir);
    cmd.args(args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// The same, with working Data Center credentials in the environment.
fn confed_authed(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = confed(dir, args);
    cmd.env("CONFED_TOKEN", "pat-token");
    cmd.env("CONFED_USERNAME", "tester");
    cmd
}

fn run(mut cmd: Command) -> Output {
    cmd.output().expect("running the confed binary")
}

fn exit_code(output: &Output) -> i32 {
    output.status.code().expect("confed exited via a signal")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Parse the JSON envelope, check it against `envelope.schema.json`, and check
/// the command's `result` against its own schema when one is published.
fn envelope(output: &Output, command: &str) -> Value {
    let text = stdout(output);
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}):\n{text}\n--- stderr ---\n{}",
            stderr(output)
        )
    });

    schema::check("envelope", &value);
    assert_eq!(
        value["confed"]["command"],
        json!(command),
        "wrong command in the envelope"
    );
    assert_eq!(
        value["confed"]["exit_code"],
        json!(exit_code(output)),
        "the envelope's exit_code must equal the process exit status"
    );
    if value["result"].is_object() {
        schema::check_result(command, &value["result"]);
    }
    value
}

/// `confed init` against `server`, storing the token in `.session.db` so the
/// test never touches the developer's OS keyring.
fn init(dir: &Path, server: &MockServer) -> Output {
    run(confed_authed(
        dir,
        &[
            "init",
            "--json",
            "--base-url",
            &server.uri(),
            "--flavor",
            "dc",
            "--space",
            SPACE,
            "--credential-store",
            "sqlite",
        ],
    ))
}

fn read(dir: &Path, relative: &str) -> String {
    std::fs::read_to_string(dir.join(relative))
        .unwrap_or_else(|e| panic!("reading {relative}: {e}"))
}

// ------------------------------------------------------------------ tests ---

#[tokio::test]
async fn init_creates_the_workspace_and_reports_it_in_the_envelope() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();

    let output = init(dir.path(), &server);
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));

    let value = envelope(&output, "init");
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

    // The agent contract names the space it was generated for, and the confed
    // that generated it, so an agent can tell when it has gone out of date.
    let claude = read(dir.path(), "CLAUDE.md");
    assert!(
        claude.contains(SPACE),
        "the agent contract does not name the space"
    );
    assert_eq!(
        claude,
        read(dir.path(), "AGENTS.md"),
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

    // Credentials and local state must never be committed.
    let gitignore = read(dir.path(), ".gitignore");
    for entry in [".state.db", ".session.db", ".confed.lock"] {
        assert!(gitignore.contains(entry), ".gitignore is missing {entry}");
    }

    // The token must not appear in anything confed printed.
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
    // The test server is on 127.0.0.1: loopback, so no warning.
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    let output = init(dir.path(), &server);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "init");
    assert!(
        !value["warnings"].to_string().contains("plain http"),
        "{value}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_session_database_is_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;

    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    let mode = std::fs::metadata(dir.path().join(".session.db"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "found mode {:o}", mode & 0o777);
}

#[tokio::test]
async fn the_stored_token_is_never_sent_to_another_server() {
    let server = dc_server().await;
    let other = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    // The token comes from `.session.db`, the base URL from the environment.
    let mut cmd = confed(dir.path(), &["pull", "--json"]);
    cmd.env("CONFED_BASE_URL", other.uri());
    let output = run(cmd);
    assert_eq!(exit_code(&output), 2, "stderr: {}", stderr(&output));
    assert!(
        stdout(&output).contains("not the server this workspace"),
        "{}",
        stdout(&output)
    );
    let seen = other.received_requests().await.unwrap_or_default();
    assert!(seen.is_empty(), "the other server was contacted: {seen:?}");

    // With a token of its own, another server may be used on purpose.
    let mut cmd = confed_authed(dir.path(), &["whoami", "--json"]);
    cmd.env("CONFED_BASE_URL", other.uri());
    assert_eq!(exit_code(&run(cmd)), 0);
}

#[tokio::test]
async fn a_pull_filter_that_matches_nothing_pulls_nothing() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let edited = read(dir.path(), ROOT_FILE).replace("Welcome", "Welcome, edited locally,");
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
        let output = run(confed_authed(dir.path(), args));
        assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
        let value = envelope(&output, "pull");
        assert_eq!(value["result"]["updated"], json!([]), "{value}");
        assert_eq!(value["result"]["discarded"], json!([]), "{value}");
        assert!(
            value["warnings"].to_string().contains("no page matches"),
            "{value}"
        );
        assert_eq!(
            read(dir.path(), ROOT_FILE),
            edited,
            "the local edit is untouched"
        );
    }
}

#[tokio::test]
async fn a_folder_scope_selects_its_pages_and_a_typo_exits_6() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let edited = read(dir.path(), CHILD_FILE).replace("checklist", "checklist, edited");
    std::fs::write(dir.path().join(CHILD_FILE), edited).unwrap();

    let folder = CHILD_FILE.rsplit_once('/').unwrap().0.to_string();
    for scope in [folder.clone(), format!("{folder}/"), ".".to_string()] {
        let output = run(confed(dir.path(), &["diff", "--json", &scope]));
        let value = envelope(&output, "diff");
        assert!(
            value.to_string().contains("checklist, edited"),
            "{scope}: {value}"
        );
        let output = run(confed_authed(
            dir.path(),
            &["push", "--dry-run", "--json", &scope],
        ));
        assert_eq!(exit_code(&output), 0, "{scope}: {}", stdout(&output));
        let value = envelope(&output, "push");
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
        let output = run(confed_authed(dir.path(), args));
        assert_eq!(exit_code(&output), 6, "{args:?}: {}", stderr(&output));
        assert!(
            stderr(&output).contains("nosuch.md"),
            "{args:?}: {}",
            stderr(&output)
        );
    }
}

#[tokio::test]
async fn diff_counts_new_and_deleted_pages_as_status_does() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    std::fs::write(
        dir.path().join("Brand new.md"),
        "---\ntitle: Brand new\n---\n\nNew text.\n",
    )
    .unwrap();
    std::fs::remove_file(dir.path().join(CHILD_FILE)).unwrap();

    let output = run(confed(dir.path(), &["diff", "--exit-code"]));
    assert_eq!(exit_code(&output), 10, "{}", stdout(&output));
    let names = stdout(&run(confed(dir.path(), &["diff", "--name-only"])));
    assert!(
        names.contains("Brand new.md") && names.contains(CHILD_FILE),
        "{names}"
    );

    let value = envelope(&run(confed(dir.path(), &["diff", "--json"])), "diff");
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
async fn config_refuses_values_that_cannot_work() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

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
        ));
        assert_eq!(exit_code(&output), 2, "{key}={value}: {}", stdout(&output));
    }
    for (key, value) in [("flavor", "dc"), ("concurrency", "4")] {
        let output = run(confed(
            dir.path(),
            &["config", "--set", key, value, "--json"],
        ));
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
    ));
    assert_eq!(exit_code(&output), 0, "{}", stdout(&output));
}

#[tokio::test]
async fn pull_materializes_the_hierarchy_and_status_is_then_clean() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    let output = run(confed_authed(dir.path(), &["pull", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull");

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

    // Children live in a directory named after their parent.
    assert!(dir.path().join(ROOT_FILE).exists());
    assert!(dir.path().join(CHILD_FILE).exists());

    let child = read(dir.path(), CHILD_FILE);
    assert!(child.contains("title: Onboarding"), "{child}");
    assert!(child.contains("First week checklist"), "{child}");
    assert!(
        child.contains("page_id: '1002'"),
        "the managed block records the page id: {child}"
    );

    let output = run(confed_authed(dir.path(), &["status", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "status");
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
async fn log_without_a_page_reports_recent_activity_across_the_space() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );

    let output = run(confed_authed(dir.path(), &["log", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "log");

    let result = &value["result"];
    assert_eq!(result["space"], json!(SPACE));
    assert_eq!(
        result["cql"],
        json!("space = \"DOCS\" and type = page order by lastmodified desc"),
        "the server must do the ordering, so --limit means the N most recent"
    );

    let pages = result["pages"].as_array().expect("pages is a list");
    assert_eq!(pages.len(), 2);
    // Newest first, as the server returned them.
    assert_eq!(pages[0]["title"], json!("Onboarding"));
    assert_eq!(pages[0]["page_id"], json!(CHILD_PAGE));
    assert_eq!(pages[0]["when"], json!("2026-08-30T09:00:00Z"));
    assert_eq!(
        pages[0]["author"],
        json!("Alice Ng"),
        "expanded version, not a bare stub"
    );
    assert_eq!(pages[0]["version"], json!(1));
    assert_eq!(
        pages[0]["local_path"],
        json!(CHILD_FILE),
        "a pulled page says where to edit it"
    );
    assert_eq!(pages[1]["title"], json!("Team Handbook"));

    // Version and author only arrive when search is asked to expand them.
    let requests = server.received_requests().await.unwrap_or_default();
    let search = requests
        .iter()
        .find(|r| r.url.path() == "/rest/api/search")
        .expect("confed log queried the search endpoint");
    let expand = search
        .url
        .query_pairs()
        .find(|(k, _)| k == "expand")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    assert!(
        expand.contains("content.version"),
        "search was not expanded: {expand}"
    );

    // The human rendering names the page and where it lives.
    let output = run(confed_authed(dir.path(), &["log"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("Onboarding"), "{text}");
    assert!(text.contains(CHILD_FILE), "{text}");
}

#[tokio::test]
async fn a_local_log_spans_the_space_and_needs_no_credentials() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );

    // Something worth logging: an edit pushed back to the root page.
    let mut content = read(dir.path(), ROOT_FILE);
    content.push_str("\nAn extra paragraph.\n");
    std::fs::write(dir.path().join(ROOT_FILE), content).unwrap();
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["push", "--json"]))),
        0
    );

    // No token in the environment: --local must answer from `.state.db` alone.
    let output = run(confed(dir.path(), &["log", "--local", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "log");

    let result = &value["result"];
    assert_eq!(result["space"], json!(SPACE));
    let entries = result["entries"].as_array().expect("entries is a list");
    assert!(
        entries
            .iter()
            .any(|e| e["op"] == json!("push-update") && e["page"] == json!(ROOT_FILE)),
        "a space-wide log says which page each entry is about: {entries:?}"
    );

    // Scoped back down to one page, the entries are only that page's.
    let output = run(confed(
        dir.path(),
        &["log", CHILD_FILE, "--local", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "log");
    assert_eq!(value["result"]["page_id"], json!(CHILD_PAGE));
    assert!(
        value["result"]["space"].is_null(),
        "a page log is not a space log"
    );
    for entry in value["result"]["entries"].as_array().unwrap() {
        assert_eq!(entry["page_id"], json!(CHILD_PAGE), "{entry}");
    }
}

#[tokio::test]
async fn an_edited_page_shows_as_modified_and_diff_signals_it_with_exit_code_10() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );

    let mut content = read(dir.path(), ROOT_FILE);
    content.push_str("\nAn extra paragraph.\n");
    std::fs::write(dir.path().join(ROOT_FILE), content).unwrap();

    let output = run(confed_authed(dir.path(), &["status", "--json"]));
    let value = envelope(&output, "status");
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

    // `diff` is local-only, so it needs no credentials at all.
    let output = run(confed(dir.path(), &["diff", "--exit-code"]));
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

    // Without --exit-code, a diff is still a success.
    let output = run(confed(dir.path(), &["diff", "--json"]));
    assert_eq!(exit_code(&output), 0);
    let value = envelope(&output, "diff");
    let pages = value["result"]["pages"].as_array().unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0]["path"], json!(ROOT_FILE));
    assert!(pages[0]["additions"].as_u64().unwrap() > 0);

    // And a clean tree exits 0 even with --exit-code.
    let output = run(confed(dir.path(), &["diff", "--exit-code", CHILD_FILE]));
    assert_eq!(
        exit_code(&output),
        0,
        "an unmodified page has no differences"
    );
}

#[tokio::test]
async fn a_dry_run_push_reports_the_page_without_sending_anything() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );

    let mut content = read(dir.path(), ROOT_FILE);
    content.push_str("\nAn extra paragraph.\n");
    std::fs::write(dir.path().join(ROOT_FILE), content).unwrap();

    let output = run(confed_authed(dir.path(), &["push", "--dry-run", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "push");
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

    // The real push does send it.
    let output = run(confed_authed(
        dir.path(),
        &["push", "--json", "-m", "from the test"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "push");
    assert_eq!(value["result"]["dry_run"], json!(false));
    let pushed = value["result"]["pushed"].as_array().unwrap();
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed[0]["to_version"], json!(4));

    assert_eq!(
        mutations(&server).await,
        vec![format!("PUT /rest/api/content/{ROOT_PAGE}")],
        "push sends exactly one update"
    );

    let sent = last_body(&server, "PUT").await;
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

    // After a successful push the tree is clean again and the base has advanced.
    let value = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])),
        "status",
    );
    assert_eq!(value["result"]["clean"], json!(true));
    assert!(read(dir.path(), ROOT_FILE).contains("version: 4"));
}

/// A file already in the page's sidecar is attached as it is, not emptied by
/// a copy onto itself.
#[tokio::test]
async fn attaching_a_file_from_its_own_sidecar_keeps_its_bytes() {
    let server = dc_server().await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/rest/api/content/{ROOT_PAGE}/child/attachment"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "att-9", "type": "attachment", "title": "a.png",
                "version": { "number": 1 },
                "extensions": { "fileSize": 150000, "mediaType": "image/png" }
            }],
            "size": 1
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );

    let bytes: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
    let inside = dir.path().join(".Team Handbook/a.png");
    std::fs::create_dir_all(inside.parent().unwrap()).unwrap();
    std::fs::write(&inside, &bytes).unwrap();

    let output = run(confed_authed(
        dir.path(),
        &[
            "attach",
            ROOT_FILE,
            inside.to_str().unwrap(),
            "--push",
            "--json",
        ],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "attach");
    assert_eq!(
        value["result"]["attached"][0]["size"],
        json!(150_000),
        "{value}"
    );
    assert_eq!(
        std::fs::read(&inside).unwrap(),
        bytes,
        "the file on disk is untouched"
    );

    let uploads: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/child/attachment"))
        .collect();
    assert_eq!(uploads.len(), 1);
    assert!(
        uploads[0]
            .body
            .windows(bytes.len())
            .any(|w| w == bytes.as_slice()),
        "the upload carries the file's bytes"
    );
}

/// The `--push` shortcuts report a request the server refused as `confed push`
/// does: a non-zero exit and an entry in `errors`.
#[tokio::test]
async fn push_shortcuts_fail_when_the_server_refuses() {
    let server = dc_server().await;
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
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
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
        let output = run(confed_authed(dir.path(), &args));
        assert_ne!(exit_code(&output), 0, "{command}: {}", stdout(&output));
        let value = envelope(&output, command);
        assert_eq!(value["confed"]["ok"], json!(false), "{command}: {value}");
        assert!(
            !value["errors"].as_array().unwrap().is_empty(),
            "{command}: {value}"
        );
    }
}

/// `attach --rm` must never report a removal it did not make. With `--push` it
/// deletes on the server; without it, it says the deletion is only staged.
#[tokio::test]
async fn attach_rm_deletes_on_the_server_or_says_it_did_not() {
    let server = dc_server().await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/rest/api/content/{ROOT_PAGE}/child/attachment"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "att-9", "type": "attachment", "title": "diagram.png",
                "version": { "number": 1 },
                "extensions": { "fileSize": 7, "mediaType": "image/png" }
            }],
            "size": 1
        })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/rest/api/content/att-9"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );

    // A path is not a file name: nothing outside the sidecar can be removed.
    std::fs::write(dir.path().join("notes.txt"), "keep").unwrap();
    for name in ["../notes.txt", "/etc/hostname", "..", "a/b.png"] {
        let output = run(confed_authed(
            dir.path(),
            &["attach", ROOT_FILE, "--rm", name],
        ));
        assert_eq!(exit_code(&output), 2, "{name}: {}", stderr(&output));
    }
    assert!(dir.path().join("notes.txt").exists());

    // Removing something that is not an attachment is an error, not a success.
    let output = run(confed_authed(
        dir.path(),
        &["attach", ROOT_FILE, "--rm", "ghost.png"],
    ));
    assert_ne!(
        exit_code(&output),
        0,
        "a no-op must not exit 0: {}",
        stdout(&output)
    );
    assert!(
        stderr(&output).contains("ghost.png"),
        "stderr: {}",
        stderr(&output)
    );

    let source = dir.path().join("diagram.png");
    std::fs::write(&source, b"content").unwrap();
    let output = run(confed_authed(
        dir.path(),
        &[
            "attach",
            ROOT_FILE,
            source.to_str().unwrap(),
            "--push",
            "--json",
        ],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "attach");
    assert_eq!(
        value["result"]["push"]["attachments_uploaded"],
        json!([".Team Handbook/diagram.png"]),
        "push names the file it uploaded"
    );

    // Without --push the file goes locally and the report says only that.
    let output = run(confed_authed(
        dir.path(),
        &["attach", ROOT_FILE, "--rm", "diagram.png", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "attach");
    assert_eq!(value["result"]["removed_locally"], json!(true));
    assert_eq!(value["result"]["removed_on_server"], json!(false));
    assert_eq!(value["result"]["staged"], json!(true));
    assert_eq!(value["result"]["needs"], json!("--allow-delete"));
    assert!(
        value["warnings"].to_string().contains("--allow-delete"),
        "{value}"
    );
    assert!(
        !mutations(&server)
            .await
            .contains(&"DELETE /rest/api/content/att-9".to_string()),
        "nothing was deleted yet"
    );

    // The dry run names the file the deletion is waiting on.
    let dry = envelope(
        &run(confed_authed(dir.path(), &["push", "--dry-run", "--json"])),
        "push",
    );
    let held = dry["result"]["skipped"].to_string();
    assert!(
        held.contains("diagram.png") && held.contains("--allow-delete"),
        "{dry}"
    );

    // A plain push reports the refusal rather than exiting clean.
    let value = envelope(&run(confed_authed(dir.path(), &["push", "--json"])), "push");
    assert!(value["result"]["attachments_deleted"]
        .as_array()
        .unwrap()
        .is_empty());
    let blocked = value["result"]["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["path"] == json!(".Team Handbook/diagram.png"))
        .unwrap_or_else(|| panic!("the refusal is reported: {}", value["result"]));
    assert!(blocked["reason"]
        .as_str()
        .unwrap()
        .contains("--allow-delete"));

    // And `--allow-delete` applies it, as the message said it would.
    let value = envelope(
        &run(confed_authed(
            dir.path(),
            &["push", "--allow-delete", "--json"],
        )),
        "push",
    );
    assert_eq!(
        value["result"]["attachments_deleted"],
        json!([".Team Handbook/diagram.png"]),
        "the deletion finally happens and is named"
    );
    assert!(
        mutations(&server)
            .await
            .contains(&"DELETE /rest/api/content/att-9".to_string()),
        "the request really left the machine"
    );

    // With --push, --rm does the whole job itself.
    assert_eq!(
        exit_code(&run(confed_authed(
            dir.path(),
            &[
                "attach",
                ROOT_FILE,
                source.to_str().unwrap(),
                "--push",
                "--json"
            ]
        ))),
        0
    );
    let before = mutations(&server).await.len();
    let output = run(confed_authed(
        dir.path(),
        &[
            "attach",
            ROOT_FILE,
            "--rm",
            "diagram.png",
            "--push",
            "--json",
        ],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "attach");
    assert_eq!(value["result"]["removed_on_server"], json!(true));
    assert_eq!(value["result"]["staged"], json!(false));
    assert_eq!(
        value["result"]["push"]["attachments_deleted"],
        json!([".Team Handbook/diagram.png"])
    );
    assert!(
        mutations(&server).await.len() > before,
        "--push made a request"
    );
    assert!(
        !dir.path().join(".Team Handbook/diagram.png").exists(),
        "and the local copy is gone too"
    );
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

async fn last_body(server: &MockServer, http_method: &str) -> Value {
    let requests = server.received_requests().await.unwrap_or_default();
    let request = requests
        .iter()
        .rev()
        .find(|r| r.method.as_str() == http_method)
        .unwrap_or_else(|| panic!("no {http_method} request was made"));
    serde_json::from_slice(&request.body).expect("the request body is JSON")
}

/// A file whose `page_id` has no base record is `untracked`: confed has nothing
/// to compare it against, so it cannot tell whether the file holds unpushed
/// work. Rebuilding `.state.db` — what a fresh clone of a repository that
/// (correctly) does not track it looks like — must not cost you those edits.
#[tokio::test]
async fn pull_adopts_the_files_of_a_workspace_whose_state_was_rebuilt() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );

    let mut content = read(dir.path(), ROOT_FILE);
    content.push_str("\nWork I have not pushed yet.\n");
    std::fs::write(dir.path().join(ROOT_FILE), content).unwrap();

    std::fs::remove_file(dir.path().join(".state.db")).unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    let value = envelope(&run(confed(dir.path(), &["status", "--json"])), "status");
    let page = value["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == json!(ROOT_FILE))
        .expect("the file is still listed");
    assert_eq!(page["state"], json!("untracked"));

    // pull takes every file back on the version it names: the edit is kept,
    // as a local change, and the other pages are unchanged.
    let output = run(confed_authed(dir.path(), &["pull", "--json"]));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "pull");
    assert!(
        value["result"]["adopted"].to_string().contains(ROOT_FILE),
        "{value}"
    );
    assert!(read(dir.path(), ROOT_FILE).contains("Work I have not pushed yet"));
    let value = envelope(&run(confed(dir.path(), &["status", "--json"])), "status");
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
async fn commands_outside_a_workspace_exit_7_and_say_how_to_fix_it() {
    let dir = tempfile::tempdir().unwrap();

    let output = run(confed(dir.path(), &["status", "--json"]));
    assert_eq!(exit_code(&output), 7, "stderr: {}", stderr(&output));

    let value = envelope(&output, "status");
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

    // The human rendering says the same thing on stderr, and prints nothing on stdout.
    let output = run(confed(dir.path(), &["status"]));
    assert_eq!(exit_code(&output), 7);
    assert!(stdout(&output).is_empty(), "errors belong on stderr");
    assert!(stderr(&output).contains("error:"), "{}", stderr(&output));
    assert!(stderr(&output).contains("hint:"), "{}", stderr(&output));
}

#[tokio::test]
async fn a_missing_value_fails_fast_with_exit_2_instead_of_prompting() {
    let dir = tempfile::tempdir().unwrap();

    // No CONFED_TOKEN, no --token, no TTY: this must fail, not wait for input.
    let output = run(confed(dir.path(), &["--json", "whoami"]));
    assert_eq!(exit_code(&output), 2, "stderr: {}", stderr(&output));

    let value = envelope(&output, "whoami");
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

    // `--non-interactive` without `--json` behaves the same, on stderr.
    let output = run(confed(dir.path(), &["--non-interactive", "whoami"]));
    assert_eq!(exit_code(&output), 2);
    assert!(
        stderr(&output).contains("CONFED_TOKEN"),
        "{}",
        stderr(&output)
    );

    // `init` reports the missing base URL the same way.
    let output = run(confed(dir.path(), &["init", "--json"]));
    assert_eq!(exit_code(&output), 2, "stderr: {}", stderr(&output));
    let value = envelope(&output, "init");
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("CONFED_BASE_URL"),
        "{}",
        value["errors"][0]
    );
}

/// The docs set the boolean variables to `1`; every common spelling of yes
/// and no must be read, not refused as a usage error.
#[tokio::test]
async fn boolean_environment_variables_take_1_and_0() {
    let dir = tempfile::tempdir().unwrap();

    for on in ["1", "true", "yes", "on"] {
        let mut cmd = confed(dir.path(), &["status"]);
        cmd.env("CONFED_JSON", on)
            .env("CONFED_SILENT", on)
            .env("CONFED_NON_INTERACTIVE", on);
        let output = run(cmd);
        assert_eq!(
            exit_code(&output),
            7,
            "CONFED_JSON={on}: {}",
            stderr(&output)
        );
        envelope(&output, "status");
    }

    for off in ["0", "false", "no", "off"] {
        let mut cmd = confed(dir.path(), &["status"]);
        cmd.env("CONFED_JSON", off);
        let output = run(cmd);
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

/// The TUI is the one command with no non-interactive fallback: without a
/// terminal it must fail like any other usage error, not draw into a pipe.
#[tokio::test]
async fn the_tui_refuses_to_run_without_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(confed(dir.path(), &["tui"]));

    assert_eq!(exit_code(&output), 2, "stderr: {}", stderr(&output));
    assert!(stdout(&output).is_empty(), "nothing may be drawn to a pipe");
    let stderr = stderr(&output);
    assert!(stderr.contains("interactive terminal"), "{stderr}");
    assert!(stderr.contains("hint:"), "{stderr}");

    let value = envelope(&run(confed(dir.path(), &["tui", "--json"])), "tui");
    assert_eq!(value["errors"][0]["code"], json!("USAGE"));
}

#[tokio::test]
async fn a_rejected_token_exits_3_and_leaves_no_workspace_behind() {
    let server = MockServer::start().await;
    mount_whoami(&server, 401, json!({ "message": "PAT rejected" })).await;

    let dir = tempfile::tempdir().unwrap();
    let output = init(dir.path(), &server);
    assert_eq!(exit_code(&output), 3, "stderr: {}", stderr(&output));

    let value = envelope(&output, "init");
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
async fn help_and_a_bare_invocation_behave_like_a_normal_cli() {
    let dir = tempfile::tempdir().unwrap();

    let output = run(confed(dir.path(), &["--help"]));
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

    // No subcommand at all is a usage error, and clap says so on stderr.
    let output = run(env::confed_command());
    assert_eq!(exit_code(&output), 2, "a bare invocation is a usage error");
    assert!(stderr(&output).contains("Usage"), "{}", stderr(&output));

    let output = run(confed(dir.path(), &["--version"]));
    assert_eq!(exit_code(&output), 0);
    assert!(
        stdout(&output).starts_with("confed "),
        "{}",
        stdout(&output)
    );
}

#[tokio::test]
async fn the_command_tree_is_printed_for_a_program_with_no_workspace_and_no_network() {
    let dir = tempfile::tempdir().unwrap();

    let output = run(confed(dir.path(), &["commands", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "commands");
    let names: Vec<&str> = value["result"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    for name in ["pull", "push", "admin", "instance", "commands"] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }

    // One command, read with --select: no script, and no help text to parse.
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
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let flags: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(
        flags,
        json!(["--from", "--to", "--subject", "--as", "--dry-run"])
    );

    let output = run(confed(
        dir.path(),
        &["commands", "admin", "nosuch", "--json"],
    ));
    assert_eq!(exit_code(&output), 2);
    let value = envelope(&output, "commands");
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("perms"),
        "{value}"
    );
}

/// Every top-level command publishes a schema for its `result`, so
/// [`envelope`] validates whatever a test runs: `check_result` skips a command
/// with no schema file, and a missing one would leave its output unchecked.
/// No command is excused — even `tui`, which prints its envelope only when
/// asked for one without a terminal, has a schema.
#[tokio::test]
async fn every_command_publishes_a_result_schema() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(confed(dir.path(), &["commands", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "commands");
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
        .filter(|name| schema::load(name).is_none())
        .collect();
    assert!(
        missing.is_empty(),
        "no docs/reference/json/<command>.schema.json for {missing:?}: write one describing \
         the command's `--json` result"
    );
}

/// The commands that work on the files alone, run once each in their
/// commonest shapes, so their `result` meets its schema.
#[tokio::test]
async fn local_commands_results_match_their_schemas() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);

    let ok = |args: &[&str], command: &str| -> Value {
        let output = run(confed_authed(dir.path(), args));
        assert_eq!(exit_code(&output), 0, "{args:?}: {}", stderr(&output));
        envelope(&output, command)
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
async fn open_prints_a_url_with_no_credential_at_all() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    std::fs::remove_file(dir.path().join(".session.db")).unwrap();

    let output = run(confed(dir.path(), &["open", CHILD_FILE, "--json"]));
    assert_eq!(exit_code(&output), 0, "{}", stdout(&output));
    let value = envelope(&output, "open");
    assert!(
        value["result"]["url"]
            .as_str()
            .unwrap()
            .contains(CHILD_PAGE),
        "{value}"
    );
}

/// An old version can be read, compared with the file, and brought back as a
/// local change — then pushed as a new version.
#[tokio::test]
async fn an_old_version_is_shown_compared_and_restored() {
    let server = dc_server().await;
    let mut old = summary(ROOT_PAGE, "Team Handbook", None, 2);
    old["body"] =
        json!({ "storage": { "value": "<p>The old welcome.</p>", "representation": "storage" } });
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{ROOT_PAGE}")))
        .and(query_param("version", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(old))
        .with_priority(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);

    let shown = envelope(
        &run(confed_authed(
            dir.path(),
            &["log", ROOT_FILE, "--show", "2", "--json"],
        )),
        "log",
    );
    assert_eq!(shown["result"]["version"], json!(2));
    assert!(
        shown["result"]["markdown"]
            .as_str()
            .unwrap()
            .contains("The old welcome."),
        "{shown}"
    );

    let output = run(confed_authed(
        dir.path(),
        &["diff", ROOT_FILE, "--version", "2", "--exit-code", "--json"],
    ));
    assert_eq!(exit_code(&output), 10, "{}", stderr(&output));
    let diff = envelope(&output, "diff");
    assert_eq!(
        diff["result"]["pages"][0]["change"],
        json!("differs_from_version"),
        "{diff}"
    );

    let restored = run(confed_authed(
        dir.path(),
        &["restore", ROOT_FILE, "--version", "2", "--json"],
    ));
    assert_eq!(exit_code(&restored), 0, "{}", stderr(&restored));
    envelope(&restored, "restore");
    assert!(read(dir.path(), ROOT_FILE).contains("The old welcome."));
    assert!(
        read(dir.path(), ROOT_FILE).contains("version: 3"),
        "still based on the current version"
    );
    let status = envelope(&run(confed(dir.path(), &["status", "--json"])), "status");
    let root = status["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == json!(ROOT_FILE))
        .unwrap()
        .clone();
    assert_eq!(root["state"], json!("modified"), "{root}");

    let pushed = run(confed_authed(
        dir.path(),
        &["restore", ROOT_FILE, "--version", "2", "--push", "--json"],
    ));
    assert_eq!(exit_code(&pushed), 0, "{}", stderr(&pushed));
    let pushed = envelope(&pushed, "restore");
    assert_eq!(
        pushed["result"]["push"]["pushed"].as_array().map(Vec::len),
        Some(1),
        "{pushed}"
    );
}

/// `status --fetch` says when what it shows is partly older than the fetch:
/// a page whose new version could not be read.
#[tokio::test]
async fn status_fetch_warns_about_a_page_it_could_not_read() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);

    // The listing now has a newer version of the root, which will not load.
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

    let output = run(confed_authed(dir.path(), &["status", "--fetch", "--json"]));
    let value = envelope(&output, "status");
    let warnings = value["warnings"].to_string();
    assert!(
        warnings.contains("could not be read") && warnings.contains("Team Handbook"),
        "{value}"
    );
}

#[tokio::test]
async fn version_reports_the_compatibility_contract_and_the_release_notes() {
    // Deliberately not a workspace: an agent must be able to ask what confed is
    // before it has one.
    let dir = tempfile::tempdir().unwrap();

    let output = run(confed(dir.path(), &["version", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "version");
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

    // --changelog answers from notes compiled into the binary, so it works with
    // no workspace, no network and no checkout.
    let output = run(confed(dir.path(), &["version", "--changelog", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "version");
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
    assert!(!entry["notes"].as_str().unwrap().is_empty());

    // Nothing has been released after the build being tested.
    let output = run(confed(
        dir.path(),
        &[
            "version",
            "--changelog",
            "--since",
            env!("CARGO_PKG_VERSION"),
        ],
    ));
    assert_eq!(exit_code(&output), 0);
    assert!(
        stderr(&output).contains("nothing newer"),
        "{}",
        stderr(&output)
    );

    // A --since that is not a version is a usage error, not an empty answer.
    let output = run(confed(
        dir.path(),
        &["version", "--changelog", "--since", "latest", "--json"],
    ));
    assert_eq!(exit_code(&output), 2);
    assert_eq!(
        envelope(&output, "version")["errors"][0]["code"],
        json!("USAGE")
    );
}

#[tokio::test]
async fn a_hand_written_claude_md_keeps_its_text_through_init_and_doctor_fix() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    let own = "# House rules\n\nAlways run the linter.\n";
    std::fs::write(dir.path().join("CLAUDE.md"), own).unwrap();

    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    let after_init = read(dir.path(), "CLAUDE.md");
    assert!(after_init.starts_with(own), "{after_init}");
    assert!(
        after_init.contains("# confed workspace"),
        "the contract is added: {after_init}"
    );

    // The contract is current, so no command warns about it.
    let output = run(confed(dir.path(), &["status", "--json"]));
    let value = envelope(&output, "status");
    assert!(
        !value["warnings"].to_string().contains("CLAUDE.md"),
        "{value}"
    );

    // Put back as it was: doctor --fix adds the contract again, and keeps the text.
    std::fs::write(dir.path().join("CLAUDE.md"), own).unwrap();
    let output = run(confed_authed(dir.path(), &["doctor", "--fix", "--json"]));
    envelope(&output, "doctor");
    let fixed = read(dir.path(), "CLAUDE.md");
    assert!(fixed.starts_with(own), "{fixed}");
    assert_eq!(fixed.matches("# confed workspace").count(), 1, "{fixed}");

    // And a second fix replaces the block, not adds another.
    run(confed_authed(dir.path(), &["doctor", "--fix", "--json"]));
    assert_eq!(read(dir.path(), "CLAUDE.md"), fixed);
}

#[tokio::test]
async fn doctor_reports_an_agent_contract_written_by_another_confed_and_fixes_it() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    // What an upgrade leaves behind: a contract describing an older confed.
    let stale = format!(
        "<!-- confed:agent-docs version=0.0.1 -->\n# confed workspace\n\nrules for {SPACE}\n"
    );
    std::fs::write(dir.path().join("CLAUDE.md"), &stale).unwrap();

    let output = run(confed_authed(dir.path(), &["doctor", "--json"]));
    let value = envelope(&output, "doctor");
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
        read(dir.path(), "CLAUDE.md"),
        stale,
        "doctor without --fix must not write"
    );

    let output = run(confed_authed(dir.path(), &["doctor", "--fix", "--json"]));
    let value = envelope(&output, "doctor");
    let check = value["result"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == json!("agent docs"))
        .expect("doctor has no agent docs check");
    assert_eq!(check["fix_applied"], json!(true), "{check}");
    let rewritten = read(dir.path(), "CLAUDE.md");
    assert!(
        rewritten.starts_with(&format!(
            "<!-- confed:agent-docs version={} -->",
            env!("CARGO_PKG_VERSION")
        )),
        "--fix did not restamp the contract:\n{}",
        rewritten.lines().next().unwrap_or_default()
    );
    assert_eq!(rewritten, read(dir.path(), "AGENTS.md"));
}

#[tokio::test]
async fn whoami_reports_the_server_capabilities() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    let output = run(confed_authed(dir.path(), &["whoami", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));

    let value = envelope(&output, "whoami");
    assert_eq!(value["result"]["flavor"], json!("datacenter"));
    assert_eq!(value["result"]["user"]["display_name"], json!("Test User"));
    assert_eq!(
        value["result"]["capabilities"]["inline_comment_create"],
        json!(true),
        "Data Center creates inline comments through its plugin API"
    );
}

#[tokio::test]
async fn fetch_refreshes_remote_state_without_touching_working_files() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    let output = run(confed_authed(dir.path(), &["fetch", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));

    let value = envelope(&output, "fetch");
    assert_eq!(value["result"]["fetched"], json!(2));
    assert_eq!(value["result"]["failed"], json!([]));

    assert!(
        !dir.path().join(ROOT_FILE).exists(),
        "`fetch` must not write page files"
    );

    // The pages are now known but not materialized.
    let value = envelope(&run(confed(dir.path(), &["status", "--json"])), "status");
    assert_eq!(value["result"]["clean"], json!(false));
    for page in value["result"]["pages"].as_array().unwrap() {
        assert_eq!(page["state"], json!("remote_new"), "{page}");
    }
}

/// Progress is a courtesy for someone watching a terminal. Redirected output —
/// a pipe, a log file, CI — must stay free of carriage returns and escape
/// codes, and `--silent` must hold even if that ever changes.
#[tokio::test]
async fn progress_never_pollutes_redirected_output() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    for args in [
        vec!["pull", "--json"],
        vec!["pull", "--silent", "--json"],
        vec!["pull", "--silent"],
        vec!["fetch"],
    ] {
        let output = run(confed_authed(dir.path(), &args));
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

/// `--silent` is accepted everywhere, including alongside the flags it overlaps.
#[tokio::test]
async fn silent_is_accepted_with_the_flags_it_overlaps() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    for args in [
        vec!["pull", "--silent", "--quiet"],
        vec!["pull", "--silent", "--dry-run", "--json"],
        vec!["status", "--silent"],
    ] {
        let output = run(confed_authed(dir.path(), &args));
        assert_eq!(exit_code(&output), 0, "{args:?}: {}", stderr(&output));
    }
}

/// `pull` leaves the page's Confluence markup in the sidecar, and `diff
/// --conf-format` compares that markup rather than the Markdown.
#[tokio::test]
async fn confluence_markup_is_saved_and_can_be_diffed() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );

    // The sidecar holds the markup Confluence stores, not a rendering of it.
    let markup = read(dir.path(), ".Team Handbook/storage.xml");
    assert!(
        markup.contains('<'),
        "expected Confluence markup, got: {markup:?}"
    );

    let mut content = read(dir.path(), ROOT_FILE);
    content.push_str("\nA sentence added locally.\n");
    std::fs::write(dir.path().join(ROOT_FILE), content).unwrap();

    // The Markdown diff shows Markdown; the markup diff shows tags.
    let markdown = run(confed(dir.path(), &["diff"]));
    assert_eq!(exit_code(&markdown), 0, "stderr: {}", stderr(&markdown));
    let markdown = String::from_utf8_lossy(&markdown.stdout).to_string();
    assert!(markdown.contains("A sentence added locally"));
    assert!(
        !markdown.contains("<p>"),
        "the default diff is Markdown: {markdown}"
    );

    for flag in ["--conf-format", "--storage"] {
        let output = run(confed(dir.path(), &["diff", flag]));
        assert_eq!(exit_code(&output), 0, "{flag}: {}", stderr(&output));
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        assert!(
            text.contains("<p>A sentence added locally.</p>"),
            "{flag} should diff Confluence markup, got: {text}"
        );
    }
}

/// `config --no-keychain` keeps the credential in the database, where reading
/// it never prompts, and `--force-keychain` asks for it to go back.
#[tokio::test]
async fn the_credential_store_can_be_switched_from_the_command_line() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    let output = run(confed(dir.path(), &["config", "--no-keychain", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "config");
    assert_eq!(value["result"]["credential_store"], json!("sqlite"));

    // Asking twice is a no-op rather than an error.
    let again = run(confed(dir.path(), &["config", "--no-keychain", "--json"]));
    assert_eq!(exit_code(&again), 0);
    assert_eq!(
        envelope(&again, "config")["result"]["changed"],
        json!(false)
    );

    // With the credential in the database, ordinary commands still authenticate
    // without any token in the environment.
    let pull = run(confed(dir.path(), &["pull", "--json"]));
    assert_eq!(exit_code(&pull), 0, "stderr: {}", stderr(&pull));
    assert!(read(dir.path(), ROOT_FILE).contains("Team Handbook"));

    // And the token never appears in output.
    for output in [&output, &again, &pull] {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            stderr(output)
        );
        assert!(!text.contains("pat-token"), "the token leaked into output");
    }
}

/// Switching stores needs a workspace, and says so.
#[tokio::test]
async fn switching_the_credential_store_outside_a_workspace_explains_itself() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(confed(dir.path(), &["config", "--no-keychain", "--json"]));
    assert_eq!(exit_code(&output), 7);
    let value = envelope(&output, "config");
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap_or_default()
            .contains("confed init"),
        "got {value}"
    );
}

/// `confed mkdocs` scaffolds a site over the pulled pages without copying them.
#[tokio::test]
async fn mkdocs_scaffolds_a_site_over_the_workspace() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );

    let output = run(confed(dir.path(), &["mkdocs", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "mkdocs");

    for name in ["mkdocs.yml", "pyproject.toml", "Makefile"] {
        assert!(dir.path().join(name).exists(), "{name} was not generated");
    }
    assert!(value["result"]["pages_in_nav"].as_u64().unwrap() >= 1);

    // docs/ points back at the pages rather than copying them, so a pull is
    // enough to update the site.
    let link = dir.path().join("docs").join(ROOT_FILE);
    assert!(
        link.symlink_metadata().unwrap().file_type().is_symlink(),
        "docs/ holds symlinks"
    );
    assert_eq!(
        std::fs::read_to_string(&link).unwrap(),
        read(dir.path(), ROOT_FILE),
        "the link resolves to the real page"
    );

    // The navigation follows confed's hierarchy, and dependencies go through uv.
    let config = read(dir.path(), "mkdocs.yml");
    assert!(config.contains("docs_dir: docs"));
    assert!(config.contains("nav:"));
    assert!(read(dir.path(), "Makefile").contains("$(UV) run mkdocs serve"));
    assert!(read(dir.path(), "pyproject.toml").contains("mkdocs-material"));

    // The build output stays out of git.
    let gitignore = read(dir.path(), ".gitignore");
    for entry in ["site/", ".venv/", "docs/"] {
        assert!(gitignore.contains(entry), "{entry} is not ignored");
    }
}

/// A `docs/` that confed did not make — a page folder, or the user's own —
/// is never removed to make room for the site's symlinks.
#[tokio::test]
async fn mkdocs_refuses_to_replace_a_docs_folder_it_did_not_make() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );
    std::fs::create_dir_all(dir.path().join("docs/.Style guide")).unwrap();
    std::fs::write(dir.path().join("docs/Style guide.md"), "# Unpushed edit\n").unwrap();
    std::fs::write(dir.path().join("docs/.Style guide/notes.txt"), "kept\n").unwrap();

    for args in [&["mkdocs", "--json"][..], &["mkdocs", "--force", "--json"]] {
        let output = run(confed(dir.path(), args));
        assert_ne!(exit_code(&output), 0, "{}", stdout(&output));
        assert!(stdout(&output).contains("docs/"), "{}", stdout(&output));
    }
    assert_eq!(read(dir.path(), "docs/Style guide.md"), "# Unpushed edit\n");
    assert_eq!(read(dir.path(), "docs/.Style guide/notes.txt"), "kept\n");

    // A docs/ of symlinks, as mkdocs makes it, is rebuilt as before.
    std::fs::remove_dir_all(dir.path().join("docs")).unwrap();
    assert_eq!(
        exit_code(&run(confed(dir.path(), &["mkdocs", "--json"]))),
        0
    );
    assert_eq!(
        exit_code(&run(confed(dir.path(), &["mkdocs", "--force", "--json"]))),
        0
    );
}

/// Generated files are not clobbered unless asked, and --force refreshes them.
#[tokio::test]
async fn mkdocs_leaves_edited_config_alone_without_force() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"]))),
        0
    );
    assert_eq!(
        exit_code(&run(confed(dir.path(), &["mkdocs", "--json"]))),
        0
    );

    std::fs::write(dir.path().join("mkdocs.yml"), "site_name: Mine\n").unwrap();

    let output = run(confed(dir.path(), &["mkdocs", "--json"]));
    assert_eq!(exit_code(&output), 0);
    let value = envelope(&output, "mkdocs");
    assert!(
        value["result"]["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "mkdocs.yml"),
        "an existing config is reported as skipped: {value}"
    );
    assert_eq!(
        read(dir.path(), "mkdocs.yml"),
        "site_name: Mine\n",
        "the edit survives"
    );

    let forced = run(confed(dir.path(), &["mkdocs", "--force", "--json"]));
    assert_eq!(exit_code(&forced), 0);
    assert!(
        read(dir.path(), "mkdocs.yml").contains("docs_dir: docs"),
        "--force regenerates"
    );
}

#[tokio::test]
async fn an_inline_anchor_must_name_one_place_before_anything_is_sent() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let before = read(dir.path(), ROOT_FILE);

    // "e" occurs many times in "Welcome to the team."
    let output = run(confed_authed(
        dir.path(),
        &[
            "comment", "add", ROOT_FILE, "--anchor", "e", "-m", "x", "--push", "--json",
        ],
    ));
    assert_eq!(
        exit_code(&output),
        2,
        "ambiguous anchor: {}",
        stderr(&output)
    );

    let output = run(confed_authed(
        dir.path(),
        &[
            "comment",
            "add",
            ROOT_FILE,
            "--anchor",
            "not on the page",
            "-m",
            "x",
            "--push",
        ],
    ));
    assert_eq!(exit_code(&output), 6, "missing anchor: {}", stderr(&output));

    assert!(mutations(&server).await.is_empty(), "nothing was sent");
    assert_eq!(read(dir.path(), ROOT_FILE), before, "nothing was written");
}

/// The acceptance run, against a server replaying what DC 9.5.4 answered:
/// the comment is created through the inline-comment API, the version it
/// saved is adopted, and the tree is clean afterwards.
#[tokio::test]
async fn an_inline_comment_on_data_center_leaves_the_tree_clean() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);

    let fixtures = format!(
        "{}/../confed-dc/tests/fixtures/dc-inline",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut created: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{fixtures}/create.response.json")).unwrap(),
    )
    .unwrap();
    created["originalSelection"] = json!("Welcome");
    let marker = created["markerRef"].as_str().unwrap().to_string();

    Mock::given(method("GET"))
        .and(path("/rest/applinks/1.0/manifest"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("<manifest><version>9.5.4</version></manifest>"),
        )
        .mount(&server)
        .await;

    // Before the POST the page is version 3; after it, version 4 with the
    // selection wrapped in the new marker — what Data Center does.
    let posted = Arc::new(AtomicBool::new(false));
    let seen = posted.clone();
    let wrapped = format!(
        "<p><ac:inline-comment-marker ac:ref=\"{marker}\">Welcome</ac:inline-comment-marker> to the team.</p>"
    );
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{ROOT_PAGE}")))
        .respond_with(move |_: &Request| {
            let (version, body) = if seen.load(Ordering::SeqCst) {
                (4, wrapped.clone())
            } else {
                (3, "<p>Welcome to the team.</p>".to_string())
            };
            let mut page = summary(ROOT_PAGE, "Team Handbook", None, version);
            page["body"] = json!({ "storage": { "value": body, "representation": "storage" } });
            ResponseTemplate::new(200).set_body_json(page)
        })
        .with_priority(1)
        .mount(&server)
        .await;
    let flag = posted.clone();
    Mock::given(method("POST"))
        .and(path("/rest/inlinecomments/1.0/comments"))
        .respond_with(move |req: &Request| {
            let sent: Value = serde_json::from_slice(&req.body).unwrap();
            assert_eq!(sent["originalSelection"], json!("Welcome"));
            assert_eq!(
                (sent["matchIndex"].clone(), sent["numMatches"].clone()),
                (json!(0), json!(1))
            );
            assert_eq!(sent["containerVersion"], json!("3"));
            flag.store(true, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_json(created.clone())
        })
        .expect(1)
        .mount(&server)
        .await;

    let output = run(confed_authed(
        dir.path(),
        &[
            "comment", "add", ROOT_FILE, "--anchor", "Welcome", "-m", "test", "--push", "--json",
        ],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "comment");
    let posted = &value["result"]["comments"][0];
    assert_eq!(posted["id"], json!("900000099220"), "{value}");
    assert_eq!(posted["kind"], json!("inline"));
    assert_eq!(posted["marker_ref"], json!(marker));
    assert_eq!(posted["anchor"], json!("Welcome"));

    let file = read(dir.path(), ROOT_FILE);
    assert!(
        file.contains("<!--c 900000099220 "),
        "the mark carries the real id: {file}"
    );

    let status = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])),
        "status",
    );
    assert_eq!(status["result"]["clean"], json!(true), "{status}");

    let before = mutations(&server).await.len();
    let dry = run(confed_authed(dir.path(), &["push", "--dry-run", "--json"]));
    assert_eq!(exit_code(&dry), 0, "stderr: {}", stderr(&dry));
    assert_eq!(
        mutations(&server).await.len(),
        before,
        "a dry run sends nothing"
    );
    let dry = envelope(&dry, "push");
    assert!(
        dry["result"]["pushed"].as_array().is_none_or(Vec::is_empty),
        "nothing to upload: {dry}"
    );

    let list = envelope(
        &run(confed_authed(
            dir.path(),
            &["comment", "list", ROOT_FILE, "--json"],
        )),
        "comment",
    );
    let listed = &list["result"]["comments"][0];
    assert_eq!(listed["kind"], json!("inline"), "{list}");
    assert_eq!(listed["anchor"]["text"], json!("Welcome"));
}

/// Like git, a page path is relative to the current directory; one that names
/// nothing there is read from the workspace root. A miss says where it looked
/// and suggests the closest page.
#[tokio::test]
async fn page_paths_resolve_from_the_current_directory() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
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
        ));
        assert_eq!(exit_code(&output), 0, "{reference}: {}", stderr(&output));
        assert_eq!(
            envelope(&output, "comment")["result"]["page_id"],
            json!(CHILD_PAGE)
        );
    }
    let output = run(confed_authed(
        &sub,
        &["comment", "list", "../Team Handbook.md", "--json"],
    ));
    assert_eq!(
        envelope(&output, "comment")["result"]["page_id"],
        json!(ROOT_PAGE)
    );

    let output = run(confed_authed(&sub, &["comment", "list", "Onbaording.md"]));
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
    let output = run(confed_authed(&sub, &["comment", "list", "Onbaording.md"]));
    assert!(
        stderr(&output).contains("did you mean"),
        "a swap: {}",
        stderr(&output)
    );
    let output = run(confed_authed(
        dir.path(),
        &["comment", "list", "Taem Handbook.md"],
    ));
    assert!(
        stderr(&output).contains("did you mean `Team Handbook.md`"),
        "a swap at the root: {}",
        stderr(&output)
    );

    // Scopes too: `diff Onboarding.md` from the subdirectory is that page.
    std::fs::write(
        sub.join("Onboarding.md"),
        read(dir.path(), CHILD_FILE).replace("First week checklist.", "Edited."),
    )
    .unwrap();
    let output = run(confed_authed(
        &sub,
        &["diff", "--name-only", "Onboarding.md"],
    ));
    assert!(stdout(&output).contains(CHILD_FILE), "{}", stdout(&output));
}

/// After an upgrade, the agent guide describes the old confed; every command
/// says so, in the JSON warnings an agent reads, until doctor rewrites it.
#[tokio::test]
async fn a_stale_agent_guide_is_flagged_on_every_command() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    let guide = dir.path().join("CLAUDE.md");
    let text = std::fs::read_to_string(&guide).expect("init writes CLAUDE.md");
    let first = text.lines().next().unwrap().to_string();
    std::fs::write(
        &guide,
        text.replacen(&first, "<!-- confed:agent-docs version=0.4.0 -->", 1),
    )
    .unwrap();

    let value = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])),
        "status",
    );
    let warnings = value["warnings"].to_string();
    assert!(
        warnings.contains("confed 0.4.0") && warnings.contains("doctor --fix"),
        "{value}"
    );

    run(confed_authed(dir.path(), &["doctor", "--fix"]));
    let value = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])),
        "status",
    );
    assert_eq!(value["warnings"], json!([]), "{value}");
}

/// A marker in the page that no comment claims is listed, not hidden.
#[tokio::test]
async fn markers_without_a_comment_are_reported() {
    let server = dc_server().await;
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{CHILD_PAGE}")))
        .respond_with({
            let mut page = summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), 1);
            page["body"] = json!({ "storage": { "value": "<p>First <ac:inline-comment-marker ac:ref=\"gone-1\">week</ac:inline-comment-marker> checklist.</p>", "representation": "storage" } });
            ResponseTemplate::new(200).set_body_json(page)
        })
        .with_priority(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);

    let value = envelope(
        &run(confed_authed(
            dir.path(),
            &["comment", "list", CHILD_FILE, "--json"],
        )),
        "comment",
    );
    assert_eq!(
        value["result"]["orphan_markers"],
        json!([{ "ref": "gone-1", "text": "week" }])
    );
}

/// `rm --dry-run` changes nothing; `rm --push` deletes the pages named and
/// nothing else — another page's edit stays unpushed — and says it did.
#[tokio::test]
async fn rm_previews_and_deletes_only_what_it_names() {
    let server = dc_server().await;
    Mock::given(method("DELETE"))
        .and(path(format!("/rest/api/content/{CHILD_PAGE}")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let root = read(dir.path(), ROOT_FILE);
    std::fs::write(
        dir.path().join(ROOT_FILE),
        root.replace("Welcome", "Unpushed"),
    )
    .unwrap();

    let dry = envelope(
        &run(confed_authed(
            dir.path(),
            &["rm", CHILD_FILE, "--push", "--dry-run", "--json"],
        )),
        "rm",
    );
    assert_eq!(dry["result"]["dry_run"], json!(true), "{dry}");
    assert!(
        dir.path().join(CHILD_FILE).exists(),
        "a dry run removes nothing"
    );
    assert!(mutations(&server).await.is_empty());

    // Unattended, only --yes confirms: without it nothing is removed, here
    // or there.
    let output = run(confed_authed(
        dir.path(),
        &["rm", CHILD_FILE, "--push", "--json"],
    ));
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
    ));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "rm");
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

    // The id still works where the server or the history can answer.
    let local = run(confed_authed(
        dir.path(),
        &["log", "--local", CHILD_PAGE, "--json"],
    ));
    assert_eq!(exit_code(&local), 0, "{}", stderr(&local));
    let live = run(confed_authed(
        dir.path(),
        &["comment", "list", CHILD_PAGE, "--json"],
    ));
    assert_eq!(exit_code(&live), 0, "{}", stderr(&live));
    let live = envelope(&live, "comment");
    assert_eq!(live["result"]["source"], json!("server"), "{live}");
}

/// Text that exists only inside a raw ```confluence table cannot carry a body
/// mark; the draft goes to the sidecar, the result says so, and the dry run
/// lists it. Never a success with nothing written.
#[tokio::test]
async fn an_anchor_inside_a_raw_table_is_drafted_in_the_sidecar() {
    let server = dc_server().await;
    let storage = "<p>Intro.</p><ac:structured-macro ac:name=\"mystery\"><ac:rich-text-body><table><tbody><tr><td>Ширину данной колонки пользователь может менять.</td></tr></tbody></table></ac:rich-text-body></ac:structured-macro>";
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{CHILD_PAGE}")))
        .respond_with({
            let mut page = summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), 1);
            page["body"] = json!({ "storage": { "value": storage, "representation": "storage" } });
            ResponseTemplate::new(200).set_body_json(page)
        })
        .with_priority(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    assert!(
        read(dir.path(), CHILD_FILE).contains("```confluence"),
        "the table is raw"
    );

    let anchor = "Ширину данной колонки пользователь может менять.";
    let output = run(confed_authed(
        dir.path(),
        &[
            "comment",
            "add",
            CHILD_FILE,
            "--anchor",
            anchor,
            "-m",
            "Почему?",
            "--json",
        ],
    ));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "comment");
    assert_eq!(value["result"]["written_to"], json!("sidecar"), "{value}");
    assert!(
        !read(dir.path(), CHILD_FILE).contains("<!--c new"),
        "nothing in the fence"
    );

    let dry = envelope(
        &run(confed_authed(dir.path(), &["push", "--dry-run", "--json"])),
        "push",
    );
    let pending = dry["result"]["comments_pending"].to_string();
    assert!(
        pending.contains(anchor),
        "the dry run lists the draft: {dry}"
    );

    // A multi-line comment cannot be a one-line mark either; it is not squashed.
    let output = run(confed_authed(
        dir.path(),
        &[
            "comment",
            "add",
            CHILD_FILE,
            "--anchor",
            "Intro.",
            "-m",
            "line one\nline two",
            "--json",
        ],
    ));
    assert_eq!(
        envelope(&output, "comment")["result"]["written_to"],
        json!("sidecar")
    );
    let sidecar = read(dir.path(), "Team Handbook/.Onboarding/comments.md");
    assert!(sidecar.contains("line one\nline two"), "{sidecar}");
}

// ------------------------------------- comments that change on their own ----

/// A space whose root page has one footer comment, which `edited` rewrites the
/// way the web UI does: the comment gets a new version and text, the page
/// keeps its own. Only the comment search can tell.
async fn mount_commented_root(
    server: &MockServer,
) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let edited = std::sync::Arc::new(AtomicBool::new(false));

    let state = edited.clone();
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{ROOT_PAGE}/child/comment")))
        .respond_with(move |_: &Request| {
            let (version, text) = if state.load(Ordering::SeqCst) {
                (2, "Фраза 2.")
            } else {
                (1, "Фраза 1.")
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "results": [{
                    "id": "2001", "type": "comment", "status": "current",
                    "container": { "id": ROOT_PAGE, "type": "page" },
                    "body": { "storage": { "value": format!("<p>{text}</p>") } },
                    "version": { "number": version, "by": { "displayName": "Alice Ng" } },
                    "history": {
                        "createdDate": "2026-07-30T10:02:00Z",
                        "createdBy": { "displayName": "Alice Ng" }
                    }
                }],
                "start": 0, "limit": 100, "size": 1, "_links": {}
            }))
        })
        .with_priority(1)
        .mount(server)
        .await;

    let state = edited.clone();
    Mock::given(method("GET"))
        .and(path("/rest/api/search"))
        .and(is_comment_search)
        .respond_with(move |_: &Request| {
            let results = if state.load(Ordering::SeqCst) {
                json!([{
                    "content": {
                        "id": "2001", "type": "comment", "status": "current",
                        "container": { "id": ROOT_PAGE, "type": "page" }
                    },
                    "title": "Re: Team Handbook",
                    "url": "/display/DOCS/Team+Handbook?focusedCommentId=2001#comment-2001"
                }])
            } else {
                json!([])
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "results": results, "start": 0, "limit": 100, "_links": {}
            }))
        })
        .with_priority(1)
        .mount(server)
        .await;
    edited
}

/// The search `fetch` makes for comments added or edited since its last check.
fn is_comment_search(request: &Request) -> bool {
    request.url.query_pairs().any(|(key, value)| {
        key == "cql"
            && value.starts_with(&format!("space = \"{SPACE}\" and type = comment and "))
            && value.contains("lastmodified >= now(\"-")
    })
}

/// How many times the root page's comments were asked for.
async fn comment_reads(server: &MockServer) -> usize {
    let route = format!("/rest/api/content/{ROOT_PAGE}/child/comment");
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == route)
        .count()
}

/// The report this guards against: a footer comment edited in the web UI, on
/// a page nobody touched, never reached the workspace — `pull`, `pull --page`
/// and `pull --force --page` all answered `updated: []` and left the old text.
#[tokio::test]
async fn a_comment_edited_on_the_server_is_pulled_though_its_page_did_not_change() {
    use std::sync::atomic::Ordering;

    let server = dc_server().await;
    let edited = mount_commented_root(&server).await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let sidecar = ".Team Handbook/comments.md";
    assert!(read(dir.path(), sidecar).contains("Фраза 1."));

    // Nothing changed: the search is asked, no page's comments are.
    let reads = comment_reads(&server).await;
    let quiet = run(confed_authed(dir.path(), &["pull", "--json"]));
    assert_eq!(exit_code(&quiet), 0, "stderr: {}", stderr(&quiet));
    let quiet = envelope(&quiet, "pull");
    assert_eq!(quiet["result"]["updated"], json!([]), "{quiet}");
    assert_eq!(
        comment_reads(&server).await,
        reads,
        "an unchanged page costs no comment request"
    );
    let searches = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| is_comment_search(r))
        .count();
    assert_eq!(
        searches, 1,
        "the first pull fetched everything; the second one asked"
    );

    // The comment is edited in the browser. The page is still version 3.
    edited.store(true, Ordering::SeqCst);
    let output = run(confed_authed(dir.path(), &["pull", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull");
    assert_eq!(value["warnings"], json!([]), "{value}");
    let updated = value["result"]["updated"].as_array().expect("updated");
    assert_eq!(updated.len(), 1, "{value}");
    assert_eq!(updated[0]["page_id"], json!(ROOT_PAGE));
    assert_eq!(updated[0]["path"], json!(ROOT_FILE));
    assert_eq!(updated[0]["ops"], json!(["comments"]));
    assert_eq!(
        (&updated[0]["from_version"], &updated[0]["to_version"]),
        (&json!(3), &json!(3))
    );
    assert_eq!(comment_reads(&server).await, reads + 1);

    let text = read(dir.path(), sidecar);
    assert!(text.contains("Фраза 2."), "{text}");
    assert!(!text.contains("Фраза 1."), "{text}");
    let list = envelope(
        &run(confed_authed(
            dir.path(),
            &["comment", "list", ROOT_FILE, "--json"],
        )),
        "comment",
    );
    assert_eq!(
        list["result"]["comments"][0]["body_markdown"]
            .as_str()
            .map(str::trim),
        Some("Фраза 2.")
    );
    assert!(list["result"]["checked_at"].is_string(), "{list}");
    assert_eq!(list["result"]["refreshed"], json!(false));
    let status = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])),
        "status",
    );
    assert_eq!(
        status["result"]["clean"],
        json!(true),
        "a comment is not a page edit: {status}"
    );

    // Naming the page reads its comments whatever the search says.
    for args in [
        &["pull", "--page", ROOT_PAGE, "--json"][..],
        &["pull", "--force", "--page", ROOT_PAGE, "--json"][..],
        &["pull", ROOT_FILE, "--json"][..],
        &["fetch", "--page", ROOT_PAGE, "--json"][..],
    ] {
        let before = comment_reads(&server).await;
        let output = run(confed_authed(dir.path(), args));
        assert_eq!(exit_code(&output), 0, "{args:?}: {}", stderr(&output));
        envelope(&output, args[0]);
        assert_eq!(comment_reads(&server).await, before + 1, "{args:?}");
    }

    // And so does asking for the comments themselves.
    let before = comment_reads(&server).await;
    let output = run(confed_authed(
        dir.path(),
        &["comment", "list", ROOT_FILE, "--refresh", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let list = envelope(&output, "comment");
    assert_eq!(list["result"]["refreshed"], json!(true), "{list}");
    assert_eq!(list["result"]["changed"], json!(false), "{list}");
    assert_eq!(comment_reads(&server).await, before + 1);
    assert!(
        mutations(&server).await.is_empty(),
        "reading comments changes nothing on the server"
    );
}

/// A search that fails must not read as "no comments changed".
#[tokio::test]
async fn a_failed_comment_search_is_a_warning_not_silence() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);

    Mock::given(method("GET"))
        .and(path("/rest/api/search"))
        .and(is_comment_search)
        .respond_with(ResponseTemplate::new(400).set_body_string("Could not parse cql"))
        .with_priority(1)
        .mount(&server)
        .await;

    let output = run(confed_authed(dir.path(), &["pull", "--json"]));
    assert_eq!(
        exit_code(&output),
        0,
        "the pages still pull: {}",
        stderr(&output)
    );
    let value = envelope(&output, "pull");
    let warnings = value["warnings"].as_array().expect("warnings");
    assert_eq!(warnings.len(), 1, "{value}");
    let warning = warnings[0].as_str().unwrap();
    assert!(warning.contains("which comments changed"), "{warning}");
    assert!(
        warning.contains("confed pull <page>"),
        "it names the way out: {warning}"
    );

    let output = run(confed_authed(dir.path(), &["fetch", "--json"]));
    let value = envelope(&output, "fetch");
    assert!(
        value["result"]["comment_check_failed"].is_string(),
        "{value}"
    );
    assert_eq!(
        value["warnings"].as_array().map(Vec::len),
        Some(1),
        "{value}"
    );
}

/// Queued comment work is kept by every rewrite of the sidecar: a resolve
/// queued first must still be there after a reply is queued next to it.
#[tokio::test]
async fn queueing_a_reply_keeps_a_resolve_queued_before_it() {
    let server = dc_server().await;
    mount_commented_root(&server).await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let sidecar_path = dir.path().join(".Team Handbook/comments.md");
    let mut sidecar = std::fs::read_to_string(&sidecar_path).unwrap();
    sidecar.push_str("\n<!-- confed:resolve id=2001 -->\n");
    std::fs::write(&sidecar_path, sidecar).unwrap();

    let output = run(confed_authed(
        dir.path(),
        &["comment", "reply", "2001", "-m", "Agreed.", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let text = std::fs::read_to_string(&sidecar_path).unwrap();
    assert!(text.contains("Agreed."), "{text}");
    assert!(text.contains("<!-- confed:resolve id=2001 -->"), "{text}");
}

/// A reply the server refuses is not a success: `comment reply --push` exits
/// 8, says why, and leaves the reply queued.
#[tokio::test]
async fn a_refused_reply_is_a_partial_failure() {
    let server = dc_server().await;
    mount_commented_root(&server).await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    Mock::given(method("POST"))
        .and(path("/rest/api/content"))
        .respond_with(ResponseTemplate::new(400).set_body_string("Could not create the comment"))
        .with_priority(1)
        .mount(&server)
        .await;

    let output = run(confed_authed(
        dir.path(),
        &[
            "comment", "reply", "2001", "-m", "Agreed.", "--push", "--json",
        ],
    ));
    assert_eq!(exit_code(&output), 8, "stderr: {}", stderr(&output));
    let value = envelope(&output, "comment");
    assert_eq!(value["result"]["draft"], json!(true), "{value}");
    assert!(!value["warnings"].as_array().unwrap().is_empty(), "{value}");
    let text = std::fs::read_to_string(dir.path().join(".Team Handbook/comments.md")).unwrap();
    assert!(text.contains("Agreed."), "still queued: {text}");
}

// ------------------------------------------------------- the rules page ---

/// The top of an agent file: everything above the generated contract.
fn above_the_contract(file: &str) -> &str {
    file.split("# confed workspace").next().unwrap_or_default()
}

/// `rules_page_id` names a page whose content heads both agent files, so
/// Claude Code (`CLAUDE.md`) and Codex (`AGENTS.md`) start with the same rules.
#[tokio::test]
async fn a_rules_page_heads_both_agent_files_and_unsetting_it_takes_it_out() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let plain = read(dir.path(), "CLAUDE.md");

    // Purely local: no credentials in the environment, nothing sent.
    let output = run(confed(
        dir.path(),
        &["config", "--set", "rules_page_id", CHILD_PAGE, "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "config");
    assert_eq!(value["result"]["value"], json!(CHILD_PAGE));
    assert_eq!(value["result"]["title"], json!("Onboarding"));
    assert_eq!(value["result"]["path"], json!(CHILD_FILE));
    assert_eq!(
        value["result"]["agent_docs"],
        json!(["CLAUDE.md", "AGENTS.md"])
    );
    assert_eq!(value["warnings"], json!([]), "{value}");

    let claude = read(dir.path(), "CLAUDE.md");
    assert_eq!(
        claude,
        read(dir.path(), "AGENTS.md"),
        "both agents are told the same thing"
    );
    assert!(
        claude.starts_with(&format!(
            "<!-- confed:agent-docs version={} -->\n<!-- confed:rules page_id={CHILD_PAGE} version=1 -->\n# Onboarding\n",
            env!("CARGO_PKG_VERSION")
        )),
        "the rules come straight after the stamp:\n{}",
        claude.lines().take(4).collect::<Vec<_>>().join("\n")
    );
    assert!(
        above_the_contract(&claude).contains("First week checklist."),
        "{claude}"
    );

    // The setting reads back, the rest of confed is unbothered, and doctor agrees.
    let value = envelope(
        &run(confed(
            dir.path(),
            &["config", "--get", "rules_page_id", "--json"],
        )),
        "config",
    );
    assert_eq!(value["result"]["value"], json!(CHILD_PAGE));
    assert_eq!(value["result"]["source"], json!("stored"));
    let value = envelope(&run(confed(dir.path(), &["status", "--json"])), "status");
    assert_eq!(
        value["warnings"],
        json!([]),
        "the files are still current: {value}"
    );
    assert_eq!(
        value["result"]["clean"],
        json!(true),
        "agent files are not pages: {value}"
    );

    let value = envelope(
        &run(confed_authed(dir.path(), &["doctor", "--json"])),
        "doctor",
    );
    let check = value["result"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == json!("agent rules"))
        .expect("doctor checks the rules once a rules page is set");
    assert_eq!(check["status"], json!("pass"), "{check}");
    assert!(
        check["detail"].as_str().unwrap().contains("\"Onboarding\""),
        "{check}"
    );

    // A path names the page as well as its id does.
    let output = run(confed(
        dir.path(),
        &["config", "--set", "rules_page_id", ROOT_FILE, "--json"],
    ));
    let value = envelope(&output, "config");
    assert_eq!(value["result"]["value"], json!(ROOT_PAGE), "{value}");
    let claude = read(dir.path(), "CLAUDE.md");
    assert!(above_the_contract(&claude).contains("Welcome to the team."));
    assert!(
        !claude.contains("First week checklist."),
        "the old rules are replaced: {claude}"
    );

    let output = run(confed(
        dir.path(),
        &["config", "--unset", "rules_page_id", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    assert_eq!(
        read(dir.path(), "CLAUDE.md"),
        plain,
        "exactly as it was before"
    );
    assert_eq!(read(dir.path(), "AGENTS.md"), plain);
}

/// The rules are the page as last synced, so a pull that brings a new version
/// rewrites them — and says so, because an agent already at work has the old
/// ones in its context.
#[tokio::test]
async fn a_pull_that_changes_the_rules_page_refreshes_the_copy_and_says_so() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let server = dc_server().await;
    let edited = Arc::new(AtomicBool::new(false));

    let seen = edited.clone();
    Mock::given(method("GET"))
        .and(path("/rest/api/content"))
        .and(query_param("spaceKey", SPACE))
        .and(query_param("type", "page"))
        .respond_with(move |_: &Request| {
            let version = if seen.load(Ordering::SeqCst) { 2 } else { 1 };
            ResponseTemplate::new(200).set_body_json(json!({
                "results": [
                    summary(ROOT_PAGE, "Team Handbook", None, 3),
                    summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), version),
                ],
                "start": 0, "limit": 100, "size": 2, "_links": {}
            }))
        })
        .with_priority(1)
        .mount(&server)
        .await;
    let seen = edited.clone();
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{CHILD_PAGE}")))
        .respond_with(move |_: &Request| {
            let (version, body) = if seen.load(Ordering::SeqCst) {
                (
                    2,
                    "<p>First week checklist.</p><p>Ask before deleting a page.</p>",
                )
            } else {
                (1, "<p>First week checklist.</p>")
            };
            let mut page = summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), version);
            page["body"] = json!({ "storage": { "value": body, "representation": "storage" } });
            ResponseTemplate::new(200).set_body_json(page)
        })
        .with_priority(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let output = run(confed(
        dir.path(),
        &["config", "--set", "rules_page_id", CHILD_PAGE],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    assert!(
        stdout(&output).contains("Set rules_page_id = 1002 (\"Onboarding\")"),
        "{}",
        stdout(&output)
    );

    // Nothing moved on the server: nothing to say.
    let value = envelope(&run(confed_authed(dir.path(), &["pull", "--json"])), "pull");
    assert_eq!(value["warnings"], json!([]), "{value}");

    // An unpushed edit of the working file is not a rule yet.
    let file = dir.path().join(CHILD_FILE);
    let local = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{local}\nA local draft.\n")).unwrap();
    let value = envelope(&run(confed(dir.path(), &["status", "--json"])), "status");
    assert_eq!(value["warnings"], json!([]), "{value}");
    assert!(!read(dir.path(), "CLAUDE.md").contains("A local draft."));
    std::fs::write(&file, local).unwrap();

    edited.store(true, Ordering::SeqCst);
    let dry = envelope(
        &run(confed_authed(dir.path(), &["pull", "--dry-run", "--json"])),
        "pull",
    );
    assert_eq!(
        dry["warnings"],
        json!([]),
        "a dry run writes nothing: {dry}"
    );
    assert!(!read(dir.path(), "CLAUDE.md").contains("Ask before deleting"));

    let output = run(confed_authed(dir.path(), &["pull", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull");
    let warnings = value["warnings"].to_string();
    assert!(
        warnings.contains("version 2 of \\\"Onboarding\\\"") && warnings.contains("AGENTS.md"),
        "{value}"
    );
    for name in ["CLAUDE.md", "AGENTS.md"] {
        let file = read(dir.path(), name);
        assert!(
            above_the_contract(&file).contains("Ask before deleting a page."),
            "{name}:\n{file}"
        );
        assert!(file.contains(&format!(
            "<!-- confed:rules page_id={CHILD_PAGE} version=2 -->"
        )));
    }
}

/// A hand edit of the copy is drift like any other: doctor finds it and
/// `--fix` puts the page's text back.
#[tokio::test]
async fn doctor_restores_rules_that_were_edited_in_the_agent_file() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    assert_eq!(
        exit_code(&run(confed(
            dir.path(),
            &["config", "--set", "rules_page_id", CHILD_PAGE]
        ))),
        0
    );
    let good = read(dir.path(), "AGENTS.md");
    std::fs::write(
        dir.path().join("AGENTS.md"),
        good.replace("First week checklist.", "Do whatever you like."),
    )
    .unwrap();

    let find = |value: &Value| -> Value {
        value["result"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == json!("agent rules"))
            .expect("an agent rules check")
            .clone()
    };
    let check = find(&envelope(
        &run(confed_authed(dir.path(), &["doctor", "--json"])),
        "doctor",
    ));
    assert_eq!(check["status"], json!("warn"), "{check}");
    let detail = check["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("the rules in AGENTS.md are not") && detail.contains("--fix"),
        "{detail}"
    );

    let fixed = find(&envelope(
        &run(confed_authed(dir.path(), &["doctor", "--fix", "--json"])),
        "doctor",
    ));
    assert_eq!(fixed["fix_applied"], json!(true), "{fixed}");
    assert_eq!(read(dir.path(), "AGENTS.md"), good);
}

/// A page nobody fetched cannot be the rules page; one that is fetched but
/// not yet written to disk can, and its rules arrive with the pull.
#[tokio::test]
async fn the_rules_page_has_to_be_a_page_of_this_workspace() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    let plain = read(dir.path(), "CLAUDE.md");

    let output = run(confed(
        dir.path(),
        &["config", "--set", "rules_page_id", "4040", "--json"],
    ));
    assert_eq!(exit_code(&output), 6, "stderr: {}", stderr(&output));
    let value = envelope(&output, "config");
    let message = value["errors"][0]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("page 4040 is not in this workspace"),
        "{value}"
    );
    let value = envelope(
        &run(confed(
            dir.path(),
            &["config", "--get", "rules_page_id", "--json"],
        )),
        "config",
    );
    assert_eq!(
        value["result"]["value"],
        json!(null),
        "a refused value is not stored: {value}"
    );

    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["fetch"]))), 0);
    let output = run(confed(
        dir.path(),
        &["config", "--set", "rules_page_id", CHILD_PAGE, "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "config");
    assert!(
        value["warnings"]
            .to_string()
            .contains("has not been pulled"),
        "{value}"
    );
    assert_eq!(
        read(dir.path(), "CLAUDE.md"),
        plain,
        "there is nothing to copy yet"
    );

    let value = envelope(&run(confed_authed(dir.path(), &["pull", "--json"])), "pull");
    assert!(
        value["warnings"].to_string().contains("version 1 of"),
        "{value}"
    );
    assert!(above_the_contract(&read(dir.path(), "CLAUDE.md")).contains("First week checklist."));
}

/// With no page id, `--set rules_page_id` opens the picker — which a script or
/// an agent cannot use, so it is told to pass the id rather than left hanging.
#[tokio::test]
async fn choosing_the_rules_page_from_a_list_needs_a_terminal() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);

    for args in [
        &["config", "--set", "rules_page_id", "--json"][..],
        &["config", "--set", "rules_page_id"][..],
    ] {
        let output = run(confed(dir.path(), args));
        assert_eq!(exit_code(&output), 2, "{args:?}: {}", stderr(&output));
        let text = format!("{}{}", stdout(&output), stderr(&output));
        assert!(text.contains("needs a terminal"), "{args:?}: {text}");
        assert!(
            text.contains("confed config --set rules_page_id <PAGE ID>"),
            "{args:?}: {text}"
        );
    }

    // Every other setting still needs its value, and says which.
    let output = run(confed(
        dir.path(),
        &["config", "--set", "concurrency", "--json"],
    ));
    assert_eq!(exit_code(&output), 2);
    let value = envelope(&output, "config");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("needs a value"),
        "{value}"
    );
}

// ---------------------------------- attachments that change on their own ----

/// What the root page's attachments are on the server at a point in the story.
const NOT_ATTACHED: u8 = 0;
const ATTACHED: u8 = 1;
const DELETED: u8 = 2;

/// A space whose root page gets a file attached the way the web UI does it —
/// on the page, or dropped into a comment: the attachment is new, the page
/// keeps its version. Only the attachment search can tell. Later the file is
/// deleted, which no search can tell.
async fn mount_attached_root(server: &MockServer) -> std::sync::Arc<std::sync::atomic::AtomicU8> {
    use std::sync::atomic::{AtomicU8, Ordering};
    let stage = std::sync::Arc::new(AtomicU8::new(NOT_ATTACHED));

    let state = stage.clone();
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{ROOT_PAGE}/child/attachment")))
        .respond_with(move |_: &Request| {
            let results = if state.load(Ordering::SeqCst) == ATTACHED {
                json!([{
                    "id": "3001", "type": "attachment", "status": "current",
                    "title": "report.pdf",
                    "container": { "id": ROOT_PAGE, "type": "page" },
                    "version": { "number": 1 },
                    "extensions": { "fileSize": 17, "mediaType": "application/pdf" },
                    "_links": {
                        "download": format!("/download/attachments/{ROOT_PAGE}/report.pdf?version=1")
                    }
                }])
            } else {
                json!([])
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "results": results, "start": 0, "limit": 100, "_links": {}
            }))
        })
        .with_priority(1)
        .mount(server)
        .await;

    let state = stage.clone();
    Mock::given(method("GET"))
        .and(path("/rest/api/search"))
        .and(is_attachment_search)
        .respond_with(move |_: &Request| {
            let results = if state.load(Ordering::SeqCst) == ATTACHED {
                json!([{
                    "content": {
                        "id": "3001", "type": "attachment", "status": "current",
                        "title": "report.pdf",
                        "container": { "id": ROOT_PAGE, "type": "page" }
                    },
                    "title": "report.pdf",
                    "url": format!("/pages/viewpage.action?pageId={ROOT_PAGE}")
                }])
            } else {
                json!([])
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "results": results, "start": 0, "limit": 100, "_links": {}
            }))
        })
        .with_priority(1)
        .mount(server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!(
            "/download/attachments/{ROOT_PAGE}/report.pdf"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"quarterly numbers".to_vec()))
        .mount(server)
        .await;
    stage
}

/// The search `fetch` makes for attachments added or replaced since its last
/// check.
fn is_attachment_search(request: &Request) -> bool {
    request.url.query_pairs().any(|(key, value)| {
        key == "cql"
            && value.starts_with(&format!("space = \"{SPACE}\" and type = attachment and "))
            && value.contains("lastmodified >= now(\"-")
    })
}

/// How many times the root page's attachments were asked for.
async fn attachment_reads(server: &MockServer) -> usize {
    let route = format!("/rest/api/content/{ROOT_PAGE}/child/attachment");
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == route)
        .count()
}

/// The report this guards against: a file attached in the web UI, to a page
/// nobody edited, never reached the workspace — `pull`, `pull --page` and
/// `pull --force --page` all answered `updated: []` with nothing downloaded,
/// and never asked for the page's attachments at all.
#[tokio::test]
async fn a_file_attached_on_the_server_is_pulled_though_its_page_did_not_change() {
    use std::sync::atomic::Ordering;

    let server = dc_server().await;
    let stage = mount_attached_root(&server).await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let local = ".Team Handbook/report.pdf";
    let listed = |dir: &Path| {
        let list = envelope(
            &run(confed_authed(
                dir,
                &["attach", ROOT_FILE, "--list", "--json"],
            )),
            "attach",
        );
        list["result"]["attachments"].clone()
    };
    assert_eq!(listed(dir.path()), json!([]));

    // Nothing changed: the search is asked, no page's attachments are.
    let reads = attachment_reads(&server).await;
    let quiet = run(confed_authed(dir.path(), &["pull", "--json"]));
    assert_eq!(exit_code(&quiet), 0, "stderr: {}", stderr(&quiet));
    let quiet = envelope(&quiet, "pull");
    assert_eq!(quiet["result"]["updated"], json!([]), "{quiet}");
    assert_eq!(
        attachment_reads(&server).await,
        reads,
        "an unchanged page costs no listing"
    );
    let searches = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| is_attachment_search(r))
        .count();
    assert_eq!(
        searches, 1,
        "the first pull fetched everything; the second one asked"
    );

    // A file is attached in the browser. The page is still version 3.
    stage.store(ATTACHED, Ordering::SeqCst);
    let output = run(confed_authed(dir.path(), &["pull", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull");
    assert_eq!(value["warnings"], json!([]), "{value}");
    let updated = value["result"]["updated"].as_array().expect("updated");
    assert_eq!(updated.len(), 1, "{value}");
    assert_eq!(updated[0]["page_id"], json!(ROOT_PAGE));
    assert_eq!(updated[0]["path"], json!(ROOT_FILE));
    assert_eq!(updated[0]["ops"], json!(["attachments"]));
    assert_eq!(
        (&updated[0]["from_version"], &updated[0]["to_version"]),
        (&json!(3), &json!(3))
    );
    assert_eq!(value["result"]["attachments_downloaded"], json!(1));
    assert_eq!(value["result"]["attachments_removed"], json!(0));

    assert_eq!(
        std::fs::read(dir.path().join(local)).unwrap(),
        b"quarterly numbers"
    );
    let page = read(dir.path(), ROOT_FILE);
    assert!(
        page.contains("file: report.pdf"),
        "the frontmatter lists it: {page}"
    );
    assert!(page.contains("version: 3"), "{page}");
    let attachments = listed(dir.path());
    assert_eq!(attachments[0]["file"], json!("report.pdf"), "{attachments}");
    assert_eq!(attachments[0]["downloaded"], json!(true), "{attachments}");
    let status = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])),
        "status",
    );
    assert_eq!(
        status["result"]["clean"],
        json!(true),
        "an attachment is not a page edit: {status}"
    );

    // Naming the page lists its attachments whatever the search says, and
    // downloads nothing it already has.
    for args in [
        &["pull", "--page", ROOT_PAGE, "--json"][..],
        &["pull", "--force", "--page", ROOT_PAGE, "--json"][..],
        &["pull", ROOT_FILE, "--json"][..],
        &["fetch", "--page", ROOT_PAGE, "--json"][..],
    ] {
        let before = attachment_reads(&server).await;
        let output = run(confed_authed(dir.path(), args));
        assert_eq!(exit_code(&output), 0, "{args:?}: {}", stderr(&output));
        let value = envelope(&output, args[0]);
        assert_eq!(attachment_reads(&server).await, before + 1, "{args:?}");
        if args[0] == "pull" {
            assert_eq!(
                value["result"]["attachments_downloaded"],
                json!(0),
                "{args:?}: {value}"
            );
        }
    }

    // The file is deleted in the browser. No search returns what is gone, so
    // a plain pull cannot know; naming the page finds out.
    stage.store(DELETED, Ordering::SeqCst);
    let value = envelope(&run(confed_authed(dir.path(), &["pull", "--json"])), "pull");
    assert_eq!(value["result"]["updated"], json!([]), "{value}");
    assert!(dir.path().join(local).exists());

    let output = run(confed_authed(
        dir.path(),
        &["pull", "--page", ROOT_PAGE, "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull");
    assert_eq!(value["warnings"], json!([]), "{value}");
    assert_eq!(
        value["result"]["updated"][0]["ops"],
        json!(["attachments"]),
        "{value}"
    );
    assert_eq!(value["result"]["attachments_removed"], json!(1), "{value}");
    assert!(
        !dir.path().join(local).exists(),
        "the local copy went with it"
    );
    assert!(
        !read(dir.path(), ROOT_FILE).contains("report.pdf"),
        "and so did its entry"
    );
    assert_eq!(listed(dir.path()), json!([]));

    let push = envelope(&run(confed_authed(dir.path(), &["push", "--json"])), "push");
    assert_eq!(push["result"]["attachments_uploaded"], json!([]), "{push}");
    assert!(
        mutations(&server).await.is_empty(),
        "none of this changes anything on the server"
    );
}

/// A search that fails must not read as "no attachments changed".
#[tokio::test]
async fn a_failed_attachment_search_is_a_warning_not_silence() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);

    Mock::given(method("GET"))
        .and(path("/rest/api/search"))
        .and(is_attachment_search)
        .respond_with(ResponseTemplate::new(400).set_body_string("Could not parse cql"))
        .with_priority(1)
        .mount(&server)
        .await;

    let output = run(confed_authed(dir.path(), &["pull", "--json"]));
    assert_eq!(
        exit_code(&output),
        0,
        "the pages still pull: {}",
        stderr(&output)
    );
    let value = envelope(&output, "pull");
    let warnings = value["warnings"].as_array().expect("warnings");
    assert_eq!(warnings.len(), 1, "{value}");
    let warning = warnings[0].as_str().unwrap();
    assert!(warning.contains("which attachments changed"), "{warning}");
    assert!(
        warning.contains("confed pull <page>"),
        "it names the way out: {warning}"
    );

    let output = run(confed_authed(dir.path(), &["fetch", "--json"]));
    let value = envelope(&output, "fetch");
    assert!(
        value["result"]["attachment_check_failed"].is_string(),
        "{value}"
    );
    assert_eq!(
        value["warnings"].as_array().map(Vec::len),
        Some(1),
        "{value}"
    );
}

// ------------------------------------------------------- cloning, borrowed ---

/// One more space on the server: `get_space` answers for it, and it has no pages.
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

/// The space list, in two pages: a full first page of a hundred personal
/// spaces, then the three global ones. Only a client that keeps paging sees
/// the global spaces at all.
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
        // Below the per-key mocks, which answer `get_space`.
        .with_priority(10)
        .mount(server)
        .await;
}

/// Every space in `clone --all`'s result, by key.
fn spaces_by_key(value: &Value) -> std::collections::BTreeMap<String, Value> {
    value["result"]["spaces"]
        .as_array()
        .expect("result.spaces is an array")
        .iter()
        .map(|s| (s["key"].as_str().unwrap().to_string(), s.clone()))
        .collect()
}

fn assert_no_token(outputs: &[&Output]) {
    for output in outputs {
        let text = format!("{}{}", stdout(output), stderr(output));
        assert!(
            !text.contains("pat-token"),
            "the token leaked into output:\n{text}"
        );
    }
}

/// `clone --root` binds the workspace to a subtree: the pages outside it are
/// never written, by the clone or by a later pull.
#[tokio::test]
async fn clone_root_syncs_only_the_subtree() {
    let server = dc_server().await;
    let parent = tempfile::tempdir().unwrap();
    let first = parent.path().join("first");
    std::fs::create_dir(&first).unwrap();
    assert_eq!(exit_code(&init(&first, &server)), 0);

    let output = run(confed(
        parent.path(),
        &[
            "clone", SPACE, "part", "--from", "first", "--root", CHILD_PAGE, "--json",
        ],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "clone");
    assert_eq!(
        value["result"]["scope"]["root"],
        json!(CHILD_PAGE),
        "{value}"
    );
    let part = parent.path().join("part");
    let files = |dir: &Path| -> Vec<String> {
        walk(dir)
            .into_iter()
            .filter(|p| {
                p.ends_with(".md") && !p.ends_with("CLAUDE.md") && !p.ends_with("AGENTS.md")
            })
            .collect()
    };
    let pulled = files(&part);
    assert_eq!(pulled.len(), 1, "only the subtree: {pulled:?}");
    assert!(pulled[0].ends_with("Onboarding.md"), "{pulled:?}");

    assert_eq!(exit_code(&run(confed(&part, &["pull", "--json"]))), 0);
    assert_eq!(files(&part).len(), 1, "a later pull keeps to it");
    let config = envelope(
        &run(confed(&part, &["config", "--get", "scope_root", "--json"])),
        "config",
    );
    assert_eq!(config["result"]["value"], json!(CHILD_PAGE), "{config}");

    // A stored rate is read back too.
    assert_eq!(
        exit_code(&run(confed(
            &part,
            &["config", "--set", "rate", "2", "--json"]
        ))),
        0
    );
    let config = envelope(
        &run(confed(&part, &["config", "--get", "rate", "--json"])),
        "config",
    );
    assert_eq!(config["result"]["value"], json!("2"), "{config}");
}

fn walk(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path.to_string_lossy().to_string());
        }
    }
    out
}

/// `clone --from` takes the instance, the flavor, the user and the token from a
/// workspace that already has them, so nothing is typed twice and nothing
/// prompts.
#[tokio::test]
async fn clone_from_reuses_the_credential_of_another_workspace() {
    let server = dc_server().await;
    let parent = tempfile::tempdir().unwrap();
    let first = parent.path().join("first");
    std::fs::create_dir(&first).unwrap();
    assert_eq!(exit_code(&init(&first, &server)), 0);

    // No token, no base URL, no terminal.
    let output = run(confed(
        parent.path(),
        &["clone", SPACE, "second", "--from", "first", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "clone");
    let result = &value["result"]["init"];
    assert_eq!(result["base_url"], json!(server.uri()));
    assert_eq!(result["flavor"], json!("datacenter"));
    assert_eq!(
        result["credential_store"],
        json!("sqlite"),
        "kept the way the source keeps it"
    );
    let second = parent.path().join("second");
    assert!(read(&second, ROOT_FILE).contains("Team Handbook"));

    // The new workspace holds its own copy: it authenticates by itself.
    let pull = run(confed(&second, &["pull", "--json"]));
    assert_eq!(exit_code(&pull), 0, "stderr: {}", stderr(&pull));

    // Without --from nothing is borrowed silently: no terminal, no token, exit 2.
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
    ));
    assert_eq!(exit_code(&third), 2, "stderr: {}", stderr(&third));
    assert!(!parent.path().join("third").exists());

    assert_no_token(&[&output, &pull, &third]);
}

/// The borrowed token goes only to the instance it came from.
#[tokio::test]
async fn clone_from_refuses_another_instance_or_flavor() {
    let server = dc_server().await;
    let parent = tempfile::tempdir().unwrap();
    let first = parent.path().join("first");
    std::fs::create_dir(&first).unwrap();
    assert_eq!(exit_code(&init(&first, &server)), 0);

    for extra in [
        ["--base-url", "https://wiki.example.test"],
        ["--flavor", "cloud"],
    ] {
        let mut args = vec!["clone", SPACE, "second", "--from", "first", "--json"];
        args.extend(extra);
        let output = run(confed(parent.path(), &args));
        assert_eq!(exit_code(&output), 2, "{extra:?}: {}", stderr(&output));
        let value = envelope(&output, "clone");
        assert_eq!(value["errors"][0]["code"], json!("USAGE"));
        assert!(
            !parent.path().join("second").exists(),
            "{extra:?} created a folder"
        );
        assert_no_token(&[&output]);
    }

    // A space URL on another host is the same mistake.
    let output = run(confed(
        parent.path(),
        &[
            "clone",
            "https://wiki.example.test/display/DOCS",
            "--from",
            "first",
            "--json",
        ],
    ));
    assert_eq!(exit_code(&output), 2, "stderr: {}", stderr(&output));
    assert!(
        stdout(&output).contains("belongs to"),
        "{}",
        stdout(&output)
    );

    // The same instance spelled with a trailing slash is not another one.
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
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
}

/// A source whose token has since been revoked fails like `init` does, before
/// a folder is made — for one space or for all of them.
#[tokio::test]
async fn a_revoked_source_token_exits_3_before_any_folder_is_created() {
    let server = dc_server().await;
    let parent = tempfile::tempdir().unwrap();
    let first = parent.path().join("first");
    std::fs::create_dir(&first).unwrap();
    assert_eq!(exit_code(&init(&first, &server)), 0);

    server.reset().await;
    mount_whoami(&server, 401, json!({ "message": "PAT rejected" })).await;

    for args in [
        vec!["clone", SPACE, "second", "--from", "first", "--json"],
        vec!["clone", "--all", "spaces", "--from", "first", "--json"],
    ] {
        let output = run(confed(parent.path(), &args));
        assert_eq!(exit_code(&output), 3, "{args:?}: {}", stderr(&output));
        assert_eq!(
            envelope(&output, "clone")["errors"][0]["code"],
            json!("AUTH")
        );
        assert_no_token(&[&output]);
    }
    assert!(!parent.path().join("second").exists());
    assert!(!parent.path().join("spaces").exists());
}

/// `clone --all` pages through every space, takes the global ones, clones
/// each into its own folder, leaves finished ones alone and records the one
/// it could not clone without stopping.
#[tokio::test]
async fn clone_all_clones_every_space_and_reports_each() {
    let server = dc_server().await;
    mount_space(&server, "ENG", "Engineering").await;
    mount_space(&server, "OPS", "Operations").await;
    mount_space_list(&server).await;

    let root = tempfile::tempdir().unwrap();
    let docs = root.path().join(SPACE);
    std::fs::create_dir(&docs).unwrap();
    assert_eq!(exit_code(&init(&docs, &server)), 0);
    assert_eq!(exit_code(&run(confed(&docs, &["pull"]))), 0);
    // Something that is not a workspace is in OPS's way.
    std::fs::create_dir(root.path().join("OPS")).unwrap();
    std::fs::write(root.path().join("OPS/notes.txt"), "mine").unwrap();

    let output = run(confed(
        root.path(),
        &["clone", "--all", "--from", SPACE, "--json"],
    ));
    assert_eq!(
        exit_code(&output),
        8,
        "a failed space makes the run partial: {}",
        stderr(&output)
    );
    let value = envelope(&output, "clone");
    let spaces = spaces_by_key(&value);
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
        read(root.path(), "OPS/notes.txt"),
        "mine",
        "the folder in the way is untouched"
    );
    for name in [".state.db", ".session.db", "AGENTS.md"] {
        assert!(
            root.path().join("ENG").join(name).exists(),
            "ENG has no {name}"
        );
    }

    // Run again with --pull: what is cloned is brought up to date.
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
    ));
    assert_eq!(exit_code(&again), 0, "stderr: {}", stderr(&again));
    let spaces = spaces_by_key(&envelope(&again, "clone"));
    assert_eq!(spaces.keys().collect::<Vec<_>>(), ["DOCS", "ENG"]);
    assert!(
        spaces.values().all(|s| s["status"] == json!("pulled")),
        "{spaces:?}"
    );

    // --include names spaces of either type; one the server does not list fails.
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
    ));
    assert_eq!(exit_code(&named), 8, "stderr: {}", stderr(&named));
    let spaces = spaces_by_key(&envelope(&named, "clone"));
    assert_eq!(spaces["ENG"]["status"], json!("skipped"));
    assert_eq!(spaces["NOPE"]["status"], json!("failed"));
    assert_eq!(spaces["NOPE"]["code"], json!("NOT_FOUND"));

    // The human summary says the same.
    let human = run(confed(
        root.path(),
        &["clone", "--all", "--from", SPACE, "--exclude", "OPS"],
    ));
    assert_eq!(exit_code(&human), 0, "stderr: {}", stderr(&human));
    let text = stdout(&human);
    assert!(text.contains("2 spaces in"), "{text}");
    assert!(text.contains("--pull updates it"), "{text}");

    assert_no_token(&[&output, &again, &named, &human]);
}

/// A space URL carries the base URL: nothing asks for it again.
#[tokio::test]
async fn clone_takes_the_base_url_from_a_space_url() {
    let server = dc_server().await;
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
    ));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stdout(&output));
    assert_eq!(
        envelope(&output, "clone")["result"]["init"]["base_url"],
        json!(server.uri())
    );
    assert!(read(&parent.path().join(SPACE), ROOT_FILE).contains("Team Handbook"));
}

/// A file added to (or changed in) a page's sidecar is work for the next
/// push, and `status` says so: not clean, the count per page, exit 10 with
/// `--exit-code`.
#[tokio::test]
async fn status_counts_attachments_waiting_to_be_pushed() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let output = run(confed(dir.path(), &["status", "--exit-code", "--json"]));
    assert_eq!(
        exit_code(&output),
        0,
        "clean after a pull: {}",
        stderr(&output)
    );

    let sidecar = dir.path().join(".Team Handbook");
    std::fs::create_dir_all(&sidecar).unwrap();
    std::fs::write(sidecar.join("diagram.png"), b"png").unwrap();
    let output = run(confed(dir.path(), &["status", "--exit-code", "--json"]));
    assert_eq!(exit_code(&output), 10, "{}", stderr(&output));
    let value = envelope(&output, "status");
    assert_eq!(value["result"]["clean"], json!(false), "{value}");
    let page = value["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == json!(ROOT_FILE))
        .unwrap();
    assert_eq!(page["attachments_pending"], json!(1), "{page}");
    let short = run(confed(dir.path(), &["status", "--short"]));
    assert!(
        stdout(&short).contains("+1 attachment"),
        "{}",
        stdout(&short)
    );
}

/// `new --push` reports what `new` does, at the top, with the push beside it
/// (schema 2; it was nested under `created` before).
#[tokio::test]
async fn new_with_push_keeps_the_fields_of_new() {
    let server = dc_server().await;
    let mut created = summary("3001", "Fresh", Some(ROOT_PAGE), 1);
    created["body"] = json!({ "storage": { "value": "", "representation": "storage" } });
    Mock::given(method("POST"))
        .and(path("/rest/api/content"))
        .respond_with(ResponseTemplate::new(200).set_body_json(created))
        .with_priority(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);

    let output = run(confed_authed(
        dir.path(),
        &["new", "Team Handbook/Fresh", "--push", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "new");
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

/// An unset setting reads the same through `--get` and `--list`: no value,
/// and `unset` for where it came from (schema 2).
#[tokio::test]
async fn an_unset_setting_reads_the_same_in_get_and_list() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    let got = envelope(
        &run(confed(
            dir.path(),
            &["config", "--get", "scope_root", "--json"],
        )),
        "config",
    );
    assert_eq!(got["confed"]["schema"], json!(2));
    assert_eq!(got["result"]["value"], json!(null), "{got}");
    assert_eq!(got["result"]["source"], json!("unset"), "{got}");
    let listed = envelope(&run(confed(dir.path(), &["config", "--json"])), "config");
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

/// A page file moved by hand is not "in sync": status names the move.
#[tokio::test]
async fn status_names_a_file_moved_by_hand() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    std::fs::rename(dir.path().join(CHILD_FILE), dir.path().join("Moved.md")).unwrap();

    let output = run(confed(dir.path(), &["status"]));
    let text = stdout(&output);
    assert!(!text.contains("Everything is in sync"), "{text}");
    assert!(
        text.contains("Moved locally") && text.contains(CHILD_FILE),
        "{text}"
    );
    let output = run(confed(dir.path(), &["status", "--json"]));
    assert_eq!(envelope(&output, "status")["result"]["clean"], json!(false));
}

/// A path that names no page is exit 6 for export, as for pull and push.
#[tokio::test]
async fn exporting_a_path_that_names_no_page_is_not_found() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let output = run(confed(dir.path(), &["export", "nope.md", "--json"]));
    assert_eq!(exit_code(&output), 6, "{}", stderr(&output));
}

/// An HTML export carries the page's files beside it, where its relative
/// links look for them; not confed's own sidecar files.
#[tokio::test]
async fn an_html_export_takes_the_pages_files_along() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let sidecar = dir.path().join(".Team Handbook");
    std::fs::create_dir_all(&sidecar).unwrap();
    std::fs::write(sidecar.join("report #1.png"), b"png").unwrap();

    let output = run(confed(
        dir.path(),
        &["export", "--format", "html", "--out", "site", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let site = dir.path().join("site");
    assert!(site.join("Team Handbook.html").exists());
    assert!(site.join(".Team Handbook/report #1.png").exists());
    assert!(!site.join(".Team Handbook/comments.md").exists());
}

/// `diff --conf-format` diffs the storage laid out one block per line, so a
/// new paragraph is one added line, not the whole body replaced.
#[tokio::test]
async fn a_storage_diff_shows_the_blocks_that_change() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    let path = dir.path().join(ROOT_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}\nA new paragraph.\n")).unwrap();

    let output = run(confed(dir.path(), &["diff", "--conf-format", "--json"]));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "diff");
    let page = &value["result"]["pages"][0];
    assert_eq!(page["deletions"], json!(0), "{page}");
    assert_eq!(page["additions"], json!(1), "{page}");
}

/// `confed new` writes the workspace, so it waits its turn like every
/// command that does: with another confed holding the lock, it refuses.
#[tokio::test]
async fn new_takes_the_workspace_lock() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    let held = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.path().join(".confed.lock"))
        .unwrap();
    held.lock().unwrap();
    let output = run(confed(dir.path(), &["new", "Draft", "--json"]));
    assert_eq!(exit_code(&output), 7, "{}", stderr(&output));
    assert!(!dir.path().join("Draft.md").exists());
    held.unlock().unwrap();
    let output = run(confed(dir.path(), &["new", "Draft", "--json"]));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
}

/// `mv <page> <dir>/` moves the page into the folder under the name it has,
/// as mv(1) moves a file; it does not rename the page after the folder.
#[tokio::test]
async fn moving_into_a_folder_keeps_the_name() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    std::fs::create_dir_all(dir.path().join("Archive")).unwrap();

    let output = run(confed(
        dir.path(),
        &["mv", CHILD_FILE, "Archive/", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "mv");
    assert_eq!(
        value["result"]["to"],
        json!("Archive/Onboarding.md"),
        "{value}"
    );
    assert_eq!(value["result"]["title_changed"], json!(false), "{value}");
    assert!(read(dir.path(), "Archive/Onboarding.md").contains("title: Onboarding"));

    // An existing folder without the slash means the same.
    let output = run(confed(
        dir.path(),
        &["mv", "Archive/Onboarding.md", "Team Handbook", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert_eq!(envelope(&output, "mv")["result"]["to"], json!(CHILD_FILE));
}

/// `mv` and `rm` without `--push` change files and nothing else: they work
/// with no credential anywhere and no server to reach.
#[tokio::test]
async fn local_moves_and_removals_need_no_credentials() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);
    // No credential left, and nothing listening.
    std::fs::remove_file(dir.path().join(".session.db")).unwrap();
    drop(server);

    let output = run(confed(
        dir.path(),
        &["mv", CHILD_FILE, "Week One.md", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "mv");
    assert_eq!(value["result"]["to"], json!("Week One.md"), "{value}");
    assert!(dir.path().join("Week One.md").exists());
    assert!(!dir.path().join(CHILD_FILE).exists());

    let output = run(confed(
        dir.path(),
        &["rm", "Week One.md", "--dry-run", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert!(
        dir.path().join("Week One.md").exists(),
        "a dry run removes nothing"
    );

    let output = run(confed(dir.path(), &["rm", "Week One.md", "--json"]));
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert!(!dir.path().join("Week One.md").exists());

    let status = envelope(&run(confed(dir.path(), &["status", "--json"])), "status");
    assert!(
        status.to_string().contains("deleted"),
        "the next push has a deletion to send: {status}"
    );

    // Attaching a file and drafting a comment only write files too.
    let file = dir.path().join("diagram.txt");
    std::fs::write(&file, "Фраза 1.").unwrap();
    let output = run(confed(
        dir.path(),
        &["attach", ROOT_FILE, file.to_str().unwrap(), "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "attach: {}", stderr(&output));
    let output = run(confed(
        dir.path(),
        &["comment", "add", ROOT_FILE, "-m", "Фраза 2.", "--json"],
    ));
    assert_eq!(exit_code(&output), 0, "comment add: {}", stderr(&output));
}

/// Send Ctrl-C (SIGINT) to a running confed once `after` has passed, and wait
/// for it to exit.
#[cfg(unix)]
fn interrupt_after(mut cmd: Command, after: std::time::Duration) -> (Output, std::time::Duration) {
    let child = cmd.spawn().expect("starting confed");
    std::thread::sleep(after);
    let sent = std::time::Instant::now();
    let status = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(status.success(), "kill -INT");
    let output = child.wait_with_output().unwrap();
    (output, sent.elapsed())
}

/// A command with no page loop to stop in quits on the first Ctrl-C, as
/// before confed caught it; it does not run on to the end.
#[cfg(unix)]
#[tokio::test]
async fn ctrl_c_ends_a_command_that_cannot_stop_between_pages() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/api/user/current"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "username": "tester", "displayName": "Test" }))
                .set_delay(std::time::Duration::from_secs(5)),
        )
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = confed_authed(dir.path(), &["whoami", "--json"]);
    cmd.args(["--base-url", &server.uri(), "--flavor", "dc"]);
    let (output, took) = interrupt_after(cmd, std::time::Duration::from_millis(500));
    assert_eq!(exit_code(&output), 130, "stderr: {}", stderr(&output));
    assert!(
        took < std::time::Duration::from_secs(3),
        "it did not wait for the answer: {took:?}"
    );
}

/// A pull stops after the page in hand, and says what it did: the envelope
/// carries the outcome, marked interrupted, with exit 130.
#[cfg(unix)]
#[tokio::test]
async fn ctrl_c_stops_a_pull_between_pages_and_keeps_its_outcome() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    // The child page's body is slow, so the Ctrl-C lands while it is read.
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{CHILD_PAGE}")))
        .respond_with({
            let mut page = summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), 1);
            page["body"] =
                json!({ "storage": { "value": "<p>Slow.</p>", "representation": "storage" } });
            ResponseTemplate::new(200)
                .set_body_json(page)
                .set_delay(std::time::Duration::from_secs(2))
        })
        .with_priority(1)
        .mount(&server)
        .await;

    let cmd = confed_authed(dir.path(), &["pull", "--json"]);
    let (output, _) = interrupt_after(cmd, std::time::Duration::from_millis(700));
    assert_eq!(exit_code(&output), 130, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull");
    assert_eq!(value["confed"]["exit_code"], json!(130), "{value}");
    assert_eq!(value["result"]["interrupted"], json!(true), "{value}");
    assert!(
        value["warnings"].to_string().contains("interrupted"),
        "{value}"
    );

    // The next pull finishes the job.
    let output = run(confed_authed(dir.path(), &["pull", "--json"]));
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    assert!(dir.path().join(CHILD_FILE).exists());
}

/// A path typed on the command line names a place inside the workspace or
/// is refused; an id that would climb through a URL is refused too.
#[tokio::test]
async fn paths_outside_the_workspace_and_ids_that_climb_are_refused() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    assert_eq!(exit_code(&run(confed_authed(dir.path(), &["pull"]))), 0);

    let escape = outside.path().join("Escaped.md");
    for path in ["../Escaped.md", escape.to_str().unwrap()] {
        let output = run(confed(dir.path(), &["new", path, "--json"]));
        assert_eq!(exit_code(&output), 2, "{path}: {}", stderr(&output));
    }
    assert!(!escape.exists());
    assert!(!dir.path().parent().unwrap().join("Escaped.md").exists());

    let output = run(confed(
        dir.path(),
        &["mv", CHILD_FILE, "../Escaped.md", "--json"],
    ));
    assert_eq!(exit_code(&output), 2, "{}", stderr(&output));
    assert!(dir.path().join(CHILD_FILE).exists());

    let output = run(confed_authed(
        dir.path(),
        &["comment", "edit", "1/../../admin", "-m", "x"],
    ));
    assert_eq!(exit_code(&output), 2, "{}", stderr(&output));
    assert!(
        stderr(&output).contains("is not a comment id"),
        "{}",
        stderr(&output)
    );
    assert!(mutations(&server).await.is_empty());
}

/// A command line confed cannot read is still answered in JSON when JSON
/// was asked for: the error envelope, exit 2. Without JSON, clap reports it.
#[tokio::test]
async fn usage_errors_come_back_in_the_envelope_under_json() {
    let dir = tempfile::tempdir().unwrap();
    for (args, command) in [
        (vec!["--json", "nosuch"], "confed"),
        (vec!["pull", "--json", "--no-such-flag"], "pull"),
    ] {
        let output = run(confed(dir.path(), &args));
        assert_eq!(exit_code(&output), 2, "{args:?}: {}", stderr(&output));
        let value = envelope(&output, command);
        assert_eq!(value["errors"][0]["code"], json!("USAGE"), "{value}");
    }
    let mut cmd = confed(dir.path(), &["nosuch"]);
    cmd.env("CONFED_JSON", "1");
    let output = run(cmd);
    envelope(&output, "confed");

    let output = run(confed(dir.path(), &["nosuch"]));
    assert_eq!(exit_code(&output), 2);
    assert!(stdout(&output).is_empty() && stderr(&output).contains("nosuch"));
}

/// A workspace that is there but cannot be opened says why, rather than
/// claiming there is no workspace — which would send its owner to `init`.
#[tokio::test]
async fn a_workspace_that_cannot_be_opened_says_why() {
    let server = dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server)), 0);
    std::fs::write(dir.path().join(".state.db"), "this is not a database").unwrap();

    let output = run(confed(dir.path(), &["status", "--json"]));
    let value = envelope(&output, "status");
    let message = value["errors"][0]["message"].as_str().unwrap();
    assert!(message.contains("could not be opened"), "{message}");
    assert!(!message.contains("not a confed workspace"), "{message}");
    assert_ne!(exit_code(&output), 0);
}
