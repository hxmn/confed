use crate::workspace_harness::{Harness, Result};
use confed_api::Flavor;
use confed_core::interrupt;
use confed_core::sync::PushOptions;
use confed_core::worktree::PageState;
use std::process::Command;

const OWN_PROCESS: &str = "CONFED_TEST_OWN_PROCESS";

#[tokio::test]
async fn an_interrupt_stops_between_pages_and_keeps_the_outcome() {
    if std::env::var_os(OWN_PROCESS).is_some() {
        interrupt_both_ways().await.unwrap();
        return;
    }
    let (_, module) = module_path!().split_once("::").unwrap();
    let name = "an_interrupt_stops_between_pages_and_keeps_the_outcome";
    // The interrupt flag is process-wide, so this test runs alone (ADR-0021#d24)
    let output = Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::{name}"), "--exact", "--nocapture"])
        .env(OWN_PROCESS, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains("1 passed"), "{stdout}{stderr}");
}

async fn interrupt_both_ways() -> Result {
    let mut h = Harness::new(Flavor::DataCenter)?;
    h.mock
        .seed_page("1001", "Team Handbook", None, "<p>Handbook.</p>");
    h.mock
        .seed_page("1002", "Onboarding", None, "<p>Onboarding.</p>");
    h.pull().await?;

    for file in ["Team Handbook.md", "Onboarding.md"] {
        h.edit_body(file, "\nФраза 1.\n")?;
    }
    interrupt::request();
    let outcome = h.engine.push(&mut h.ws, &PushOptions::default()).await?;
    assert!(outcome.interrupted);
    assert!(outcome.pushed.is_empty());
    assert!(
        h.mock.mutating_calls().is_empty(),
        "nothing was sent: {:?}",
        h.mock.mutating_calls()
    );
    let json = serde_json::to_value(&outcome)?;
    assert_eq!(json["interrupted"], true, "the JSON says so");

    h.mock.remote_edit("1001", "<p>Changed on the server.</p>");
    let outcome = h.pull().await?;
    assert!(outcome.interrupted);
    assert!(outcome.updated.is_empty());
    interrupt::clear();

    assert_eq!(h.status("1002")?, PageState::Modified, "edit kept");
    let outcome = h.engine.push(&mut h.ws, &PushOptions::default()).await?;
    assert!(!outcome.interrupted);
    assert_eq!(
        outcome.pushed.len(),
        1,
        "the page unchanged on the server goes up: {outcome:?}"
    );
    assert!(
        serde_json::to_value(&outcome)?.get("interrupted").is_none(),
        "only there when true"
    );
    Ok(())
}
