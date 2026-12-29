use crate::checker::{report, Raw};
use crate::failure::{Failure, Result};
use crate::page_files::{append, find_file, page_file, page_id, read, relative_path};
use crate::site::{confed, exit_code, require_clean, result, run_json, stdout, Site};
use crate::test_space::TestSpace;
use serde_json::json;
use std::path::Path;
use std::time::Duration;

#[tokio::test]
#[ignore = "slow"]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one space, each step building on the last"
)]
async fn pages_are_created_renamed_moved_and_deleted() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let raw = Raw::new(&site).unwrap();

    run_json(&site, &ws, &["new", "Top Page", "--push", "--json"]).unwrap();
    let top = page_id(&ws.join("Top Page.md")).unwrap();
    let page = raw.read_page(&top).await.unwrap();
    assert!(
        page["parentId"].is_null(),
        "a top-level file is a page at the top: {page}"
    );

    for name in ["Child", "A", "B", "C"] {
        run_json(
            &site,
            &ws,
            &["new", &format!("Top Page/{name}"), "--push", "--json"],
        )
        .unwrap();
    }
    let id = |name: &str| page_id(&ws.join(format!("Top Page/{name}.md"))).unwrap();
    let (child, a, b) = (id("Child"), id("A"), id("B"));
    assert_eq!(
        raw.read_page(&child).await.unwrap()["parentId"],
        json!(top),
        "a child under its directory's page"
    );
    assert_eq!(
        read_children(&raw, &top).await.unwrap(),
        ["Child", "A", "B", "C"],
        "created in order"
    );

    set_title(&page_file(&ws, &child).unwrap(), "Child Renamed").unwrap();
    run_json(&site, &ws, &["push", "--json"]).unwrap();
    assert_eq!(
        raw.read_page(&child).await.unwrap()["title"],
        json!("Child Renamed")
    );

    run_json(
        &site,
        &ws,
        &[
            "mv",
            "Top Page/C.md",
            "--before",
            "Top Page/A.md",
            "--push",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(
        read_children(&raw, &top).await.unwrap(),
        ["Child Renamed", "C", "A", "B"],
        "--before"
    );
    run_json(
        &site,
        &ws,
        &[
            "mv",
            "Top Page/C.md",
            "--after",
            "Top Page/B.md",
            "--push",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(
        read_children(&raw, &top).await.unwrap(),
        ["Child Renamed", "A", "B", "C"],
        "--after"
    );

    let into = format!(
        "{}/B.md",
        relative_path(&ws, &page_file(&ws, &child).unwrap())
            .unwrap()
            .trim_end_matches(".md")
    );
    run_json(
        &site,
        &ws,
        &["mv", "Top Page/B.md", &into, "--push", "--json"],
    )
    .unwrap();
    assert_eq!(
        raw.read_page(&b).await.unwrap()["parentId"],
        json!(child),
        "moved under another page"
    );
    assert_eq!(
        read_children(&raw, &top).await.unwrap(),
        ["Child Renamed", "A", "C"]
    );

    run_json(&site, &ws, &["rm", "Top Page/A.md", "--json"]).unwrap();
    run_json(&site, &ws, &["push", "--json"]).unwrap();
    assert!(
        !is_gone(&raw, &a).await.unwrap(),
        "a push without --allow-delete deletes nothing"
    );
    run_json(&site, &ws, &["push", "--allow-delete", "--json"]).unwrap();
    assert!(
        is_gone(&raw, &a).await.unwrap(),
        "push --allow-delete deletes it"
    );

    run_json(
        &site,
        &ws,
        &[
            "rm",
            &relative_path(&ws, &page_file(&ws, &b).unwrap()).unwrap(),
            "--push",
            "--yes",
            "--json",
        ],
    )
    .unwrap();
    assert!(
        is_gone(&raw, &b).await.unwrap(),
        "rm --push deletes it at once"
    );

    require_clean(&site, &ws).unwrap();
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn someone_else_renames_moves_and_deletes_pages_with_local_edits() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let raw = Raw::new(&site).unwrap();

    for name in ["Renamed", "Moved", "Deleted", "Target"] {
        run_json(&site, &ws, &["new", name, "--push"]).unwrap();
    }
    let id = |name: &str| page_id(&ws.join(format!("{name}.md"))).unwrap();
    let (renamed, moved, deleted, target) =
        (id("Renamed"), id("Moved"), id("Deleted"), id("Target"));
    for name in ["Renamed", "Moved", "Deleted"] {
        append(
            &ws.join(format!("{name}.md")),
            &format!("A local line in {name}."),
        )
        .unwrap();
    }

    let storage = raw.read_storage(&renamed).await.unwrap();
    raw.update_page(&renamed, "Renamed Elsewhere", "storage", &storage)
        .await
        .unwrap();
    let (status, body) = raw
        .put(
            &format!("rest/api/content/{moved}/move/append/{target}"),
            json!({}),
        )
        .await
        .unwrap();
    assert!(status < 300, "moving: {status} {body}");
    let (status, body) = raw
        .delete(&format!("api/v2/pages/{deleted}"))
        .await
        .unwrap();
    assert!(status < 300, "deleting: {status} {body}");

    let out = confed(&site, &ws, &["pull", "--json"]).unwrap();
    assert_eq!(
        exit_code(&out),
        7,
        "a deleted page with local edits blocks it: {}",
        stdout(&out)
    );
    let pulled = result(&out).unwrap();
    let blocked: Vec<_> = pulled["skipped_dirty"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        blocked.iter().any(|s| s["page_id"] == json!(deleted)),
        "named: {pulled}"
    );
    let kept = page_file(&ws, &deleted).unwrap();
    assert!(
        read(&kept).unwrap().contains("A local line in Deleted."),
        "the edit is kept"
    );

    let renamed_file = page_file(&ws, &renamed).unwrap();
    assert!(
        read(&renamed_file).unwrap().contains("Renamed Elsewhere"),
        "{}",
        read(&renamed_file).unwrap()
    );
    assert!(
        read(&renamed_file)
            .unwrap()
            .contains("A local line in Renamed."),
        "merged"
    );
    let moved_file = page_file(&ws, &moved).unwrap();
    assert!(
        relative_path(&ws, &moved_file)
            .unwrap()
            .starts_with("Target/"),
        "the file follows: {}",
        moved_file.display()
    );
    assert!(
        read(&moved_file)
            .unwrap()
            .contains("A local line in Moved."),
        "merged"
    );

    let paths = [
        relative_path(&ws, &renamed_file).unwrap(),
        relative_path(&ws, &moved_file).unwrap(),
    ];
    run_json(&site, &ws, &["push", &paths[0], &paths[1], "--json"]).unwrap();
    let page = raw.read_page(&renamed).await.unwrap();
    assert_eq!(page["title"], json!("Renamed Elsewhere"));
    assert!(page["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .contains("A local line in Renamed."));
    let page = raw.read_page(&moved).await.unwrap();
    assert_eq!(page["parentId"], json!(target));
    assert!(page["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .contains("A local line in Moved."));
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn drafts_trashed_and_archived_pages_are_not_live() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let raw = Raw::new(&site).unwrap();
    let space_id = raw.read_space_id(&space.key).await.unwrap();
    let trashed = raw
        .create_page(&space_id, None, "To Be Trashed", "storage", "<p>Trash.</p>")
        .await
        .unwrap();
    let archived = raw
        .create_page(&space_id, None, "To Be Archived", "storage", "<p>Old.</p>")
        .await
        .unwrap();
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    assert!(find_file(&ws, &trashed).is_some() && find_file(&ws, &archived).is_some());

    let (status, made) = raw
        .post(
            "api/v2/pages",
            json!({
                "spaceId": space_id, "status": "draft", "title": "A Draft",
                "body": { "representation": "storage", "value": "<p>Not yet.</p>" },
            }),
        )
        .await
        .unwrap();
    assert!(status < 300, "a draft: {status} {made}");
    let draft = made["id"].as_str().unwrap().to_string();
    let (status, body) = raw
        .delete(&format!("api/v2/pages/{trashed}"))
        .await
        .unwrap();
    assert!(status < 300, "trashing: {status} {body}");
    let (status, body) = raw
        .post(
            "rest/api/content/archive",
            json!({"pages": [{"id": archived}]}),
        )
        .await
        .unwrap();
    assert!(status < 300, "archiving: {status} {body}");
    let mut done = false;
    for _ in 0..30 {
        let (_, page) = raw.get(&format!("api/v2/pages/{archived}")).await.unwrap();
        if page["status"] == json!("archived") {
            done = true;
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    assert!(done, "Cloud archived the page within a minute");

    run_json(&site, &ws, &["pull", "--json"]).unwrap();
    assert!(
        find_file(&ws, &draft).is_none(),
        "a draft is not a live page"
    );
    assert!(find_file(&ws, &trashed).is_none(), "a trashed page leaves");
    assert!(
        find_file(&ws, &archived).is_none(),
        "an archived page leaves"
    );
    let _ = raw
        .delete(&format!("api/v2/pages/{draft}?draft=true"))
        .await
        .unwrap();
    require_clean(&site, &ws).unwrap();
    report();
}

fn set_title(file: &Path, title: &str) -> Result {
    let text = read(file)?;
    let quoted = format!("title: '{}'", title.replace('\'', "''"));
    let old = text
        .lines()
        .find(|line| line.starts_with("title:"))
        .ok_or_else(|| Failure::new(format!("{} has no title:", file.display())))?;
    Ok(std::fs::write(file, text.replacen(old, &quoted, 1))?)
}

async fn read_children(raw: &Raw, id: &str) -> Result<Vec<String>> {
    let found = raw
        .read(&format!("api/v2/pages/{id}/children?limit=250"))
        .await?;
    let mut pages: Vec<(i64, String)> = found["results"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|page| {
            (
                page["childPosition"].as_i64().unwrap_or(0),
                page["title"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    pages.sort();
    Ok(pages.into_iter().map(|(_, title)| title).collect())
}

async fn is_gone(raw: &Raw, id: &str) -> Result<bool> {
    let (status, page) = raw.get(&format!("api/v2/pages/{id}")).await?;
    Ok(status == 404 || page["status"] != json!("current"))
}
