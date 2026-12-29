use crate::instance_root::{create_root, kinds, usernames};
use crate::invocation::{envelope, exit_code, run_in, stderr};
use crate::stateful_server::start_stateful_server;
use serde_json::json;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn one_subjects_permissions_are_copied_to_another_space_and_read_back() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let copy = |args: &[&str]| {
        run_in(
            root.path(),
            &[&["admin", "perms", "copy", "--json"], args].concat(),
        )
        .unwrap()
    };
    let team = ["space:read", "page:create", "comment:create"];
    let renamed = [
        "--from",
        "DOCS",
        "--to",
        "ENG",
        "--subject",
        "group:docs-team",
        "--as",
        "group:notes-team",
    ];

    let out = copy(&renamed);
    assert_eq!(exit_code(&out), 6, "{}", stderr(&out));
    let env = envelope(&out, "admin").unwrap();
    assert_eq!(kinds(&env), ["unknown_group"]);
    assert!(env["errors"][0]["hint"]
        .as_str()
        .unwrap()
        .contains("group create notes-team"));
    assert_eq!(confluence.world().writes, [""; 0]);

    let out = run_in(
        root.path(),
        &[
            "admin",
            "group",
            "create",
            "notes-team",
            "--members-from",
            "docs-team",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let writes = confluence.world().writes.len();

    let out = copy(&[&renamed[..], &["--dry-run"]].concat());
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let plan = envelope(&out, "admin").unwrap()["result"].clone();
    assert_eq!(
        (plan["dry_run"].clone(), plan["action"].clone()),
        (json!(true), json!("perms.copy"))
    );
    assert_eq!(plan["copied"][0]["granted"], json!(team));
    assert!(
        plan["copied"][0].get("held").is_none(),
        "nothing changed, nothing to read back"
    );
    assert_eq!(plan["planned"].as_array().unwrap().len(), 1, "{plan}");
    assert_eq!(confluence.world().writes.len(), writes);

    let out = copy(&renamed);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let done = envelope(&out, "admin").unwrap()["result"].clone();
    assert_eq!(
        (done["from"].clone(), done["to"].clone()),
        (json!("DOCS"), json!("ENG"))
    );
    assert_eq!(
        (done["subject"].clone(), done["as"].clone()),
        (json!("group:docs-team"), json!("group:notes-team"))
    );
    assert_eq!(
        done["copied"],
        json!([{ "from": "group:docs-team", "subject": "group:notes-team", "ok": true,
                 "granted": team, "already_granted": [], "held": team }])
    );
    assert_eq!(done["skipped"], json!([]));

    let writes = confluence.world().writes.len();
    let out = copy(&renamed);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let again = envelope(&out, "admin").unwrap()["result"]["copied"][0].clone();
    assert_eq!(
        (again["granted"].clone(), again["already_granted"].clone()),
        (json!([]), json!(team))
    );
    assert_eq!(again["held"], json!(team));
    assert_eq!(confluence.world().writes.len(), writes);

    for (args, exit, kind) in [
        (
            &[
                "--from",
                "DOCS",
                "--to",
                "ENG",
                "--subject",
                "group:docs-readers",
            ][..],
            6,
            "nothing_to_copy",
        ),
        (
            &[
                "--from",
                "DOCS",
                "--to",
                "ENG",
                "--subject",
                "user:alice.ng",
                "--as",
                "user:nobody",
            ],
            6,
            "unknown_user",
        ),
    ] {
        let out = copy(args);
        assert_eq!(exit_code(&out), exit, "{args:?}: {}", stderr(&out));
        assert_eq!(kinds(&envelope(&out, "admin").unwrap()), [kind], "{args:?}");
    }
    assert_eq!(exit_code(&copy(&["--from", "DOCS", "--to", "DOCS"])), 2);
    assert_eq!(exit_code(&copy(&["--from", "NOSUCH", "--to", "ENG"])), 6);
    assert_eq!(confluence.world().writes.len(), writes);
}

#[tokio::test]
async fn every_grant_of_a_space_is_copied_and_one_that_fails_stops_no_other() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let copy = |args: &[&str]| {
        run_in(
            root.path(),
            &[&["admin", "perms", "copy", "--json"], args].concat(),
        )
        .unwrap()
    };

    let out = copy(&["--from", "DOCS", "--to", "OPS"]);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let done = envelope(&out, "admin").unwrap()["result"].clone();
    let entries: Vec<(&str, usize, usize)> = done["copied"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            assert_eq!(e["from"], e["subject"], "each to itself");
            let count = |key: &str| e[key].as_array().unwrap().len();
            (
                e["subject"].as_str().unwrap(),
                count("granted"),
                count("already_granted"),
            )
        })
        .collect();
    assert_eq!(
        entries,
        [
            ("group:confluence-users", 0, 1),
            ("group:docs-team", 3, 0),
            ("user:alice.ng", 1, 0),
            ("anonymous", 1, 0)
        ]
    );
    assert_eq!(done["copied"][2]["held"], json!(["space:administer"]));
    let ops = confluence.world().grants["OPS"].clone();
    assert!(
        ops.contains(&("user/ff80a1".into(), "space".into(), "administer".into())),
        "{ops:?}"
    );
    assert!(
        ops.contains(&("anonymous".into(), "space".into(), "read".into())),
        "{ops:?}"
    );
    assert_eq!(
        ops.len(),
        6,
        "what OPS granted already stays, once: {ops:?}"
    );

    {
        let mut world = confluence.world();
        let grants = world.grants.get_mut("DOCS").unwrap();
        grants.insert(
            0,
            ("group/gone-team".into(), "page".into(), "delete".into()),
        );
        grants.push(("user/ff80zz".into(), "space".into(), "read".into()));
    }
    let out = copy(&["--from", "DOCS", "--to", "ENG"]);
    assert_eq!(exit_code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "admin").unwrap();
    assert_eq!(kinds(&env), ["unknown_group"]);
    let copied = env["result"]["copied"].as_array().unwrap();
    assert_eq!(copied.len(), 5);
    assert_eq!(
        (copied[0]["subject"].clone(), copied[0]["ok"].clone()),
        (json!("group:gone-team"), json!(false))
    );
    assert_eq!(
        (copied[0]["granted"].clone(), copied[0]["held"].clone()),
        (json!([]), json!([]))
    );
    assert!(copied[1..].iter().all(|e| e["ok"] == true), "{copied:?}");
    assert_eq!(
        env["result"]["skipped"],
        json!([{ "subject": "user:ff80zz", "reason": "the server no longer knows this user" }])
    );
    assert_eq!(confluence.world().grants["ENG"].len(), 6);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn a_new_space_takes_another_spaces_permissions_in_the_same_command() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let create = |args: &[&str]| {
        let base = [
            "instance",
            "create",
            "NOTES",
            "--name",
            "Team Notes",
            "--json",
        ];
        run_in(root.path(), &[&base[..], args].concat()).unwrap()
    };
    let mapped = [
        "--permissions-from",
        "DOCS",
        "--map",
        "group:docs-team=group:notes-team",
    ];
    let team = ["space:read", "page:create", "comment:create"];

    for (args, kind) in [
        (&mapped[..], "unknown_group"),
        (
            &[
                "--permissions-from",
                "DOCS",
                "--map",
                "group:docs-readers=group:docs-team",
            ],
            "nothing_to_copy",
        ),
    ] {
        let out = create(&[args, &["-y"]].concat());
        assert_eq!(exit_code(&out), 6, "{args:?}: {}", stderr(&out));
        assert_eq!(
            kinds(&envelope(&out, "instance").unwrap()),
            [kind],
            "{args:?}"
        );
    }
    assert_eq!(
        exit_code(&create(&["--permissions-from", "NOSUCH", "-y"])),
        6
    );
    assert_eq!(
        exit_code(&create(&[
            "--permissions-from",
            "DOCS",
            "--map",
            "docs-team",
            "-y"
        ])),
        2
    );
    assert_eq!(confluence.world().created.len(), 0);
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    let out = create(&[&mapped[..], &["--create-groups", "--dry-run"]].concat());
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let plan = envelope(&out, "instance").unwrap()["result"].clone();
    assert_eq!(
        plan["permissions"]["groups_created"],
        json!([{ "group": "notes-team", "members_from": "docs-team", "users": ["alice.ng", "bob.lee"] }])
    );
    assert_eq!(
        plan["permissions"]["copied"][1]["subject"],
        "group:notes-team"
    );
    assert_eq!(plan["permissions"]["copied"][1]["granted"], json!(team));
    let steps: Vec<&str> = plan["planned"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    assert!(
        steps.contains(&"create group notes-team with the 2 members of docs-team"),
        "{steps:?}"
    );
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    let out = create(&[&mapped[..], &["--create-groups", "-y"]].concat());
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let done = envelope(&out, "instance").unwrap()["result"].clone();
    assert_eq!(done["space"]["key"], "NOTES");
    assert_eq!(done["cloned"]["dir"], "NOTES");
    let permissions = &done["permissions"];
    assert_eq!(
        (permissions["from"].clone(), permissions["to"].clone()),
        (json!("DOCS"), json!("NOTES"))
    );
    assert_eq!(permissions["groups_created"][0]["group"], "notes-team");
    assert_eq!(
        usernames(&permissions["groups_created"][0]["members"]),
        ["alice.ng", "bob.lee"]
    );
    assert_eq!(
        permissions["copied"][1],
        json!({ "from": "group:docs-team", "subject": "group:notes-team", "ok": true,
                "granted": team, "already_granted": [], "held": team })
    );
    assert_eq!(
        permissions["copied"][0]["subject"],
        "group:confluence-users"
    );
    assert_eq!(
        permissions["copied"][0]["already_granted"],
        json!(["space:read"])
    );
    let world = confluence.world();
    assert_eq!(world.groups["notes-team"], ["alice.ng", "bob.lee"]);
    assert_eq!(
        world.grants["NOTES"].len(),
        6,
        "{:?}",
        world.grants["NOTES"]
    );
    assert!(!world.grants["NOTES"]
        .iter()
        .any(|(who, _, _)| who == "group/docs-team"));
}

