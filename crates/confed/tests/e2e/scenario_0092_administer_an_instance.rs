use crate::instance_root::{clone_alone, create_root, kinds, usernames};
use crate::invocation::{envelope, exit_code, run_in, stderr};
use crate::stateful_server::start_stateful_server;
use serde_json::{json, Value};

#[tokio::test]
async fn admin_runs_at_the_root_with_the_shared_credential() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();

    let out = run_in(
        root.path(),
        &["admin", "group", "members", "docs-team", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let value = envelope(&out, "admin").unwrap();
    assert_eq!(value["result"]["members"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn admin_at_a_root_without_a_shared_credential_uses_a_workspaces_own() {
    let (server, _) = start_stateful_server().await;
    let root = tempfile::tempdir().unwrap();
    clone_alone(root.path(), &server, "DOCS").unwrap();
    let out = run_in(root.path(), &["instance", "adopt", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert!(!root.path().join(".confed-instance-session.db").exists());

    let out = run_in(
        root.path(),
        &["admin", "group", "members", "docs-team", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "admin").unwrap()["result"]["members"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn perms_at_the_root_take_the_space_as_a_flag_or_a_target_and_say_when_none_is_named() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();

    for args in [
        &["admin", "perms", "list", "--space", "DOCS", "--json"][..],
        &["admin", "perms", "list", "DOCS:", "--json"],
    ] {
        let out = run_in(root.path(), args).unwrap();
        assert_eq!(exit_code(&out), 0, "{args:?}: {}", stderr(&out));
        let value = envelope(&out, "admin").unwrap();
        assert_eq!(value["result"]["space"], "DOCS", "{args:?}");
        assert_eq!(
            value["result"]["permissions"].as_array().unwrap().len(),
            6,
            "{args:?}"
        );
    }

    let out = run_in(root.path(), &["admin", "perms", "list", "OPS:", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "admin").unwrap()["result"]["permissions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let out = run_in(
        root.path(),
        &["admin", "perms", "list", "NOSUCH:", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 6, "{}", stderr(&out));

    let before = server.received_requests().await.unwrap().len();
    for args in [
        &["admin", "perms", "list", "--json"][..],
        &[
            "admin",
            "perms",
            "grant",
            "group:docs-team",
            "--op",
            "space:read",
            "--json",
        ],
    ] {
        let out = run_in(root.path(), args).unwrap();
        assert_eq!(exit_code(&out), 2, "{args:?}: {}", stderr(&out));
        let value = envelope(&out, "admin").unwrap();
        assert_eq!(value["errors"][0]["kind"], "space_required", "{args:?}");
        assert!(
            value["errors"][0]["hint"]
                .as_str()
                .unwrap()
                .contains("DOCS, ENG"),
            "{value}"
        );
    }
    assert_eq!(server.received_requests().await.unwrap().len(), before);

    for args in [
        &[
            "admin",
            "perms",
            "grant",
            "group:docs-readers",
            "ENG:",
            "--op",
            "space:read",
        ][..],
        &[
            "admin",
            "perms",
            "grant",
            "ENG:",
            "group:docs-readers",
            "--op",
            "comment:create",
        ],
    ] {
        let out = run_in(root.path(), &[args, &["--json"]].concat()).unwrap();
        assert_eq!(exit_code(&out), 0, "{args:?}: {}", stderr(&out));
        assert_eq!(envelope(&out, "admin").unwrap()["result"]["space"], "ENG");
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn listings_are_narrowed_by_the_command_not_by_a_script() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let result = |args: &[&str]| -> Value {
        let out = run_in(root.path(), &[args, &["--json"]].concat()).unwrap();
        assert_eq!(exit_code(&out), 0, "{args:?}: {}", stderr(&out));
        envelope(&out, "admin").unwrap()["result"].clone()
    };

    let team = result(&[
        "admin",
        "perms",
        "list",
        "DOCS:",
        "--subject",
        "group:docs-team",
    ]);
    assert_eq!(team["subject"], "group:docs-team");
    let operations: Vec<&str> = team["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .inspect(|p| assert_eq!(p["subject"]["name"], "docs-team"))
        .map(|p| p["operation"].as_str().unwrap())
        .collect();
    assert_eq!(operations, ["space:read", "page:create", "comment:create"]);

    let compact = result(&["admin", "perms", "list", "DOCS:", "--compact"]);
    assert!(compact.get("permissions").is_none(), "{compact}");
    let subjects = compact["subjects"].as_array().unwrap();
    let named: Vec<&str> = subjects
        .iter()
        .map(|s| s["subject"].as_str().unwrap())
        .collect();
    assert_eq!(
        named,
        [
            "group:confluence-users",
            "group:docs-team",
            "user:alice.ng",
            "anonymous"
        ]
    );
    assert_eq!(
        subjects[1],
        json!({ "subject": "group:docs-team", "type": "group", "id": "docs-team",
                "name": "docs-team",
                "operations": ["space:read", "page:create", "comment:create"] })
    );
    assert_eq!(subjects[2]["name"], "Alice Ng");
    assert_eq!(subjects[2]["id"], "ff80a1");

    let alice = result(&[
        "admin",
        "perms",
        "list",
        "DOCS:",
        "--subject",
        "user:alice.ng",
        "--compact",
    ]);
    assert_eq!(alice["subjects"].as_array().unwrap().len(), 1);
    assert_eq!(
        alice["subjects"][0]["operations"],
        json!(["space:administer"])
    );
    let nobody = result(&[
        "admin",
        "perms",
        "list",
        "DOCS:",
        "--subject",
        "group:docs-readers",
    ]);
    assert_eq!(nobody["permissions"], json!([]));

    let out = run_in(
        root.path(),
        &[
            "admin",
            "perms",
            "list",
            "DOCS:",
            "--select",
            "permissions[subject.name=docs-team].operation",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let selected: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        selected,
        json!(["space:read", "page:create", "comment:create"])
    );

    let out = run_in(root.path(), &["admin", "perms", "list", "DOCS:"]).unwrap();
    let human = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(human.contains("user:alice.ng (Alice Ng)"), "{human}");
    assert!(
        human.contains("space:read page:create comment:create"),
        "{human}"
    );

    let groups = result(&["admin", "group", "list", "--match", "DOCS"]);
    assert_eq!(
        groups["groups"],
        json!([{ "name": "docs-readers", "id": null }, { "name": "docs-team", "id": null }])
    );
    let groups = result(&["admin", "group", "list", "--match", "docs", "--limit", "1"]);
    assert_eq!(groups["groups"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn spaces_narrows_to_the_spaces_named_without_listing_the_site() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let rows = |args: &[&str]| -> Vec<Value> {
        let out = run_in(
            root.path(),
            &[&["instance", "spaces", "--json"], args].concat(),
        )
        .unwrap();
        assert_eq!(exit_code(&out), 0, "{args:?}: {}", stderr(&out));
        envelope(&out, "instance").unwrap()["result"]["spaces"]
            .as_array()
            .unwrap()
            .clone()
    };

    let before = server.received_requests().await.unwrap().len();
    let ops = rows(&["--remote", "--space", "OPS"]);
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(ops[0]["space_key"], "OPS");
    assert_eq!(ops[0]["name"], "Operations");
    assert_eq!(
        (ops[0]["cloned"].clone(), ops[0]["on_server"].clone()),
        (json!(false), json!(true))
    );
    let asked: Vec<String> = server.received_requests().await.unwrap()[before..]
        .iter()
        .map(|r| r.url.path().to_string())
        .collect();
    assert_eq!(
        asked,
        ["/rest/api/space/OPS"],
        "one space is asked for by its key"
    );

    let docs = rows(&["--remote", "--space", "DOCS"]);
    assert_eq!(docs.len(), 1);
    assert_eq!(
        (docs[0]["name"].clone(), docs[0]["cloned"].clone()),
        (json!("Documentation"), json!(true))
    );
    assert_eq!(rows(&["--space", "ENG"]).len(), 1, "without the server too");
    assert_eq!(rows(&["--remote", "--space", "DOCS,OPS"]).len(), 2);

    for args in [&["--remote", "--space", "NOSUCH"][..], &["--space", "OPS"]] {
        let out = run_in(
            root.path(),
            &[&["instance", "spaces", "--json"], args].concat(),
        )
        .unwrap();
        assert_eq!(exit_code(&out), 6, "{args:?}: {}", stderr(&out));
        assert_eq!(
            envelope(&out, "instance").unwrap()["errors"][0]["kind"],
            "unknown_space"
        );
    }
}

#[tokio::test]
async fn a_change_reports_what_it_came_to() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let admin =
        |args: &[&str]| run_in(root.path(), &[&["admin"], args, &["--json"]].concat()).unwrap();
    let result = |args: &[&str]| -> Value {
        let out = admin(args);
        assert_eq!(exit_code(&out), 0, "{args:?}: {}", stderr(&out));
        envelope(&out, "admin").unwrap()["result"].clone()
    };

    let readers = "group:docs-readers";
    let granted = result(&[
        "perms",
        "grant",
        readers,
        "DOCS:",
        "--op",
        "space:read,comment:create",
    ]);
    assert_eq!(
        granted["operations"],
        json!(["space:read", "comment:create"])
    );
    assert_eq!(granted["held"], json!(["space:read", "comment:create"]));
    let granted = result(&["perms", "grant", readers, "DOCS:", "--op", "page:create"]);
    assert_eq!(granted["operations"], json!(["page:create"]));
    assert_eq!(
        granted["held"],
        json!(["space:read", "comment:create", "page:create"])
    );
    let revoked = result(&["perms", "revoke", readers, "DOCS:", "--op", "space:read"]);
    assert_eq!(revoked["held"], json!(["comment:create", "page:create"]));
    let alice = result(&[
        "perms",
        "grant",
        "user:alice.ng",
        "DOCS:",
        "--op",
        "page:delete",
    ]);
    assert_eq!(alice["held"], json!(["space:administer", "page:delete"]));

    let out = admin(&[
        "group",
        "add",
        "docs-readers",
        "alice.ng",
        "carol",
        "nobody",
    ]);
    assert_eq!(exit_code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "admin").unwrap();
    assert_eq!(env["result"]["users"], json!(["alice.ng"]));
    assert_eq!(env["result"]["already_members"], json!(["carol"]));
    assert_eq!(env["result"]["unknown_users"], json!(["nobody"]));
    assert_eq!(usernames(&env["result"]["members"]), ["carol", "alice.ng"]);
    assert_eq!(kinds(&env), ["unknown_user"]);
    assert_eq!(env["errors"][0]["code"], "NOT_FOUND");

    let removed = result(&["group", "remove", "docs-readers", "alice.ng", "bob.lee"]);
    assert_eq!(removed["users"], json!(["alice.ng"]));
    assert_eq!(removed["not_members"], json!(["bob.lee"]));
    assert_eq!(usernames(&removed["members"]), ["carol"]);

    let out = admin(&["group", "remove", "docs-readers", "nobody", "carol"]);
    assert_eq!(exit_code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "admin").unwrap();
    assert_eq!(env["result"]["users"], json!(["carol"]));
    assert_eq!(env["result"]["unknown_users"], json!(["nobody"]));
    assert_eq!(env["result"]["members"], json!([]));

    let out = admin(&["group", "add", "docs-readers", "nobody"]);
    assert_eq!(exit_code(&out), 6, "{}", stderr(&out));
    assert_eq!(kinds(&envelope(&out, "admin").unwrap()), ["unknown_user"]);
    let writes = confluence.world().writes.len();
    let out = admin(&["group", "add", "nosuch", "alice.ng", "carol"]);
    assert_eq!(exit_code(&out), 6, "{}", stderr(&out));
    assert_eq!(confluence.world().writes.len(), writes);
}

#[tokio::test]
async fn a_group_is_created_with_the_members_of_another() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let admin = |args: &[&str]| {
        run_in(
            root.path(),
            &[&["admin", "group"], args, &["--json"]].concat(),
        )
        .unwrap()
    };

    let out = admin(&[
        "create",
        "notes-team",
        "--members-from",
        "docs-team",
        "--dry-run",
    ]);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let plan = envelope(&out, "admin").unwrap()["result"].clone();
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["users"], json!(["alice.ng", "bob.lee"]));
    assert_eq!(plan["planned"].as_array().unwrap().len(), 3, "{plan}");
    assert!(!confluence.world().groups.contains_key("notes-team"));
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    let out = admin(&["create", "notes-team", "--members-from", "docs-team"]);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let made = envelope(&out, "admin").unwrap()["result"].clone();
    assert_eq!(made["action"], "group.create");
    assert_eq!(made["group"]["name"], "notes-team");
    assert_eq!(made["members_from"], "docs-team");
    assert_eq!(made["users"], json!(["alice.ng", "bob.lee"]));
    assert_eq!(
        usernames(&made["members"]),
        ["alice.ng", "bob.lee"],
        "read back from the server"
    );
    assert_eq!(
        confluence.world().groups["notes-team"],
        ["alice.ng", "bob.lee"]
    );

    let out = admin(&["create", "other-team", "--members-from", "nosuch"]);
    assert_eq!(exit_code(&out), 6, "{}", stderr(&out));
    assert!(!confluence.world().groups.contains_key("other-team"));
    for dry in [&[][..], &["--dry-run"]] {
        let out = admin(
            &[
                &["create", "notes-team", "--members-from", "docs-readers"],
                dry,
            ]
            .concat(),
        );
        assert_eq!(exit_code(&out), 4, "{dry:?}: {}", stderr(&out));
        let env = envelope(&out, "admin").unwrap();
        assert_eq!(kinds(&env), ["group_exists"]);
        assert!(env["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("group add notes-team"));
    }
    let out = admin(&["add", "notes-team", "--members-from", "docs-readers"]);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let added = envelope(&out, "admin").unwrap()["result"].clone();
    assert_eq!(added["users"], json!(["carol"]));
    assert_eq!(
        usernames(&added["members"]),
        ["alice.ng", "bob.lee", "carol"]
    );

    let out = admin(&["add", "notes-team", "--members-from", "docs-team"]);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let again = envelope(&out, "admin").unwrap()["result"].clone();
    assert_eq!(again["users"], json!([]));
    assert_eq!(again["already_members"], json!(["alice.ng", "bob.lee"]));
}
