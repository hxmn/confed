//! Live Cloud tests of `confed admin` (#117, under #119): groups, space
//! roles, and the user commands Cloud leaves to the organization. The test
//! site uses space roles; a site with space permissions is covered by the
//! offline tests only.
//!
//! Every group a test makes is named `cft-live-…` and deleted, through the
//! raw-HTTP checker rather than confed, when the test ends — also when it
//! fails. `#[ignore]`d and skipped unless `CONFED_LIVE_CLOUD_*` names the
//! site; see `docs/scenarios/SCENARIO-0001-live-cloud.md`.

use crate::live::*;
use crate::TestResult;
use serde_json::{json, Value};

/// A group made for one test, deleted when it goes out of scope.
struct TestGroup {
    name: String,
    site: Site,
}

impl TestGroup {
    fn named(site: &Site, what: &str) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            % 100_000_000;
        Self {
            name: format!("cft-live-{stamp} {what}"),
            site: site.clone(),
        }
    }
}

/// The id of the group named so, if there is one. Read from the group
/// listing, not the picker: the picker is a search, and goes on finding a
/// group for a while after it is deleted.
async fn group_id(raw: &Raw, name: &str) -> TestResult<Option<String>> {
    let mut start = 0;
    loop {
        let page = raw
            .ok(&format!("rest/api/group?limit=200&start={start}"))
            .await?;
        let results = page["results"].as_array().cloned().unwrap_or_default();
        if let Some(found) = results.iter().find(|g| {
            g["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        }) {
            return Ok(found["id"].as_str().map(str::to_string));
        }
        if results.len() < 200 {
            return Ok(None);
        }
        start += results.len();
    }
}

/// Whether the group is gone, waiting up to a minute: Cloud's listing goes
/// on showing a group for a while after it is deleted, as it does a space.
async fn group_gone(raw: &Raw, name: &str) -> TestResult<bool> {
    for _ in 0..30 {
        if group_id(raw, name).await?.is_none() {
            return Ok(true);
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    Ok(false)
}

impl Drop for TestGroup {
    fn drop(&mut self) {
        let (site, name) = (self.site.clone(), self.name.clone());
        let done = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async move {
                let raw = Raw::new(&site);
                let Some(id) = group_id(&raw, &name).await? else {
                    return TestResult::Ok(404);
                };
                let path = format!("rest/api/group/by-id?id={id}");
                raw.delete(&path).await.map(|(status, _)| status)
            })
        })
        .join();
        match done {
            Ok(Ok(status)) if status < 300 || status == 404 => {}
            other => eprintln!("could not delete group {}: {other:?}", self.name),
        }
    }
}

fn admin(site: &Site, dir: &std::path::Path, args: &[&str]) -> TestResult<Value> {
    let mut all = vec!["admin"];
    all.extend_from_slice(args);
    ok(site, dir, &all)
}

/// A group with a space and Cyrillic in its name: made, a member added and
/// read back, removed, and deleted — each seen by the checker.
#[tokio::test]
#[ignore = "slow"]
async fn a_group_is_made_filled_emptied_and_deleted() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let raw = Raw::new(&site);
    let group = TestGroup::named(&site, "Группа");
    let account = raw.ok("rest/api/user/current").await.unwrap()["accountId"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    admin(&site, dir.path(), &["group", "create", &group.name]).unwrap();
    let id = group_id(&raw, &group.name)
        .await
        .unwrap()
        .expect("the group is there");
    let added = admin(&site, dir.path(), &["group", "add", &group.name, &account]).unwrap();
    assert!(
        added["members"].to_string().contains(&account),
        "read back: {added}"
    );
    let (status, members) = raw
        .get(&format!("rest/api/group/{id}/membersByGroupId"))
        .await
        .unwrap();
    assert_eq!(status, 200, "{members}");
    assert!(
        members.to_string().contains(&account),
        "the checker sees the member: {members}"
    );

    let removed = admin(
        &site,
        dir.path(),
        &["group", "remove", &group.name, &account],
    )
    .unwrap();
    assert!(
        !removed["members"].to_string().contains(&account),
        "{removed}"
    );
    admin(&site, dir.path(), &["group", "delete", &group.name]).unwrap();
    assert!(group_gone(&raw, &group.name).await.unwrap(), "deleted");
    report();
}

/// A role granted to a group in a space, and revoked: each change is on the
/// server's role assignments; and `--op` on a roles site exits 9.
#[tokio::test]
#[ignore = "slow"]
async fn a_role_is_granted_and_revoked() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let raw = Raw::new(&site);
    let mode = raw.ok("api/v2/space-role-mode").await.unwrap();
    if mode["mode"] != json!("ROLES") {
        eprintln!("skipped: the site is not in space-roles mode ({mode})");
        return;
    }
    let space = TestSpace::create(&site, dir.path());
    let group = TestGroup::named(&site, "readers");
    admin(&site, dir.path(), &["group", "create", &group.name]).unwrap();
    let gid = group_id(&raw, &group.name)
        .await
        .unwrap()
        .expect("the group");
    let key = format!("{}:", space.key);
    let subject = format!("group:{}", group.name);

    let roles = admin(&site, dir.path(), &["perms", "roles", &key]).unwrap();
    let role = roles["roles"]
        .as_array()
        .and_then(|r| r.iter().find(|r| r["name"] == json!("Viewer")).cloned())
        .unwrap_or_else(|| panic!("a Viewer role: {roles}"));
    let role_id = role["id"]
        .as_str()
        .map_or_else(|| role["id"].to_string(), str::to_string);

    admin(
        &site,
        dir.path(),
        &["perms", "grant", &subject, &key, "--role", "Viewer"],
    )
    .unwrap();
    let space_id = raw.space_id(&space.key).await.unwrap();
    let assigned = |a: &Value| {
        a["results"].as_array().is_some_and(|r| {
            r.iter().any(|x| {
                x["principal"]["principalId"] == json!(gid)
                    && x["roleId"].to_string().contains(&role_id)
            })
        })
    };
    let after = raw
        .ok(&format!(
            "api/v2/spaces/{space_id}/role-assignments?limit=100"
        ))
        .await
        .unwrap();
    assert!(assigned(&after), "the group holds the role: {after}");

    let out = confed(
        &site,
        dir.path(),
        &[
            "admin",
            "perms",
            "grant",
            &subject,
            &key,
            "--op",
            "space:read",
            "--json",
        ],
    );
    assert_eq!(code(&out), 9, "--op on a roles site: {}", stdout(&out));

    admin(
        &site,
        dir.path(),
        &["perms", "revoke", &subject, &key, "--role"],
    )
    .unwrap();
    let after = raw
        .ok(&format!(
            "api/v2/spaces/{space_id}/role-assignments?limit=100"
        ))
        .await
        .unwrap();
    assert!(!assigned(&after), "the role is taken away: {after}");
    report();
}

