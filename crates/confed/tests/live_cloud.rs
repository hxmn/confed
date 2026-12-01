//! Live tests against a real Confluence Cloud site (#110, under #119).
//!
//! Every test is `#[ignore]`, so `cargo test` and `make ci` never touch the
//! network. `make test-live-cloud` runs them, serially, and each one skips
//! with a printed reason unless the site is named in the environment:
//!
//! - `CONFED_LIVE_CLOUD_URL` — the site's base URL, ending in `/wiki`
//! - `CONFED_LIVE_CLOUD_USER` — the test account's e-mail
//! - `CONFED_LIVE_CLOUD_TOKEN` — its classic API token
//!
//! See `docs/testing-live.md`. The site is a throwaway one: nothing about it —
//! hostname, account ids, page ids — goes into the repository, an issue or a
//! log that leaves the machine (`AGENTS.md`). Every space a test makes has a
//! key starting with [`PREFIX`], and is deleted when the test ends, also when
//! it fails; `make live-sweep` deletes any left behind.
//!
//! Assertions about the server go through [`Raw`], plain HTTP with the same
//! credentials, never through confed: a bug that confed both writes and reads
//! back wrongly cannot pass.

mod env;

use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The key prefix of every space the live suite makes.
const PREFIX: &str = "CFT";

/// A space older than this is a leftover, which the sweep deletes.
const SWEEP_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// The site the suite runs against.
#[derive(Clone)]
struct Site {
    base_url: String,
    user: String,
    token: String,
}

/// The site named in the environment, or `None` with the reason printed.
fn site() -> Option<Site> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    match (
        var("CONFED_LIVE_CLOUD_URL"),
        var("CONFED_LIVE_CLOUD_USER"),
        var("CONFED_LIVE_CLOUD_TOKEN"),
    ) {
        (Some(base_url), Some(user), Some(token)) => {
            Some(Site { base_url: base_url.trim_end_matches('/').to_string(), user, token })
        }
        _ => {
            eprintln!(
                "skipped: set CONFED_LIVE_CLOUD_URL, CONFED_LIVE_CLOUD_USER and \
                 CONFED_LIVE_CLOUD_TOKEN to run the live Cloud tests (docs/testing-live.md)"
            );
            None
        }
    }
}

/// Deprecation and sunset notices the server sent, gathered over the run.
static NOTICES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Requests the checker made, for the run's request count.
static REQUESTS: Mutex<usize> = Mutex::new(0);

/// Plain HTTP against the site, with the test account's credentials: the
/// independent checker.
struct Raw {
    site: Site,
    http: reqwest::Client,
}

impl Raw {
    fn new(site: &Site) -> Self {
        Self { site: site.clone(), http: reqwest::Client::new() }
    }

    async fn send(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = format!("{}/{}", self.site.base_url, path.trim_start_matches('/'));
        let mut request = self
            .http
            .request(method.clone(), &url)
            .basic_auth(&self.site.user, Some(&self.site.token))
            .header("Accept", "application/json")
            .header("X-Atlassian-Token", "no-check");
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap_or_else(|e| panic!("{method} {path}: {e}"));
        *REQUESTS.lock().unwrap() += 1;
        let route = path.split('?').next().unwrap_or(path).to_string();
        for header in ["deprecation", "sunset", "warning"] {
            if let Some(value) = response.headers().get(header).and_then(|v| v.to_str().ok()) {
                let notice = format!("{method} {route}: {header}: {value}");
                let mut notices = NOTICES.lock().unwrap();
                if !notices.contains(&notice) {
                    notices.push(notice);
                }
            }
        }
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        self.send(reqwest::Method::GET, path, None).await
    }

    async fn delete(&self, path: &str) -> (u16, Value) {
        self.send(reqwest::Method::DELETE, path, None).await
    }

    /// Whether a space is deleted, waiting up to a minute for it: Cloud
    /// deletes a space in a background task, after the DELETE has answered.
    /// Asked of v1: the v2 space listing keeps showing a deleted space, as
    /// `current`, for minutes after v1 answers 404 for it (seen 2026-12-01).
    async fn space_gone(&self, key: &str) -> bool {
        for _ in 0..30 {
            if self.get(&format!("rest/api/space/{key}")).await.0 == 404 {
                return true;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        false
    }
}

/// A space made for one test, deleted when it goes out of scope — also when
/// the test panics. Cloud deletes a space in the background; the sweep
/// catches one whose deletion did not finish.
struct TestSpace {
    key: String,
    site: Site,
}

impl TestSpace {
    /// A fresh `CFT…` space, made through confed itself.
    fn create(site: &Site, dir: &Path) -> Self {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let key = format!("{PREFIX}{}", stamp % 100_000_000);
        let out = confed(
            site,
            dir,
            &[
                "space",
                "create",
                &key,
                "--name",
                &format!("confed live test {key}"),
                "--description",
                "Made by the confed test suite; deleted when the test ends.",
                "-y",
                "--json",
            ],
        );
        assert_eq!(code(&out), 0, "space create {key}: {}", stderr(&out));
        Self { key, site: site.clone() }
    }
}

impl Drop for TestSpace {
    fn drop(&mut self) {
        let (site, key) = (self.site.clone(), self.key.clone());
        // Drop cannot await: the deletion runs on a runtime of its own.
        let done = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            Ok::<_, std::io::Error>(runtime.block_on(async move {
                Raw::new(&site).delete(&format!("rest/api/space/{key}")).await.0
            }))
        })
        .join();
        match done {
            Ok(Ok(status)) if status < 300 || status == 404 => {}
            other => eprintln!("could not delete space {}: {other:?}; `make live-sweep`", self.key),
        }
    }
}

