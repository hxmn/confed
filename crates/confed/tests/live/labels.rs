use crate::checker::{report, Raw};
use crate::failure::Result;
use crate::page_files::{page_id, read};
use crate::site::{confed, exit_code, require_clean, run_json, stderr, stdout, Site};
use crate::test_space::TestSpace;
use serde_json::json;
use std::path::Path;

#[tokio::test]
#[ignore = "slow"]
async fn labels_round_trip() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let raw = Raw::new(&site).unwrap();

    run_json(
        &site,
        &ws,
        &[
            "new",
            "Labelled",
            "--label",
            "Runbook",
            "--label",
            "Документ",
            "--push",
        ],
    )
    .unwrap();
    let file = ws.join("Labelled.md");
    let id = page_id(&file).unwrap();
    assert_eq!(
        read_labels(&raw, &id).await.unwrap(),
        ["runbook", "документ"],
        "stored lowercase"
    );
    require_clean(&site, &ws).unwrap();

    set_labels(&file, &["runbook"]).unwrap();
    run_json(&site, &ws, &["push", "--json"]).unwrap();
    assert_eq!(
        read_labels(&raw, &id).await.unwrap(),
        ["runbook"],
        "a removal is pushed"
    );

    let (status, body) = raw
        .post(
            &format!("rest/api/content/{id}/label"),
            json!([{"prefix": "global", "name": "from-server"}]),
        )
        .await
        .unwrap();
    assert!(status < 300, "adding a label: {status} {body}");
    run_json(&site, &ws, &["pull", "Labelled.md", "--json"]).unwrap();
    assert!(
        read(&file).unwrap().contains("from-server"),
        "pulled: {}",
        read(&file).unwrap()
    );
    require_clean(&site, &ws).unwrap();
    run_json(&site, &ws, &["fetch", "--json"]).unwrap();
    assert_eq!(
        read_labels(&raw, &id).await.unwrap(),
        ["from-server", "runbook"],
        "nothing wiped them"
    );

    set_labels(&file, &["runbook", "from-server", "two words"]).unwrap();
    let out = confed(&site, &ws, &["push", "--json"]).unwrap();
    assert_eq!(
        exit_code(&out),
        2,
        "a label with a space: {}{}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(
        read_labels(&raw, &id).await.unwrap(),
        ["from-server", "runbook"],
        "nothing was sent"
    );
    report();
}

fn set_labels(file: &Path, labels: &[&str]) -> Result {
    let text = read(file)?;
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    let mut fences = 0;
    let mut done = false;
    while let Some(line) = lines.next() {
        if line == "---" {
            fences += 1;
            if fences == 2 && !done {
                out.push("labels:".to_string());
                out.extend(labels.iter().map(|l| format!("  - '{l}'")));
                done = true;
            }
            out.push(line.to_string());
            continue;
        }
        if fences == 1 && !done && line.starts_with("labels:") {
            while lines
                .peek()
                .is_some_and(|l| l.trim_start().starts_with("- "))
            {
                lines.next();
            }
            out.push("labels:".to_string());
            out.extend(labels.iter().map(|l| format!("  - '{l}'")));
            done = true;
            continue;
        }
        out.push(line.to_string());
    }
    Ok(std::fs::write(file, out.join("\n") + "\n")?)
}

async fn read_labels(raw: &Raw, id: &str) -> Result<Vec<String>> {
    let found = raw.read(&format!("api/v2/pages/{id}/labels")).await?;
    let mut names: Vec<String> = found["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|label| label["name"].as_str().map(str::to_string))
        .collect();
    names.sort();
    Ok(names)
}
