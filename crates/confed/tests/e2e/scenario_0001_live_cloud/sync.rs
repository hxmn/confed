//! Live Cloud tests of the sync round trip (#113, under #119): pages created,
//! renamed, moved and deleted; labels; attachments; another person's
//! renames, moves and deletions of pages with local edits; drafts, trashed
//! and archived pages.
//!
//! `#[ignore]`d and skipped unless `CONFED_LIVE_CLOUD_*` names the site; see
//! `docs/scenarios/SCENARIO-0001-live-cloud.md`. "Someone else" is the same account acting through
//! [`Raw`], and every assertion about the server is made through it.

use crate::live::*;
use crate::TestResult;
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The `page_id` in a page file's `confed:` block.
fn page_id(file: &Path) -> TestResult<String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let id = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("page_id:"))
        .ok_or_else(|| format!("{} has no page_id:\n{text}", file.display()))?;
    Ok(id
        .trim()
        .trim_matches(|c| c == '\'' || c == '"')
        .to_string())
}

/// The Markdown file of a page in the workspace, wherever it is.
fn find_file(ws: &Path, id: &str) -> Option<PathBuf> {
    let mut dirs = vec![ws.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() && !name.starts_with('.') {
                dirs.push(path);
            } else if path.extension().is_some_and(|x| x == "md") && !name.ends_with(".comments.md")
            {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let mine = text.lines().any(|l| {
                    l.trim()
                        .strip_prefix("page_id:")
                        .is_some_and(|v| v.trim().trim_matches(|c| c == '\'' || c == '"') == id)
                });
                if mine {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn file_of(ws: &Path, id: &str) -> TestResult<PathBuf> {
    Ok(find_file(ws, id).ok_or_else(|| format!("no file for page {id} in {}", ws.display()))?)
}

/// The workspace-relative path of a file, as confed takes it.
fn rel(ws: &Path, file: &Path) -> TestResult<String> {
    Ok(file.strip_prefix(ws)?.to_string_lossy().replace('\\', "/"))
}

/// Replace the frontmatter's `title:`.
fn set_title(file: &Path, title: &str) -> TestResult {
    let text = std::fs::read_to_string(file)?;
    let mut done = false;
    let out: Vec<String> = text
        .lines()
        .map(|l| {
            if !done && l.starts_with("title:") {
                done = true;
                format!("title: '{}'", title.replace('\'', "''"))
            } else {
                l.to_string()
            }
        })
        .collect();
    assert!(done, "{} has no title:", file.display());
    std::fs::write(file, out.join("\n") + "\n")?;
    Ok(())
}

/// Replace the frontmatter's `labels:` list.
fn set_labels(file: &Path, labels: &[&str]) -> TestResult {
    let text = std::fs::read_to_string(file)?;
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
    std::fs::write(file, out.join("\n") + "\n")?;
    Ok(())
}

fn append(file: &Path, text: &str) -> TestResult {
    let mut body = std::fs::read_to_string(file)?;
    let _ = write!(body, "\n{text}\n");
    std::fs::write(file, body)?;
    Ok(())
}

fn read(file: &Path) -> TestResult<String> {
    Ok(std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?)
}

/// The titles of a page's children, in the server's order.
async fn children(raw: &Raw, id: &str) -> TestResult<Vec<String>> {
    let found = raw
        .ok(&format!("api/v2/pages/{id}/children?limit=250"))
        .await?;
    let mut kids: Vec<(i64, String)> = found["results"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|c| {
            (
                c["childPosition"].as_i64().unwrap_or(0),
                c["title"].as_str().unwrap_or("").into(),
            )
        })
        .collect();
    kids.sort();
    Ok(kids.into_iter().map(|(_, t)| t).collect())
}

/// Whether a page is gone from the space: trashed, or not there at all.
async fn gone(raw: &Raw, id: &str) -> TestResult<bool> {
    let (status, page) = raw.get(&format!("api/v2/pages/{id}")).await?;
    Ok(status == 404 || page["status"] != json!("current"))
}

async fn labels(raw: &Raw, id: &str) -> TestResult<Vec<String>> {
    let found = raw.ok(&format!("api/v2/pages/{id}/labels")).await?;
    let mut names: Vec<String> = found["results"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|l| l["name"].as_str().map(str::to_string))
        .collect();
    names.sort();
    Ok(names)
}

fn clean(site: &Site, ws: &Path) -> TestResult {
    let status = ok(site, ws, &["status", "--fetch", "--json"])?;
    assert_eq!(
        status["clean"],
        json!(true),
        "the workspace is in step: {status}"
    );
    Ok(())
}

/// `new` at the top and under a page, a rename, `mv --before/--after` and a
/// move under another parent, and `rm` with and without `--allow-delete`.
#[tokio::test]
#[ignore = "slow"]
#[expect(clippy::too_many_lines, reason = "one scenario, told in order")]
async fn pages_are_created_renamed_moved_and_deleted() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path());
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let raw = Raw::new(&site);

    ok(&site, &ws, &["new", "Top Page", "--push", "--json"]).unwrap();
    let top = page_id(&ws.join("Top Page.md")).unwrap();
    let page = raw.page(&top).await.unwrap();
    assert!(
        page["parentId"].is_null(),
        "a top-level file is a page at the top: {page}"
    );

    for name in ["Child", "A", "B", "C"] {
        ok(
            &site,
            &ws,
            &["new", &format!("Top Page/{name}"), "--push", "--json"],
        )
        .unwrap();
    }
    let id = |name: &str| page_id(&ws.join(format!("Top Page/{name}.md"))).unwrap();
    let (child, a, b) = (id("Child"), id("A"), id("B"));
    assert_eq!(
        raw.page(&child).await.unwrap()["parentId"],
        json!(top),
        "a child under its directory's page"
    );
    assert_eq!(
        children(&raw, &top).await.unwrap(),
        ["Child", "A", "B", "C"],
        "created in order"
    );

    set_title(&file_of(&ws, &child).unwrap(), "Child Renamed").unwrap();
    ok(&site, &ws, &["push", "--json"]).unwrap();
    assert_eq!(
        raw.page(&child).await.unwrap()["title"],
        json!("Child Renamed")
    );

    ok(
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
        children(&raw, &top).await.unwrap(),
        ["Child Renamed", "C", "A", "B"],
        "--before"
    );
    ok(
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
        children(&raw, &top).await.unwrap(),
        ["Child Renamed", "A", "B", "C"],
        "--after"
    );

    let into = format!(
        "{}/B.md",
        rel(&ws, &file_of(&ws, &child).unwrap())
            .unwrap()
            .trim_end_matches(".md")
    );
    ok(
        &site,
        &ws,
        &["mv", "Top Page/B.md", &into, "--push", "--json"],
    )
    .unwrap();
    assert_eq!(
        raw.page(&b).await.unwrap()["parentId"],
        json!(child),
        "moved under another page"
    );
    assert_eq!(
        children(&raw, &top).await.unwrap(),
        ["Child Renamed", "A", "C"]
    );

    ok(&site, &ws, &["rm", "Top Page/A.md", "--json"]).unwrap();
    ok(&site, &ws, &["push", "--json"]).unwrap();
    assert!(
        !gone(&raw, &a).await.unwrap(),
        "a push without --allow-delete deletes nothing"
    );
    ok(&site, &ws, &["push", "--allow-delete", "--json"]).unwrap();
    assert!(
        gone(&raw, &a).await.unwrap(),
        "push --allow-delete deletes it"
    );

    ok(
        &site,
        &ws,
        &[
            "rm",
            &rel(&ws, &file_of(&ws, &b).unwrap()).unwrap(),
            "--push",
            "--yes",
            "--json",
        ],
    )
    .unwrap();
    assert!(
        gone(&raw, &b).await.unwrap(),
        "rm --push deletes it at once"
    );

    clean(&site, &ws).unwrap();
    report();
}

/// Labels: mixed case and non-ASCII are stored lowercase and written back,
/// a removal is pushed, a label added on the server is pulled, nothing
/// confed lists wipes them, and a label with a space is refused.
#[tokio::test]
#[ignore = "slow"]
async fn labels_round_trip() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path());
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let raw = Raw::new(&site);

    ok(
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
        labels(&raw, &id).await.unwrap(),
        ["runbook", "документ"],
        "stored lowercase"
    );
    clean(&site, &ws).unwrap();

    set_labels(&file, &["runbook"]).unwrap();
    ok(&site, &ws, &["push", "--json"]).unwrap();
    assert_eq!(
        labels(&raw, &id).await.unwrap(),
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
    ok(&site, &ws, &["pull", "Labelled.md", "--json"]).unwrap();
    assert!(
        read(&file).unwrap().contains("from-server"),
        "pulled: {}",
        read(&file).unwrap()
    );
    clean(&site, &ws).unwrap();
    ok(&site, &ws, &["fetch", "--json"]).unwrap();
    assert_eq!(
        labels(&raw, &id).await.unwrap(),
        ["from-server", "runbook"],
        "nothing wiped them"
    );

    set_labels(&file, &["runbook", "from-server", "two words"]).unwrap();
    let out = confed(&site, &ws, &["push", "--json"]);
    assert_eq!(
        code(&out),
        2,
        "a label with a space: {}{}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(
        labels(&raw, &id).await.unwrap(),
        ["from-server", "runbook"],
        "nothing was sent"
    );
    report();
}

/// A 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

/// 20 MB that do not compress.
fn big() -> Vec<u8> {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    (0..20 * 1024 * 1024)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[3]
        })
        .collect()
}

