use std::process::Command;

pub fn confed_command() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_confed"));
    // Nothing set in the developer's shell may change what a test exercises (ADR-0021#d171)
    cmd.env_clear();
    // Windows opens no socket without SYSTEMROOT (SPEC-0005#s24)
    for keep in ["PATH", "SYSTEMROOT"] {
        if let Some(value) = std::env::var_os(keep) {
            cmd.env(keep, value);
        }
    }
    cmd.env("NO_COLOR", "1");
    cmd
}
