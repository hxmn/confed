use crate::binary::confed_command;
use crate::failure::{Failure, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output, Stdio};

#[derive(Clone)]
pub struct Site {
    pub base_url: String,
    pub user: String,
    pub token: String,
}

impl Site {
    pub fn from_env() -> Option<Self> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let named = (
            var("CONFED_LIVE_CLOUD_URL"),
            var("CONFED_LIVE_CLOUD_USER"),
            var("CONFED_LIVE_CLOUD_TOKEN"),
        );
        if let (Some(base_url), Some(user), Some(token)) = named {
            return Some(Self {
                base_url: base_url.trim_end_matches('/').to_string(),
                user,
                token,
            });
        }
        eprintln!(
            "skipped: set CONFED_LIVE_CLOUD_URL, CONFED_LIVE_CLOUD_USER and \
             CONFED_LIVE_CLOUD_TOKEN to run the live Cloud tests (docs/scenarios/SCENARIO-0001-live-cloud.md)"
        );
        None
    }
}

pub fn confed(site: &Site, dir: &Path, args: &[&str]) -> Result<Output> {
    let env = [
        ("CONFED_BASE_URL", site.base_url.as_str()),
        ("CONFED_USERNAME", site.user.as_str()),
        ("CONFED_TOKEN", site.token.as_str()),
    ];
    confed_bare(dir, &env, args)
}

pub fn confed_bare(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> Result<Output> {
    let mut cmd: Command = confed_command();
    cmd.envs(env.iter().copied())
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null());
    cmd.output()
        .map_err(|e| Failure::new(format!("running the confed binary: {e}")))
}

pub fn exit_code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn result(output: &Output) -> Result<Value> {
    let text = stdout(output);
    let value: Value = serde_json::from_str(&text).map_err(|e| {
        Failure::new(format!(
            "stdout is not JSON ({e}): {text}\n{}",
            stderr(output)
        ))
    })?;
    Ok(value["result"].clone())
}

pub fn run_json(site: &Site, dir: &Path, args: &[&str]) -> Result<Value> {
    let mut args = args.to_vec();
    if !args.contains(&"--json") {
        args.push("--json");
    }
    let out = confed(site, dir, &args)?;
    if exit_code(&out) != 0 {
        return Err(Failure::new(format!(
            "confed {}: exit {}: {}{}",
            args.join(" "),
            exit_code(&out),
            stdout(&out),
            stderr(&out)
        )));
    }
    result(&out)
}

pub fn require_clean(site: &Site, ws: &Path) -> Result {
    let status = run_json(site, ws, &["status", "--fetch", "--json"])?;
    if status["clean"] == json!(true) {
        return Ok(());
    }
    Err(Failure::new(format!(
        "the workspace is not in step: {status}"
    )))
}