/// Cloud's users belong to the organization: each user command exits 9 and
/// changes nothing.
#[tokio::test]
#[ignore = "slow"]
async fn user_commands_are_left_to_the_organization() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let raw = Raw::new(&site);
    let account = raw.ok("rest/api/user/current").await.unwrap()["accountId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let cases: [&[&str]; 5] = [
        &[
            "admin",
            "user",
            "create",
            "carol",
            "--full-name",
            "Carol",
            "--email",
            "carol@example.com",
            "--notify",
        ],
        &[
            "admin",
            "user",
            "update",
            &account,
            "--full-name",
            "Someone Else",
        ],
        &["admin", "user", "disable", &account],
        &["admin", "user", "enable", &account],
        &["admin", "user", "delete", &account, "--yes"],
    ];
    for args in cases {
        let mut args = args.to_vec();
        args.push("--json");
        let out = confed(&site, dir.path(), &args);
        assert_eq!(code(&out), 9, "{}: {}", args[2], stdout(&out));
    }
    let me = raw.ok("rest/api/user/current").await.unwrap();
    assert_eq!(me["accountId"], json!(account), "still there");
    report();
}

/// A test that fails with its group in hand still leaves no group behind.
#[tokio::test]
#[ignore = "slow"]
async fn a_failing_test_leaves_no_group_behind() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let name = std::sync::Mutex::new(String::new());
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let group = TestGroup::named(&site, "doomed");
        *name.lock().unwrap() = group.name.clone();
        admin(&site, dir.path(), &["group", "create", &group.name]).unwrap();
        panic!("a test failing with its group in hand");
    }));
    assert!(failed.is_err());
    let name = name.into_inner().unwrap();
    assert!(
        group_gone(&Raw::new(&site), &name).await.unwrap(),
        "{name} is still there"
    );
    report();
}
