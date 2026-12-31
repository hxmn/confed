//! The harness the live Cloud tests share (`docs/scenarios/SCENARIO-0001-live-cloud.md`): the site
//! named in `CONFED_LIVE_CLOUD_*`, a raw-HTTP checker that is not confed, a
//! `CFT…` space per test that is deleted when the test ends, and confed run
//! against it. Each `live_*.rs` test file uses what it needs of it.

use crate::TestResult;
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The key prefix of every space the live suite makes.
pub const PREFIX: &str = "CFT";

/// The one test space that is kept between runs: the large space the scale
/// test clones, made once (`CONFED_LIVE_CLOUD_SCALE=1`). The sweep leaves it.
pub const SCALE_KEY: &str = "CFTSCALE";

/// A space older than this is a leftover, which the sweep deletes.
pub const SWEEP_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// The site the suite runs against.
#[derive(Clone)]
pub struct Site {
    pub base_url: String,
    pub user: String,
    pub token: String,
}

/// The site named in the environment, or `None` with the reason printed.
pub fn site() -> Option<Site> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    if let (Some(base_url), Some(user), Some(token)) = (
        var("CONFED_LIVE_CLOUD_URL"),
        var("CONFED_LIVE_CLOUD_USER"),
        var("CONFED_LIVE_CLOUD_TOKEN"),
    ) {
        Some(Site {
            base_url: base_url.trim_end_matches('/').to_string(),
            user,
            token,
        })
    } else {
        eprintln!(
            "skipped: set CONFED_LIVE_CLOUD_URL, CONFED_LIVE_CLOUD_USER and \
             CONFED_LIVE_CLOUD_TOKEN to run the live Cloud tests (docs/scenarios/SCENARIO-0001-live-cloud.md)"
        );
        None
    }
}

/// Deprecation and sunset notices the server sent, gathered over the run.
pub static NOTICES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Requests the checker made, for the run's request count.
pub static REQUESTS: Mutex<usize> = Mutex::new(0);

/// Plain HTTP against the site, with the test account's credentials: the
/// independent checker.
pub struct Raw {
    site: Site,
    http: reqwest::Client,
}

impl Raw {
    pub fn new(site: &Site) -> Self {
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(confed_api::http::tls_config())
            .build()
            .expect("an HTTP client");
        Self {
            site: site.clone(),
            http,
        }
    }

    pub async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> TestResult<(u16, Value)> {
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
        let response = request
            .send()
            .await
            .map_err(|e| format!("{method} {path}: {e}"))?;
        *REQUESTS.lock().expect("no test panics while it counts") += 1;
        let route = path.split('?').next().unwrap_or(path).to_string();
        for header in ["deprecation", "sunset", "warning"] {
            if let Some(value) = response.headers().get(header).and_then(|v| v.to_str().ok()) {
                let notice = format!("{method} {route}: {header}: {value}");
                let mut notices = NOTICES.lock().expect("no test panics while it notes");
                if !notices.contains(&notice) {
                    notices.push(notice);
                }
            }
        }
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        Ok((
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        ))
    }

    pub async fn get(&self, path: &str) -> TestResult<(u16, Value)> {
        self.send(reqwest::Method::GET, path, None).await
    }

    pub async fn delete(&self, path: &str) -> TestResult<(u16, Value)> {
        self.send(reqwest::Method::DELETE, path, None).await
    }

    pub async fn post(&self, path: &str, body: Value) -> TestResult<(u16, Value)> {
        self.send(reqwest::Method::POST, path, Some(body)).await
    }

    pub async fn put(&self, path: &str, body: Value) -> TestResult<(u16, Value)> {
        self.send(reqwest::Method::PUT, path, Some(body)).await
    }

    /// A GET that must answer 200.
    pub async fn ok(&self, path: &str) -> TestResult<Value> {
        let (status, body) = self.get(path).await?;
        assert_eq!(status, 200, "GET {path}: {body}");
        Ok(body)
    }

