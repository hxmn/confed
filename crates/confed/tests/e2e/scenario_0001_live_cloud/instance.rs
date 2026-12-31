//! Live Cloud tests of spaces and moves between them (#116, under #119): a
//! space key that is taken, and a page moved to another space by `confed
//! instance mv`, with the links to it from both spaces checked on the server.
//!
//! `#[ignore]`d and skipped unless `CONFED_LIVE_CLOUD_*` names the site; see
//! `docs/scenarios/SCENARIO-0001-live-cloud.md`.

use crate::live::*;
use crate::TestResult;
use serde_json::json;

/// `space create` with a key a space already has: exit 7, `key_taken`, and
/// nothing made.
#[tokio::test]
#[ignore = "slow"]
async fn a_taken_space_key_is_refused() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path());
    let out = confed(
        &site,
        dir.path(),
        &[
            "space", "create", &space.key, "--name", "Another", "-y", "--json",
        ],
    );
    assert_eq!(code(&out), 7, "{}{}", stdout(&out), stderr(&out));
    let said = stdout(&out);
    assert!(said.contains("key_taken"), "{said}");
    let raw = Raw::new(&site);
    let found = raw
        .ok(&format!("api/v2/spaces?keys={}", space.key))
        .await
        .unwrap();
    assert_eq!(
        found["results"][0]["name"],
        json!(format!("confed live test {}", space.key)),
        "unchanged"
    );
    report();
}

/// A page moved to another space by `instance mv`: it is in the other space
/// with its id, its file follows it, and the links to it — from its old
/// space and from its new one — still point at it on the server.
#[tokio::test]
#[ignore = "slow"]
async fn a_page_moved_to_another_space_keeps_its_links() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let from = TestSpace::create(&site, dir.path());
    let to = TestSpace::create(&site, dir.path());
    let raw = Raw::new(&site);
    let (from_id, to_id) = (
        raw.space_id(&from.key).await.unwrap(),
        raw.space_id(&to.key).await.unwrap(),
    );
    let moving = raw
        .create_page(&from_id, None, "Moving Page", "storage", "<p>I move.</p>")
        .await
        .unwrap();
    let link_here = "<p>See <ac:link><ri:page ri:content-title=\"Moving Page\" /></ac:link>.</p>";
    let linker_from = raw
        .create_page(&from_id, None, "Linker Here", "storage", link_here)
        .await
        .unwrap();
    let qualified_link = format!(
        "<p>See <ac:link><ri:page ri:space-key=\"{}\" ri:content-title=\"Moving Page\" /></ac:link>.</p>",
        from.key
    );
    let linker_to = raw
        .create_page(&to_id, None, "Linker There", "storage", &qualified_link)
        .await
        .unwrap();

    let root = dir.path().join("root");
    ok(
        &site,
        dir.path(),
        &[
            "instance",
            "init",
            root.to_str().unwrap(),
            "--base-url",
            &site.base_url,
            "--credential-store",
            "sqlite",
        ],
    )
    .unwrap();
    ok(&site, &root, &["instance", "clone", &from.key, &to.key]).unwrap();
    let moved = ok(
        &site,
        &root,
        &["instance", "mv", &moving, &format!("{}:", to.key), "-y"],
    )
    .unwrap();
    eprintln!("verified: {}", moved["verified"]);

    let page = raw.ok(&format!("api/v2/pages/{moving}")).await.unwrap();
    assert_eq!(
        page["spaceId"],
        json!(to_id),
        "the page is in the other space, with its id"
    );
    let found = walk(&root.join(&to.key))
        .into_iter()
        .any(|p| p.ends_with("Moving Page.md"));
    assert!(found, "its file follows it into {}", to.key);
    assert!(
        !walk(&root.join(&from.key))
            .iter()
            .any(|p| p.ends_with("Moving Page.md")),
        "and leaves"
    );

    let here = storage(&raw, &linker_from).await.unwrap();
    assert!(
        here.contains(&format!("ri:space-key=\"{}\"", to.key)) && here.contains("Moving Page"),
        "the link from the old space names the new one: {here}"
    );
    let there = storage(&raw, &linker_to).await.unwrap();
    assert!(there.contains("Moving Page"), "{there}");
    assert!(
        !there.contains(&format!("ri:space-key=\"{}\"", from.key)),
        "the link from the new space no longer names the old one: {there}"
    );
    report();
}

async fn storage(raw: &Raw, id: &str) -> TestResult<String> {
    Ok(raw.page(id).await?["body"]["storage"]["value"]
        .as_str()
        .unwrap_or("")
        .to_string())
}