/// The files in a sidecar, by name.
fn sidecar(dir: &Path) -> TestResult<Vec<(String, Vec<u8>)>> {
    let mut files: Vec<_> = std::fs::read_dir(dir)?
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| {
            Ok((
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path())?,
            ))
        })
        .collect::<TestResult<_>>()?;
    files.sort();
    Ok(files)
}

/// Attachments: names with a space, Cyrillic and characters Windows cannot
/// have; a 20 MB file; an image the body shows; a new version; a deletion;
/// and a second clone that gets the same bytes.
#[tokio::test]
#[ignore = "slow"]
#[expect(clippy::too_many_lines, reason = "one scenario, told in order")]
async fn attachments_round_trip() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path());
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let raw = Raw::new(&site);

    ok(&site, &ws, &["new", "Files", "--push"]).unwrap();
    let id = page_id(&ws.join("Files.md")).unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir(&src).unwrap();
    let mut names = vec!["plan v1.txt", "Отчёт.txt", "pic.png", "big.bin"];
    if cfg!(unix) {
        names.push("a:b?.txt");
    }
    for name in &names {
        let bytes = match *name {
            "pic.png" => PNG.to_vec(),
            "big.bin" => big(),
            other => format!("{other}\n").into_bytes(),
        };
        std::fs::write(src.join(name), bytes).unwrap();
    }
    let paths: Vec<String> = names
        .iter()
        .map(|n| src.join(n).to_string_lossy().into_owned())
        .collect();
    let mut args = vec!["attach", "Files.md"];
    args.extend(paths.iter().map(String::as_str));
    args.push("--json");
    ok(&site, &ws, &args).unwrap();
    append(&ws.join("Files.md"), "![](.Files/pic.png)").unwrap();
    ok(&site, &ws, &["push", "--json"]).unwrap();

    let listed = raw
        .ok(&format!("api/v2/pages/{id}/attachments?limit=50"))
        .await
        .unwrap();
    let on_server: Vec<&Value> = listed["results"].as_array().unwrap().iter().collect();
    let mut titles: Vec<&str> = on_server
        .iter()
        .filter_map(|a| a["title"].as_str())
        .collect();
    titles.sort_unstable();
    let mut want = names.clone();
    want.sort_unstable();
    assert_eq!(titles, want, "every file uploaded under its own name");
    let size_of = |name: &str| {
        on_server
            .iter()
            .find(|a| a["title"] == json!(name))
            .and_then(|a| a["fileSize"].as_u64())
    };
    assert_eq!(size_of("big.bin"), Some(20 * 1024 * 1024));
    let body = raw.page(&id).await.unwrap()["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(
        body.contains("ri:filename=\"pic.png\""),
        "the body shows the image: {body}"
    );
    clean(&site, &ws).unwrap();

    std::fs::write(ws.join(".Files/plan v1.txt"), "plan, second version\n").unwrap();
    ok(&site, &ws, &["push", "--json"]).unwrap();
    let listed = raw
        .ok(&format!("api/v2/pages/{id}/attachments?limit=50"))
        .await
        .unwrap();
    let plan = listed["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == json!("plan v1.txt"))
        .cloned();
    assert_eq!(
        plan.unwrap()["version"]["number"],
        json!(2),
        "a new version, not a new file"
    );

    let ws2 = space.clone_into(dir.path(), "ws2").unwrap();
    assert_eq!(
        sidecar(&ws2.join(".Files")).unwrap(),
        sidecar(&ws.join(".Files")).unwrap(),
        "the same bytes come back"
    );

    ok(
        &site,
        &ws,
        &[
            "attach",
            "Files.md",
            "--rm",
            "plan v1.txt",
            "--push",
            "--json",
        ],
    )
    .unwrap();
    let listed = raw
        .ok(&format!("api/v2/pages/{id}/attachments?limit=50"))
        .await
        .unwrap();
    assert!(
        !listed["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["title"] == json!("plan v1.txt")),
        "deleted on the server"
    );
    clean(&site, &ws).unwrap();
    report();
}

/// Someone else renames, moves and deletes three pages that have local
/// edits. The rename and the move merge with the edit, which a push then
/// sends; the deletion stops `pull` for that page only (exit 7, named in
/// `skipped_dirty`), and its file keeps the edit.
#[expect(
    clippy::too_many_lines,
    reason = "one page goes through every change in turn"
)]
#[tokio::test]
#[ignore = "slow"]
async fn someone_else_renames_moves_and_deletes_pages_with_local_edits() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path());
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let raw = Raw::new(&site);

    for name in ["Renamed", "Moved", "Deleted", "Target"] {
        ok(&site, &ws, &["new", name, "--push"]).unwrap();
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

    let storage = raw.page(&renamed).await.unwrap()["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .to_string();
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

    let out = confed(&site, &ws, &["pull", "--json"]);
    assert_eq!(
        code(&out),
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
    let kept = file_of(&ws, &deleted).unwrap();
    assert!(
        read(&kept).unwrap().contains("A local line in Deleted."),
        "the edit is kept"
    );

    let renamed_file = file_of(&ws, &renamed).unwrap();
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
    let moved_file = file_of(&ws, &moved).unwrap();
    assert!(
        rel(&ws, &moved_file).unwrap().starts_with("Target/"),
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
        rel(&ws, &renamed_file).unwrap(),
        rel(&ws, &moved_file).unwrap(),
    ];
    ok(&site, &ws, &["push", &paths[0], &paths[1], "--json"]).unwrap();
    let page = raw.page(&renamed).await.unwrap();
    assert_eq!(page["title"], json!("Renamed Elsewhere"));
    assert!(page["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .contains("A local line in Renamed."));
    let page = raw.page(&moved).await.unwrap();
    assert_eq!(page["parentId"], json!(target));
    assert!(page["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .contains("A local line in Moved."));
    report();
}

/// A draft never reaches the workspace, and a page trashed or archived on
/// the server leaves it.
#[tokio::test]
#[ignore = "slow"]
async fn drafts_trashed_and_archived_pages_are_not_live() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path());
    let raw = Raw::new(&site);
    let space_id = raw.space_id(&space.key).await.unwrap();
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

    ok(&site, &ws, &["pull", "--json"]).unwrap();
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
    clean(&site, &ws).unwrap();
    report();
}

/// The scale space: 20 sections of 30 pages, the first 200 pages under the
/// sections with one attachment each.
const SECTIONS: usize = 20;
const PER_SECTION: usize = 29;
const SCALE_PAGES: usize = SECTIONS * (1 + PER_SECTION);
const SCALE_FILES: usize = 200;

/// How many pages a space has, through the v2 listing.
async fn page_count(raw: &Raw, space_id: &str) -> TestResult<usize> {
    let mut path = format!("api/v2/spaces/{space_id}/pages?limit=250");
    let mut count = 0;
    loop {
        let page = raw.ok(&path).await?;
        count += page["results"].as_array().map_or(0, Vec::len);
        match page["_links"]["next"].as_str() {
            Some(next) => path = next.trim_start_matches("/wiki/").to_string(),
            None => return Ok(count),
        }
    }
}

/// Make the scale space, or finish making it, through confed: one push of
/// every page and attachment.
async fn ensure_scale_space(site: &Site, raw: &Raw, dir: &Path) -> TestResult {
    if raw.get(&format!("rest/api/space/{SCALE_KEY}")).await?.0 == 404 {
        ok(
            site,
            dir,
            &[
                "space",
                "create",
                SCALE_KEY,
                "--name",
                "confed live test, scale",
                "--description",
                "Made by the confed test suite for its scale test, and kept; the sweep leaves it.",
                "-y",
            ],
        )?;
    }
    let space_id = raw.space_id(SCALE_KEY).await?;
    if page_count(raw, &space_id).await? > SCALE_PAGES {
        return Ok(());
    }
    let ws = dir.join("seed");
    ok(
        site,
        dir,
        &["clone", SCALE_KEY, "seed", "--credential-store", "sqlite"],
    )?;
    let mut files = 0;
    for s in 1..=SECTIONS {
        let section = format!("Section {s:02}");
        let file = ws.join(format!("{section}.md"));
        if !file.exists() {
            std::fs::write(
                &file,
                format!("---\ntitle: {section}\n---\n\nPages of {section}.\n"),
            )?;
        }
        std::fs::create_dir_all(ws.join(&section))?;
        for p in 1..=PER_SECTION {
            let title = format!("Page {s:02}-{p:02}");
            let file = ws.join(&section).join(format!("{title}.md"));
            if !file.exists() {
                let body = format!("---\ntitle: {title}\n---\n\nText of {title}.\n");
                std::fs::write(&file, body)?;
            }
            if files < SCALE_FILES {
                let sidecar = ws.join(&section).join(format!(".{title}"));
                std::fs::create_dir_all(&sidecar)?;
                std::fs::write(
                    sidecar.join(format!("note-{s:02}-{p:02}.txt")),
                    title.as_bytes(),
                )?;
                files += 1;
            }
        }
    }
    ok(site, &ws, &["push"])?;
    Ok(())
}

/// A large space (#113): a clone of ~600 pages and 200 attachments finishes
/// with the default pacing, any 429 retried, with each page once, and a fetch
/// after one edit on the server downloads that page's body only. Prints the clone's wall
/// time and request count. Slow, so it runs only with
/// `CONFED_LIVE_CLOUD_SCALE=1`; the space it makes is kept for the next run.
#[tokio::test]
#[ignore = "slow"]
#[expect(clippy::too_many_lines, reason = "one scenario, told in order")]
async fn a_large_space_clones_through_the_rate_limit() {
    let Some(site) = site() else { return };
    if std::env::var("CONFED_LIVE_CLOUD_SCALE").ok().as_deref() != Some("1") {
        eprintln!("skipped: set CONFED_LIVE_CLOUD_SCALE=1 to run the scale test");
        return;
    }
    let raw = Raw::new(&site);
    let dir = tempfile::tempdir().unwrap();
    ensure_scale_space(&site, &raw, dir.path()).await.unwrap();

    let started = std::time::Instant::now();
    let out = confed(
        &site,
        dir.path(),
        &[
            "clone",
            SCALE_KEY,
            "big",
            "--credential-store",
            "sqlite",
            "--json",
            "--log",
            "confed::http=debug",
        ],
    );
    let took = started.elapsed();
    assert_eq!(code(&out), 0, "clone: {}", stdout(&out));
    let log = stderr(&out);
    let responses: Vec<&str> = log
        .lines()
        .filter(|l| l.contains(" response status="))
        .collect();
    let requests = responses.len();
    let mut routes: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::default();
    for line in &responses {
        let route = line
            .split("context=\"")
            .nth(1)
            .and_then(|c| c.split('"').next())
            .unwrap_or("?");
        let route: String = route
            .split('?')
            .next()
            .unwrap_or(route)
            .split('/')
            .map(|seg| {
                if seg.chars().any(|c| c.is_ascii_digit()) {
                    "N"
                } else {
                    seg
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        *routes.entry(route).or_default() += 1;
    }
    let mut busiest: Vec<_> = routes.into_iter().collect();
    busiest.sort_by_key(|b| std::cmp::Reverse(b.1));
    for (route, n) in busiest.iter().take(12) {
        eprintln!("scale: {n:>5}  {route}");
    }
    let limited = log
        .lines()
        .filter(|l| l.contains("retrying") && l.contains("429"))
        .count();
    eprintln!(
        "scale: cloned {SCALE_PAGES} pages and {SCALE_FILES} attachments in {:.1} s with {requests} \
         requests, {limited} answered 429",
        took.as_secs_f64()
    );
    // Cloud's rate limit is a budget over time (SPEC-0001#s89)
    if limited > 0 {
        eprintln!("scale: {limited} requests were answered 429 and retried");
    }

    let ws = dir.path().join("big");
    let mut ids = Vec::new();
    let mut attachments = 0;
    let mut dirs = vec![ws.clone()];
    while let Some(d) = dirs.pop() {
        for entry in std::fs::read_dir(&d).unwrap().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() && name.starts_with('.') {
                attachments += std::fs::read_dir(&path)
                    .unwrap()
                    .flatten()
                    .filter(|e| {
                        let name = e.file_name();
                        e.path().is_file() && name != "comments.md" && name != "storage.xml"
                    })
                    .count();
            } else if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|x| x == "md")
                && !name.ends_with(".comments.md")
                && !matches!(name.as_str(), "CLAUDE.md" | "AGENTS.md")
            {
                ids.push(page_id(&path).unwrap());
            }
        }
    }
    let pages = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), pages, "each page once");
    assert_eq!(pages, SCALE_PAGES + 1, "every page and the home page");
    assert_eq!(attachments, SCALE_FILES, "every attachment");

    let edited = page_id(&ws.join("Section 01/Page 01-01.md")).unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    raw.update_page(
        &edited,
        "Page 01-01",
        "storage",
        &format!("<p>Edited at {stamp}.</p>"),
    )
    .await
    .unwrap();
    let fetched = ok(&site, &ws, &["fetch"]).unwrap();
    assert_eq!(
        fetched["fetched"],
        json!(1),
        "only the edited page's body: {fetched}"
    );
    report();
}