    /// The numeric id of a space.
    pub async fn space_id(&self, key: &str) -> TestResult<String> {
        let found = self.ok(&format!("api/v2/spaces?keys={key}")).await?;
        let id = &found["results"][0]["id"];
        Ok(id.as_str().map_or_else(|| id.to_string(), str::to_string))
    }

    /// A page as the server has it: its version, title, parent and storage body.
    pub async fn page(&self, id: &str) -> TestResult<Value> {
        self.ok(&format!("api/v2/pages/{id}?body-format=storage"))
            .await
    }

    /// A page's body in the editor's format, as a JSON value.
    pub async fn page_adf(&self, id: &str) -> TestResult<Value> {
        let page = self
            .ok(&format!("api/v2/pages/{id}?body-format=atlas_doc_format"))
            .await?;
        let text = page["body"]["atlas_doc_format"]["value"]
            .as_str()
            .unwrap_or("null");
        Ok(serde_json::from_str(text).unwrap_or(Value::Null))
    }

    /// The page titled so in a space, if there is one.
    pub async fn find_page(&self, space_id: &str, title: &str) -> TestResult<Option<Value>> {
        let path = format!("api/v2/spaces/{space_id}/pages?title={}", encode(title));
        Ok(self.ok(&path).await?["results"].get(0).cloned())
    }

    /// Create a page as "someone else" — the same account, not through
    /// confed. `representation` is `storage` or `atlas_doc_format`.
    pub async fn create_page(
        &self,
        space_id: &str,
        parent: Option<&str>,
        title: &str,
        representation: &str,
        value: &str,
    ) -> TestResult<String> {
        let mut body = json!({
            "spaceId": space_id,
            "status": "current",
            "title": title,
            "body": { "representation": representation, "value": value },
        });
        if let Some(parent) = parent {
            body["parentId"] = json!(parent);
        }
        let (status, made) = self.post("api/v2/pages", body).await?;
        assert!(status < 300, "creating {title}: {status} {made}");
        Ok(made["id"].as_str().expect("a page id").to_string())
    }

    /// Edit a page as "someone else": a new version with this title and body.
    pub async fn update_page(
        &self,
        id: &str,
        title: &str,
        representation: &str,
        value: &str,
    ) -> TestResult {
        let page = self.page(id).await?;
        let next = page["version"]["number"].as_u64().expect("a version") + 1;
        let (status, body) = self
            .put(
                &format!("api/v2/pages/{id}"),
                json!({
                    "id": id,
                    "status": "current",
                    "title": title,
                    "body": { "representation": representation, "value": value },
                    "version": { "number": next, "message": "edited by the live test" },
                }),
            )
            .await?;
        assert!(status < 300, "updating {id}: {status} {body}");
        Ok(())
    }

    /// A page's version number.
    pub async fn version(&self, id: &str) -> TestResult<u64> {
        Ok(
            self.ok(&format!("api/v2/pages/{id}")).await?["version"]["number"]
                .as_u64()
                .unwrap_or(0),
        )
    }

