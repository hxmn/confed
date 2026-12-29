use crate::failure::{Failure, Result};
use crate::invocation::{envelope, exit_code, run_in, stderr};
use crate::stateful_server::{Confluence, Page, TOKEN};
use serde_json::Value;
use std::path::Path;
use wiremock::MockServer;

fn require_success(what: &str, out: &std::process::Output) -> Result {
    if exit_code(out) == 0 {
        return Ok(());
    }
    Err(Failure::new(format!(
        "{what}: exit {}: {}",
        exit_code(out),
        stderr(out)
    )))
}

pub fn clone_alone(dir: &Path, server: &MockServer, key: &str) -> Result {
    let out = run_in(
        dir,
        &[
            "clone",
            key,
            "--json",
            "--base-url",
            &server.uri(),
            "--flavor",
            "dc",
            "--token",
            TOKEN,
            "--credential-store",
            "sqlite",
        ],
    )?;
    require_success(&format!("clone {key}"), &out)
}

pub fn create_root(server: &MockServer) -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    let out = run_in(
        root.path(),
        &[
            "instance",
            "init",
            "--json",
            "--base-url",
            &server.uri(),
            "--flavor",
            "dc",
            "--token",
            TOKEN,
            "--credential-store",
            "sqlite",
        ],
    )?;
    require_success("instance init", &out)?;
    envelope(&out, "instance")?;
    let out = run_in(root.path(), &["instance", "clone", "DOCS", "ENG", "--json"])?;
    require_success("instance clone", &out)?;
    Ok(root)
}

pub fn add_page(confluence: &Confluence, id: &str, title: &str, space: &str, parent: &str) {
    confluence.world().pages.insert(
        id.into(),
        Page {
            title: title.into(),
            space: space.into(),
            parent: Some(parent.into()),
            version: 1,
            body: "<p/>".into(),
        },
    );
}

pub fn kinds(env: &Value) -> Vec<String> {
    let errors = env["errors"].as_array().into_iter().flatten();
    errors
        .map(|e| e["kind"].as_str().unwrap_or("-").to_string())
        .collect()
}

pub fn usernames(members: &Value) -> Vec<&str> {
    let members = members.as_array().into_iter().flatten();
    members
        .map(|m| m["username"].as_str().unwrap_or("-"))
        .collect()
}
