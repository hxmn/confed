use crate::checker::{report, Raw};
use crate::page_files::walk;
use crate::site::{confed, exit_code, run_json, stderr, stdout, Site};
use crate::test_space::TestSpace;
use serde_json::json;

#[tokio::test]
#[ignore = "slow"]
async fn a_taken_space_key_is_refused() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let out = confed(
        &site,
        dir.path(),
        &[
            "space", "create", &space.key, "--name", "Another", "-y", "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}{}", stdout(&out), stderr(&out));
    let said = stdout(&out);
    assert!(said.contains("key_taken"), "{said}");
    let raw = Raw::new(&site).unwrap();
    let found = raw
        .read(&format!("api/v2/spaces?keys={}", space.key))
        .await
        .unwrap();
    assert_eq!(
        found["results"][0]["name"],
        json!(format!("confed live test {}", space.key)),
        "unchanged"
    );
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn a_page_moved_to_another_space_keeps_its_links() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let from = TestSpace::create(&site, dir.path()).unwrap();
    let to = TestSpace::create(&site, dir.path()).unwrap();
    let raw = Raw::new(&site).unwrap();
    let (from_id, to_id) = (
        raw.read_space_id(&from.key).await.unwrap(),
        raw.read_space_id(&to.key).await.unwrap(),
    );
    let moving = raw
        .create_page(&from_id, None, "Moving Page", "storage", "<p>I move.</p>")
        .await
        .unwrap();
    let bare_link = "<p>See <ac:link><ri:page ri:content-title=\"Moving Page\" /></ac:link>.</p>";
    let old_space_page = raw
        .create_page(&from_id, None, "Linker Here", "storage", bare_link)
        .await
        .unwrap();
    let keyed_link = format!(
        "<p>See <ac:link><ri:page ri:space-key=\"{}\" ri:content-title=\"Moving Page\" /></ac:link>.</p>",
        from.key
    );
    let new_space_page = raw
        .create_page(&to_id, None, "Linker There", "storage", &keyed_link)
        .await
        .unwrap();

    let root = dir.path().join("root");
    run_json(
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
    run_json(&site, &root, &["instance", "clone", &from.key, &to.key]).unwrap();
    let moved = run_json(
        &site,
        &root,
        &["instance", "mv", &moving, &format!("{}:", to.key), "-y"],
    )
    .unwrap();
    eprintln!("verified: {}", moved["verified"]);

    let page = raw.read(&format!("api/v2/pages/{moving}")).await.unwrap();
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

    let here = raw.read_storage(&old_space_page).await.unwrap();
    assert!(
        here.contains(&format!("ri:space-key=\"{}\"", to.key)) && here.contains("Moving Page"),
        "the link from the old space names the new one: {here}"
    );
    let there = raw.read_storage(&new_space_page).await.unwrap();
    assert!(there.contains("Moving Page"), "{there}");
    assert!(
        !there.contains(&format!("ri:space-key=\"{}\"", from.key)),
        "the link from the new space no longer names the old one: {there}"
    );
    report();
}
