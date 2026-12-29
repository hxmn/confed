use crate::binary::confed_command;
use crate::failure::{Failure, Result};
use crate::schema;
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output, Stdio};

pub fn confed(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = confed_command();
    cmd.arg("-C").arg(dir);
    cmd.args(args);
    // A stray prompt fails instead of hanging the test (ADR-0021#d171)
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

pub fn confed_authed(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = confed(dir, args);
    cmd.env("CONFED_TOKEN", "pat-token");
    cmd.env("CONFED_USERNAME", "tester");
    cmd
}

pub fn run(mut cmd: Command) -> Result<Output> {
    cmd.output()
        .map_err(|e| Failure::new(format!("running the confed binary: {e}")))
}

pub fn run_in(dir: &Path, args: &[&str]) -> Result<Output> {
    run(confed(dir, args))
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

pub fn envelope(output: &Output, command: &str) -> Result<Value> {
    let text = stdout(output);
    let value: Value = serde_json::from_str(&text).map_err(|e| {
        Failure::new(format!(
            "stdout is not JSON ({e}):\n{text}\n--- stderr ---\n{}",
            stderr(output)
        ))
    })?;

    schema::check("envelope", &value)?;
    let header = &value["confed"];
    if header["command"] != json!(command) {
        return Err(Failure::new(format!(
            "the envelope is of another command than `{command}`: {header}"
        )));
    }
    if header["exit_code"] != json!(exit_code(output)) {
        return Err(Failure::new(format!(
            "the envelope's exit_code is not the process exit status {}: {header}",
            exit_code(output)
        )));
    }
    if value["result"].is_object() {
        schema::check_result(command, &value["result"])?;
    }
    Ok(value)
}

pub fn read(dir: &Path, relative: &str) -> Result<String> {
    std::fs::read_to_string(dir.join(relative))
        .map_err(|e| Failure::new(format!("reading {relative}: {e}")))
}