#[tokio::test]
async fn permissions_that_fail_after_the_create_say_so_and_perms_copy_finishes_them() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    confluence.world().grants.get_mut("DOCS").unwrap().push((
        "group/gone-team".into(),
        "page".into(),
        "delete".into(),
    ));

    let out = run_in(
        root.path(),
        &[
            "instance",
            "create",
            "NOTES",
            "--name",
            "Team Notes",
            "--permissions-from",
            "DOCS",
            "-y",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(kinds(&env), ["unknown_group"]);
    assert_eq!(
        env["result"]["space"]["key"], "NOTES",
        "the space was created"
    );
    assert_eq!(env["result"]["cloned"]["dir"], "NOTES", "and cloned");
    let copied = env["result"]["permissions"]["copied"].as_array().unwrap();
    assert_eq!(
        copied.iter().filter(|e| e["ok"] == true).count(),
        4,
        "{copied:?}"
    );
    let warning = env["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect::<String>();
    assert!(
        warning.contains("confed admin perms copy --from DOCS --to NOTES"),
        "{warning}"
    );

    confluence
        .world()
        .groups
        .insert("gone-team".into(), Vec::new());
    let writes = confluence.world().writes.len();
    let out = run_in(
        root.path(),
        &[
            "admin", "perms", "copy", "--from", "DOCS", "--to", "NOTES", "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let granted: Vec<usize> = envelope(&out, "admin").unwrap()["result"]["copied"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["granted"].as_array().unwrap().len())
        .collect();
    assert_eq!(granted, [0, 0, 0, 0, 1]);
    assert_eq!(confluence.world().writes.len(), writes + 1);
}