/// confed, with the test account's credentials in its environment and nothing else.
fn confed(site: &Site, dir: &Path, args: &[&str]) -> Output {
    let mut cmd: Command = env::confed_command();
    cmd.env("CONFED_BASE_URL", &site.base_url)
        .env("CONFED_USERNAME", &site.user)
        .env("CONFED_TOKEN", &site.token)
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null());
    cmd.output().expect("running the confed binary")
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn result(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}\n{}", stderr(output)));
    value["result"].clone()
}

/// What the run saw beside the tests' own results: how many requests the
/// checker made, and every deprecation notice the server sent.
fn report() {
    eprintln!("checker requests: {}", REQUESTS.lock().unwrap());
    for notice in NOTICES.lock().unwrap().iter() {
        eprintln!("notice: {notice}");
    }
}

/// The smallest round: who am I, a space of the test's own, a workspace
/// cloned from it and in step with it, and the space gone at the end.
#[tokio::test]
#[ignore = "live: needs CONFED_LIVE_CLOUD_*; run with `make test-live-cloud`"]
async fn whoami_space_clone_and_teardown() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();

    let out = confed(&site, dir.path(), &["whoami", "--json"]);
    // An expired or revoked token says so, rather than failing every test on.
    assert_ne!(
        code(&out),
        3,
        "the token was refused (expired or revoked?): rotate it, as docs/testing-live.md \
         says\n{}",
        stderr(&out)
    );
    assert_eq!(code(&out), 0, "whoami: {}", stderr(&out));
    assert_eq!(result(&out)["flavor"], json!("cloud"), "{}", result(&out));

    let key = {
        let space = TestSpace::create(&site, dir.path());
        let raw = Raw::new(&site);
        let (status, found) = raw.get(&format!("api/v2/spaces?keys={}", space.key)).await;
        assert_eq!(status, 200, "{found}");
        assert_eq!(found["results"][0]["key"], json!(space.key), "the checker sees it: {found}");

        let out = confed(
            &site,
            dir.path(),
            &["clone", &space.key, "ws", "--credential-store", "sqlite", "--json"],
        );
        assert_eq!(code(&out), 0, "clone: {}", stderr(&out));
        let out = confed(&site, &dir.path().join("ws"), &["status", "--fetch", "--json"]);
        assert_eq!(code(&out), 0, "status: {}", stderr(&out));
        assert_eq!(result(&out)["clean"], json!(true), "{}", result(&out));
        space.key.clone()
    };

    assert!(Raw::new(&site).space_gone(&key).await, "{key} is still there");
    report();
}

/// A test that panics still leaves no space behind: the space's guard
/// deletes it as the panic unwinds.
#[tokio::test]
#[ignore = "live: needs CONFED_LIVE_CLOUD_*; run with `make test-live-cloud`"]
async fn a_failing_test_leaves_no_space_behind() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let made = std::sync::Mutex::new(String::new());
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let space = TestSpace::create(&site, dir.path());
        *made.lock().unwrap() = space.key.clone();
        panic!("a test failing with its space in hand");
    }));
    assert!(failed.is_err());
    let key = made.into_inner().unwrap();
    assert!(key.starts_with(PREFIX), "{key}");
    assert!(Raw::new(&site).space_gone(&key).await, "{key} is still there");
    report();
}

/// `make live-sweep`: delete every test space older than a day — what a
/// killed run, or a deletion Cloud did not finish, left behind.
#[tokio::test]
#[ignore = "live: needs CONFED_LIVE_CLOUD_*; run with `make live-sweep`"]
async fn sweep() {
    let Some(site) = site() else { return };
    let raw = Raw::new(&site);
    let mut path = "api/v2/spaces?limit=250".to_string();
    let mut deleted = 0;
    loop {
        let (status, page) = raw.get(&path).await;
        assert_eq!(status, 200, "{page}");
        for space in page["results"].as_array().cloned().unwrap_or_default() {
            let key = space["key"].as_str().unwrap_or_default();
            let created = space["createdAt"].as_str().and_then(age);
            if key.starts_with(PREFIX) && created.is_some_and(|age| age > SWEEP_AFTER) {
                let (status, body) = raw.delete(&format!("rest/api/space/{key}")).await;
                assert!(status < 300 || status == 404, "deleting {key}: {status} {body}");
                deleted += 1;
            }
        }
        match page["_links"]["next"].as_str() {
            // `next` is a path from the site's root, `/wiki/api/v2/…`.
            Some(next) => path = next.trim_start_matches("/wiki/").to_string(),
            None => break,
        }
    }
    eprintln!("swept {deleted} test space(s)");
    report();
}

/// How long ago an RFC 3339 time was.
fn age(when: &str) -> Option<Duration> {
    let then = chrono::DateTime::parse_from_rfc3339(when).ok()?;
    let then = UNIX_EPOCH + Duration::from_secs(u64::try_from(then.timestamp()).ok()?);
    SystemTime::now().duration_since(then).ok()
}
