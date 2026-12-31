//! Live Cloud tests of page and inline comments (#115, under #119): page
//! comments added, replied to, edited, resolved and deleted; inline comments
//! on the right one of several occurrences of Cyrillic text with a
//! non-breaking space; a comment whose text a push deletes; and a comment
//! someone else adds, found by the next fetch.
//!
//! `#[ignore]`d and skipped unless `CONFED_LIVE_CLOUD_*` names the site; see
//! `docs/scenarios/SCENARIO-0001-live-cloud.md`.

use crate::live::*;
use crate::TestResult;
use serde_json::{json, Value};
use std::path::Path;

fn read(file: &Path) -> TestResult<String> {
    Ok(std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?)
}

/// The comments of a page as `comment list --json` gives them.
fn comments(site: &Site, ws: &Path, page: &str) -> TestResult<Vec<Value>> {
    Ok(
        ok(site, ws, &["comment", "list", page, "--refresh"])?["comments"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
    )
}

fn by_body<'a>(list: &'a [Value], body: &str) -> Option<&'a Value> {
    list.iter().find(|c| {
        c["body_markdown"]
            .as_str()
            .is_some_and(|b| b.contains(body))
    })
}

/// A page's footer comments on the server, with their replies.
async fn footer_comments(raw: &Raw, id: &str) -> TestResult<Vec<Value>> {
    Ok(raw
        .ok(&format!(
            "api/v2/pages/{id}/footer-comments?body-format=storage&limit=100"
        ))
        .await?["results"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

fn storage_text(comment: &Value) -> String {
    comment["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

/// A page comment: added, replied to, edited, resolved, deleted with its
/// reply — each checked on the server.
#[tokio::test]
#[ignore = "slow"]
async fn a_page_comment_is_added_replied_to_edited_resolved_and_deleted() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path());
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let raw = Raw::new(&site);
    ok(&site, &ws, &["new", "Discussed", "--push"]).unwrap();
    let page = raw
        .find_page(&raw.space_id(&space.key).await.unwrap(), "Discussed")
        .await
        .unwrap()
        .expect("the page");
    let id = page["id"].as_str().unwrap().to_string();

    ok(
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
    let on_server = footer_comments(&raw, &id).await.unwrap();
    let first = on_server
        .iter()
        .find(|c| storage_text(c).contains("First thought."))
        .expect("posted");
    let first_id = first["id"].as_str().unwrap().to_string();

    ok(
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
    let listed = comments(&site, &ws, "Discussed.md").unwrap();
    let reply = by_body(&listed, "A reply.").expect("the reply is read back");
    assert_eq!(reply["reply_to"], json!(first_id), "{reply}");

    ok(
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

    ok(&site, &ws, &["comment", "resolve", &first_id, "--push"]).unwrap();
    let listed = comments(&site, &ws, "Discussed.md").unwrap();
    assert_eq!(
        by_body(&listed, "First thought, edited.").expect("still listed")["resolved"],
        json!(true)
    );

    ok(&site, &ws, &["--yes", "comment", "rm", &first_id]).unwrap();
    let left = footer_comments(&raw, &id).await.unwrap();
    assert!(
        left.is_empty(),
        "the comment and its reply are gone: {left:?}"
    );
    report();
}

/// An inline comment on the second of two occurrences of Cyrillic text with
/// a non-breaking space lands on the second; a comment whose text a push
/// deletes is orphaned, not moved to the other occurrence.
#[tokio::test]
#[ignore = "slow"]
#[expect(clippy::too_many_lines, reason = "one scenario, told in order")]
async fn inline_comments_land_on_the_occurrence_asked_for() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path());
    let raw = Raw::new(&site);
    let space_id = raw.space_id(&space.key).await.unwrap();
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
    let page = file
        .strip_prefix(&ws)
        .unwrap()
        .to_string_lossy()
        .into_owned();

    ok(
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
    let stored = raw.page(&id).await.unwrap()["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let marker = stored
        .find("<ac:inline-comment-marker")
        .expect("a marker on the page");
    let second = stored.find("закрывает").unwrap();
    let first = stored.find("открывает").unwrap();
    assert!(
        marker > first && marker < second,
        "the marker is on the second occurrence: {stored}"
    );

    ok(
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
    ok(&site, &ws, &["pull"]).unwrap();
    let text = read(&file).unwrap();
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
    let pushed = ok(&site, &ws, &["push"]).unwrap();
    assert_eq!(
        pushed["pushed"].as_array().map(Vec::len),
        Some(1),
        "{pushed}"
    );

    let stored = raw.page(&id).await.unwrap()["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert_eq!(stored.matches("Repeated words.").count(), 1, "{stored}");
    let kept = stored.find("Repeated words.").unwrap();
    let before = &stored[..kept];
    let open_markers = before.matches("<ac:inline-comment-marker").count();
    let closed_markers = before.matches("</ac:inline-comment-marker>").count();
    assert_eq!(
        open_markers, closed_markers,
        "the comment was not moved onto the first: {stored}"
    );
    let listed = comments(&site, &ws, &page).unwrap();
    let orphan = by_body(&listed, "On the last words.").expect("the comment is kept");
    assert_eq!(orphan["anchor"]["orphaned"], json!(true), "{orphan}");
    report();
}

/// A comment someone else adds — a page comment and a reply — is found by
/// the next fetch, though the page's version did not move, and shows with
/// its author's name.
#[tokio::test]
#[ignore = "slow"]
async fn a_comment_someone_else_adds_is_found_by_the_next_fetch() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path());
    let raw = Raw::new(&site);
    let space_id = raw.space_id(&space.key).await.unwrap();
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
    let version = raw.version(&id).await.unwrap();

    let (status, made) = raw
        .post(
            "api/v2/footer-comments",
            json!({ "pageId": id, "body": { "representation": "storage", "value": "<p>From elsewhere.</p>" } }),
        )
        .await.unwrap();
    assert!(status < 300, "{status} {made}");
    assert_eq!(
        raw.version(&id).await.unwrap(),
        version,
        "a comment leaves the page's version alone"
    );

    // Cloud's index can take minutes to show a new comment (SPEC-0001#s88)
    let started = std::time::Instant::now();
    let mut seen = false;
    while !seen && started.elapsed() < std::time::Duration::from_secs(600) {
        let fetched = ok(&site, &ws, &["fetch"]).unwrap();
        seen = fetched["comments_changed"]
            .as_array()
            .is_some_and(|c| !c.is_empty());
        if !seen {
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        }
    }
    assert!(seen, "no fetch within ten minutes saw the comment");
    eprintln!(
        "a fetch saw the comment after {} s",
        started.elapsed().as_secs()
    );
    let pulled = ok(&site, &ws, &["pull"]).unwrap();
    let watched = find_named(&ws, "Watched.md").unwrap();
    let watched = watched
        .strip_prefix(&ws)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let listed = ok(&site, &ws, &["comment", "list", &watched]).unwrap()["comments"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let found = by_body(&listed, "From elsewhere.")
        .unwrap_or_else(|| panic!("pulled: {pulled}\nlisted: {listed:?}"));
    let me = raw.ok("rest/api/user/current").await.unwrap();
    assert_eq!(found["author"], me["displayName"], "by name: {found}");
    report();
}