    /// Whether a space is deleted, waiting up to a minute for it: Cloud
    /// deletes a space in a background task, after the DELETE has answered.
    /// Asked of v1: the v2 space listing keeps showing a deleted space, as
    /// `current`, for minutes after v1 answers 404 for it (seen 2026-12-01).
    pub async fn space_gone(&self, key: &str) -> TestResult<bool> {
        for _ in 0..30 {
            if self.get(&format!("rest/api/space/{key}")).await?.0 == 404 {
                return Ok(true);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Ok(false)
    }
}

/// A space made for one test, deleted when it goes out of scope — also when
/// the test panics. Cloud deletes a space in the background; the sweep
/// catches one whose deletion did not finish.
pub struct TestSpace {
    pub key: String,
    pub site: Site,
}

impl TestSpace {
    /// A fresh `CFT…` space, made through confed itself.
    pub fn create(site: &Site, dir: &Path) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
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
        Self {
            key,
            site: site.clone(),
        }
    }
}

impl Drop for TestSpace {
    fn drop(&mut self) {
        let (site, key) = (self.site.clone(), self.key.clone());
        // Drop cannot await, so the deletion gets its own runtime (ADR-0013#d274)
        let done = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let (status, _) = runtime.block_on(async move {
                Raw::new(&site)
                    .delete(&format!("rest/api/space/{key}"))
                    .await
            })?;
            crate::TestResult::Ok(status)
        })
        .join();
        match done {
            Ok(Ok(status)) if status < 300 || status == 404 => {}
            other => eprintln!(
                "could not delete space {}: {other:?}; `make live-sweep`",
                self.key
            ),
        }
    }
}

/// confed, with the test account's credentials in its environment and nothing else.
pub fn confed(site: &Site, dir: &Path, args: &[&str]) -> Output {
    let mut cmd: Command = crate::env::confed_command();
    cmd.env("CONFED_BASE_URL", &site.base_url)
        .env("CONFED_USERNAME", &site.user)
        .env("CONFED_TOKEN", &site.token)
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null());
    cmd.output().expect("running the confed binary")
}

/// confed with only the environment given: no credentials unless passed.
pub fn confed_bare(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> Output {
    let mut cmd: Command = crate::env::confed_command();
    cmd.envs(env.iter().copied())
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null());
    cmd.output().expect("running the confed binary")
}

pub fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn result(output: &Output) -> TestResult<Value> {
    let text = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| format!("stdout is not JSON ({e}): {text}\n{}", stderr(output)))?;
    Ok(value["result"].clone())
}

/// What the run saw beside the tests' own results: how many requests the
/// checker made, and every deprecation notice the server sent.
pub fn report() {
    eprintln!(
        "checker requests: {}",
        REQUESTS.lock().expect("no test panics while it counts")
    );
    for notice in NOTICES
        .lock()
        .expect("no test panics while it notes")
        .iter()
    {
        eprintln!("notice: {notice}");
    }
}

/// How long ago an RFC 3339 time was.
pub fn age(when: &str) -> Option<Duration> {
    let then = chrono::DateTime::parse_from_rfc3339(when).ok()?;
    let then = UNIX_EPOCH + Duration::from_secs(u64::try_from(then.timestamp()).ok()?);
    SystemTime::now().duration_since(then).ok()
}

/// Percent-encode a query value.
pub fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Run confed in `dir`, with `--json`, and require exit 0; the envelope's `result`.
pub fn ok(site: &Site, dir: &Path, args: &[&str]) -> TestResult<Value> {
    let mut args = args.to_vec();
    if !args.contains(&"--json") {
        args.push("--json");
    }
    let out = confed(site, dir, &args);
    assert_eq!(
        code(&out),
        0,
        "confed {}: {}{}",
        args.join(" "),
        stdout(&out),
        stderr(&out)
    );
    result(&out)
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

impl TestSpace {
    /// Clone the space into `dir/name`, credential in `.session.db`.
    pub fn clone_into(&self, dir: &Path, name: &str) -> TestResult<std::path::PathBuf> {
        ok(
            &self.site,
            dir,
            &[
                "clone",
                &self.key,
                name,
                "--credential-store",
                "sqlite",
                "--json",
            ],
        )?;
        Ok(dir.join(name))
    }
}

/// Every file under a directory.
pub fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

/// The one file named so in a workspace, wherever the page sits.
pub fn find_named(ws: &Path, name: &str) -> TestResult<std::path::PathBuf> {
    let found: Vec<_> = walk(ws)
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n == name))
        .collect();
    assert_eq!(found.len(), 1, "one {name} in {}: {found:?}", ws.display());
    Ok(found.into_iter().next().ok_or("just counted")?)
}
