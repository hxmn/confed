use crate::checker::{id_text, report, Raw};
use crate::failure::Result;
use crate::site::{confed, exit_code, run_json, stdout, Site};
use crate::test_space::{delete_now, unique_number, TestSpace};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

#[tokio::test]
#[ignore = "slow"]
async fn a_group_is_made_filled_emptied_and_deleted() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let raw = Raw::new(&site).unwrap();
    let group = TestGroup::named(&site, "Группа");
    let account = raw.read_account_id().await.unwrap();

    admin(&site, dir.path(), &["group", "create", &group.name]).unwrap();
    let id = find_group_id(&raw, &group.name)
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
    assert!(wait_group_gone(&raw, &group.name).await.unwrap(), "deleted");
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn a_role_is_granted_and_revoked() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let raw = Raw::new(&site).unwrap();
    let mode = raw.read("api/v2/space-role-mode").await.unwrap();
    if mode["mode"] != json!("ROLES") {
        eprintln!("skipped: the site is not in space-roles mode ({mode})");
        return;
    }
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let group = TestGroup::named(&site, "readers");
    admin(&site, dir.path(), &["group", "create", &group.name]).unwrap();
    let gid = find_group_id(&raw, &group.name)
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
    let role_id = id_text(&role["id"]);

    admin(
        &site,
        dir.path(),
        &["perms", "grant", &subject, &key, "--role", "Viewer"],
    )
    .unwrap();
    let space_id = raw.read_space_id(&space.key).await.unwrap();
    let assigned = |a: &Value| {
        a["results"].as_array().is_some_and(|r| {
            r.iter().any(|x| {
                x["principal"]["principalId"] == json!(gid)
                    && x["roleId"].to_string().contains(&role_id)
            })
        })
    };
    let after = raw
        .read(&format!(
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
    )
    .unwrap();
    assert_eq!(exit_code(&out), 9, "--op on a roles site: {}", stdout(&out));

    admin(
        &site,
        dir.path(),
        &["perms", "revoke", &subject, &key, "--role"],
    )
    .unwrap();
    let after = raw
        .read(&format!(
            "api/v2/spaces/{space_id}/role-assignments?limit=100"
        ))
        .await
        .unwrap();
    assert!(!assigned(&after), "the role is taken away: {after}");
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn user_commands_are_left_to_the_organization() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let raw = Raw::new(&site).unwrap();
    let account = raw.read_account_id().await.unwrap();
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
        let out = confed(&site, dir.path(), &args).unwrap();
        assert_eq!(exit_code(&out), 9, "{}: {}", args[2], stdout(&out));
    }
    let me = raw.read("rest/api/user/current").await.unwrap();
    assert_eq!(me["accountId"], json!(account), "still there");
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn a_failing_test_leaves_no_group_behind() {
    let Some(site) = Site::from_env() else { return };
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
        wait_group_gone(&Raw::new(&site).unwrap(), &name)
            .await
            .unwrap(),
        "{name} is still there"
    );
    report();
}

struct TestGroup {
    name: String,
    site: Site,
}

impl TestGroup {
    fn named(site: &Site, what: &str) -> Self {
        Self {
            name: format!("cft-live-{} {what}", unique_number()),
            site: site.clone(),
        }
    }
}

impl Drop for TestGroup {
    fn drop(&mut self) {
        let (site, name) = (self.site.clone(), self.name.clone());
        let deleted = delete_now(move || async move {
            let raw = Raw::new(&site)?;
            match find_group_id(&raw, &name).await? {
                Some(id) => Ok(raw
                    .delete(&format!("rest/api/group/by-id?id={id}"))
                    .await?
                    .0),
                None => Ok(404),
            }
        });
        match deleted {
            Ok(status) if status < 300 || status == 404 => {}
            other => eprintln!("could not delete group {}: {other:?}", self.name),
        }
    }
}

fn admin(site: &Site, dir: &Path, args: &[&str]) -> Result<Value> {
    run_json(site, dir, &[&["admin"], args].concat())
}

async fn find_group_id(raw: &Raw, name: &str) -> Result<Option<String>> {
    let mut start = 0;
    loop {
        // The group picker goes on finding a deleted group, so read the listing (SPEC-0002#s46)
        let page = raw
            .read(&format!("rest/api/group?limit=200&start={start}"))
            .await?;
        let results = page["results"].as_array().cloned().unwrap_or_default();
        let found = results.iter().find(|group| {
            group["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        });
        if let Some(group) = found {
            return Ok(group["id"].as_str().map(str::to_string));
        }
        if results.len() < 200 {
            return Ok(None);
        }
        start += results.len();
    }
}

async fn wait_group_gone(raw: &Raw, name: &str) -> Result<bool> {
    for _ in 0..30 {
        // The listing shows a deleted group for a while (SPEC-0002#s46)
        if find_group_id(raw, name).await?.is_none() {
            return Ok(true);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Ok(false)
}
