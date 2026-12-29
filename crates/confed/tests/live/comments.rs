use crate::checker::{report, Raw};
use crate::failure::Result;
use crate::page_files::{find_named, read, relative_path};
use crate::site::{run_json, Site};
use crate::test_space::TestSpace;
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

#[tokio::test]
#[ignore = "slow"]
async fn a_page_comment_is_added_replied_to_edited_resolved_and_deleted() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let raw = Raw::new(&site).unwrap();
    run_json(&site, &ws, &["new", "Discussed", "--push"]).unwrap();
    let page = raw
        .find_page(&raw.read_space_id(&space.key).await.unwrap(), "Discussed")
        .await
        .unwrap()
        .expect("the page");
    let id = page["id"].as_str().unwrap().to_string();

    run_json(
        &site,
        &ws,
        &[
            "comment",
            "add",
            "Discussed.md",
            "-m",
            "First thought.",
            "--push",
        ],
    )
    .unwrap();
    let on_server = read_footer_comments(&raw, &id).await.unwrap();
    let first = on_server
        .iter()
        .find(|c| storage_text(c).contains("First thought."))
        .expect("posted");
    let first_id = first["id"].as_str().unwrap().to_string();

    run_json(
        &site,
        &ws,
        &["comment", "reply", &first_id, "-m", "A reply.", "--push"],
    )
    .unwrap();
    let (status, replies) = raw
        .get(&format!(
            "api/v2/footer-comments/{first_id}/children?body-format=storage"
        ))
        .await
        .unwrap();
    assert_eq!(status, 200, "{replies}");
    let replies = replies["results"].as_array().cloned().unwrap_or_default();
    assert!(
        replies.iter().any(|r| storage_text(r).contains("A reply.")),
        "the reply is under it: {replies:?}"
    );
    let listed = list_comments(&site, &ws, "Discussed.md").unwrap();
    let reply = by_body(&listed, "A reply.").expect("the reply is read back");
    assert_eq!(reply["reply_to"], json!(first_id), "{reply}");

    run_json(
        &site,
        &ws,
        &["comment", "edit", &first_id, "-m", "First thought, edited."],
    )
    .unwrap();
    let (_, edited) = raw
        .get(&format!(
            "api/v2/footer-comments/{first_id}?body-format=storage"
        ))
        .await
        .unwrap();
    assert!(
        storage_text(&edited).contains("First thought, edited."),
        "{edited}"
    );

    run_json(&site, &ws, &["comment", "resolve", &first_id, "--push"]).unwrap();
    let listed = list_comments(&site, &ws, "Discussed.md").unwrap();
    assert_eq!(
        by_body(&listed, "First thought, edited.").expect("still listed")["resolved"],
        json!(true)
    );

    run_json(&site, &ws, &["--yes", "comment", "rm", &first_id]).unwrap();
    let left = read_footer_comments(&raw, &id).await.unwrap();
    assert!(
        left.is_empty(),
        "the comment and its reply are gone: {left:?}"
    );
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn inline_comments_land_on_the_occurrence_asked_for() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let raw = Raw::new(&site).unwrap();
    let space_id = raw.read_space_id(&space.key).await.unwrap();
    let id = raw
        .create_page(
            &space_id,
            None,
            "Phrases",
            "storage",
            "<p>Фраза&nbsp;один открывает.</p><p>Фраза&nbsp;один закрывает.</p>\
             <p>Repeated words.</p><p>Repeated words.</p>",
        )
        .await
        .unwrap();
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let file = find_named(&ws, "Phrases.md").unwrap();
    let page = relative_path(&ws, &file).unwrap();

    run_json(
        &site,
        &ws,
        &[
            "comment",
            "add",
            &page,
            "-m",
            "On the second.",
            "--anchor",
            "Фраза\u{a0}один",
            "--occurrence",
            "2",
            "--push",
        ],
    )
    .unwrap();
    let stored = raw.read_storage(&id).await.unwrap();
    let marker = stored
        .find("<ac:inline-comment-marker")
        .expect("a marker on the page");
    let second = stored.find("закрывает").unwrap();
    let first = stored.find("открывает").unwrap();
    assert!(
        marker > first && marker < second,
        "the marker is on the second occurrence: {stored}"
    );

    run_json(
        &site,
        &ws,
        &[
            "comment",
            "add",
            &page,
            "-m",
            "On the last words.",
            "--anchor",
            "Repeated words.",
            "--occurrence",
            "2",
            "--push",
        ],
    )
    .unwrap();
    run_json(&site, &ws, &["pull"]).unwrap();
    let text = read(&file).unwrap();
    // A mark at a line's start goes in after its first letter, so match the rest (ADR-0021#d173)
    let edited: String = text
        .split_inclusive('\n')
        .filter(|line| !line.contains("On the last words."))
        .collect();
    assert_eq!(
        edited.matches("epeated words.").count(),
        1,
        "one paragraph gone:\n{edited}"
    );
    std::fs::write(&file, edited).unwrap();
    let pushed = run_json(&site, &ws, &["push"]).unwrap();
    assert_eq!(
        pushed["pushed"].as_array().map(Vec::len),
        Some(1),
        "{pushed}"
    );

    let stored = raw.read_storage(&id).await.unwrap();
    assert_eq!(stored.matches("Repeated words.").count(), 1, "{stored}");
    let kept = stored.find("Repeated words.").unwrap();
    let before = &stored[..kept];
    let open_markers = before.matches("<ac:inline-comment-marker").count();
    let closed_markers = before.matches("</ac:inline-comment-marker>").count();
    assert_eq!(
        open_markers, closed_markers,
        "the comment was not moved onto the first: {stored}"
    );
    let listed = list_comments(&site, &ws, &page).unwrap();
    let orphan = by_body(&listed, "On the last words.").expect("the comment is kept");
    assert_eq!(orphan["anchor"]["orphaned"], json!(true), "{orphan}");
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn a_comment_someone_else_adds_is_found_by_the_next_fetch() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let raw = Raw::new(&site).unwrap();
    let space_id = raw.read_space_id(&space.key).await.unwrap();
    let id = raw
        .create_page(
            &space_id,
            None,
            "Watched",
            "storage",
            "<p>Watched page.</p>",
        )
        .await
        .unwrap();
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let version = raw.read_version(&id).await.unwrap();

    let (status, made) = raw
        .post(
            "api/v2/footer-comments",
            json!({ "pageId": id, "body": { "representation": "storage", "value": "<p>From elsewhere.</p>" } }),
        )
        .await.unwrap();
    assert!(status < 300, "{status} {made}");
    assert_eq!(
        raw.read_version(&id).await.unwrap(),
        version,
        "a comment leaves the page's version alone"
    );

    // Cloud's search shows a new comment only after seconds or minutes (SPEC-0002#s47)
    let started = Instant::now();
    let mut seen = false;
    while !seen && started.elapsed() < Duration::from_secs(600) {
        let fetched = run_json(&site, &ws, &["fetch"]).unwrap();
        seen = fetched["comments_changed"]
            .as_array()
            .is_some_and(|c| !c.is_empty());
        if !seen {
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    }
    assert!(seen, "no fetch within ten minutes saw the comment");
    eprintln!(
        "a fetch saw the comment after {} s",
        started.elapsed().as_secs()
    );
    let pulled = run_json(&site, &ws, &["pull"]).unwrap();
    let watched = find_named(&ws, "Watched.md").unwrap();
    let watched = relative_path(&ws, &watched).unwrap();
    let listed = run_json(&site, &ws, &["comment", "list", &watched]).unwrap()["comments"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let found = by_body(&listed, "From elsewhere.")
        .unwrap_or_else(|| panic!("pulled: {pulled}\nlisted: {listed:?}"));
    let me = raw.read("rest/api/user/current").await.unwrap();
    assert_eq!(found["author"], me["displayName"], "by name: {found}");
    report();
}

fn list_comments(site: &Site, ws: &Path, page: &str) -> Result<Vec<Value>> {
    let listed = run_json(site, ws, &["comment", "list", page, "--refresh"])?;
    Ok(listed["comments"].as_array().cloned().unwrap_or_default())
}

fn by_body<'a>(list: &'a [Value], body: &str) -> Option<&'a Value> {
    list.iter().find(|c| {
        c["body_markdown"]
            .as_str()
            .is_some_and(|b| b.contains(body))
    })
}

async fn read_footer_comments(raw: &Raw, id: &str) -> Result<Vec<Value>> {
    let route = format!("api/v2/pages/{id}/footer-comments?body-format=storage&limit=100");
    let found = raw.read(&route).await?;
    Ok(found["results"].as_array().cloned().unwrap_or_default())
}

fn storage_text(comment: &Value) -> String {
    comment["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .to_string()
}
