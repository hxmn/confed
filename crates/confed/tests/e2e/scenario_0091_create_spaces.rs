use crate::instance_root::{create_root, kinds};
use crate::invocation::{envelope, exit_code, read, run_in, stderr};
use crate::stateful_server::{start_stateful_server, PERSONAL, TOKEN};
use serde_json::{json, Value};

#[tokio::test]
async fn a_new_space_is_created_cloned_registered_and_listed_after_a_dry_run() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let writes = confluence.world().writes.len();

    let create = [
        "instance",
        "create",
        "NOTES",
        "--name",
        "Заметки",
        "--description",
        "Shared notes",
    ];
    let out = run_in(
        root.path(),
        &[&create[..], &["--dry-run", "--json"]].concat(),
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let result = &env["result"];
    assert_eq!(result["action"], "create");
    assert_eq!(result["dry_run"], true);
    assert_eq!(result["checks"]["key_free"], true);
    assert_eq!(
        result["checks"]["may_create"], true,
        "the probe tells a key refusal from a 403"
    );
    assert_eq!(result["dir"], "NOTES");
    assert_eq!(result["planned"].as_array().unwrap().len(), 3);
    assert!(!root.path().join("NOTES").exists());
    assert_eq!(confluence.world().created.len(), 0);
    assert_eq!(
        confluence.world().writes.len(),
        writes,
        "a dry run writes nothing"
    );

    let out = run_in(root.path(), &[&create[..], &["-y", "--json"]].concat()).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let result = &env["result"];
    assert_eq!(result["space"]["key"], "NOTES");
    assert_eq!(result["space"]["id"], "600");
    assert_eq!(result["space"]["name"], "Заметки");
    assert_eq!(
        result["space"]["home_page_id"], "9001",
        "read back: the create answer omits it"
    );
    assert_eq!(
        result["space"]["url"],
        format!("{}/display/NOTES", server.uri())
    );
    assert_eq!(result["cloned"], json!({ "dir": "NOTES", "pages": 1 }));
    assert_eq!(confluence.world().created, [("NOTES".to_string(), false)]);
    assert!(root.path().join("NOTES/Заметки Home.md").exists());
    assert!(read(root.path(), "CLAUDE.md")
        .unwrap()
        .contains("| `NOTES` | `NOTES/` |"));
    assert!(read(root.path(), "NOTES/CLAUDE.md")
        .unwrap()
        .contains("**NOTES**"));

    let out = run_in(
        root.path(),
        &["instance", "status", "--space", "NOTES", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let notes = &env["result"]["spaces"][0];
    assert_eq!(notes["space_key"], "NOTES");
    assert_eq!(notes["result"]["clean"], true, "{notes}");

    let out = run_in(
        root.path(),
        &[
            "instance",
            "create",
            "PRIV",
            "--name",
            "Private",
            "--private",
            "--no-clone",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["result"]["cloned"], Value::Null);
    assert_eq!(confluence.world().created[1], ("PRIV".to_string(), true));
    assert!(!root.path().join("PRIV").exists());
    assert!(!read(root.path(), "CLAUDE.md").unwrap().contains("PRIV"));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn a_taken_key_and_a_missing_permission_are_exit_7_each_with_its_kind() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    {
        let mut world = confluence.world();
        world
            .spaces
            .insert("OLD".into(), (504, "Old Notes".into(), None));
        world.archived.push("OLD".into());
    }
    let writes = confluence.world().writes.len();

    for (key, taken_by) in [
        ("OLD", "archived space"),
        ("DOCS", "space"),
        (PERSONAL, "personal"),
    ] {
        let out = run_in(
            root.path(),
            &[
                "instance",
                "create",
                key,
                "--name",
                "X",
                "--dry-run",
                "--json",
            ],
        )
        .unwrap();
        assert_eq!(exit_code(&out), 7, "{key}: {}", stderr(&out));
        let env = envelope(&out, "instance").unwrap();
        assert_eq!(kinds(&env), ["key_taken"], "{key}");
        assert_eq!(env["errors"][0]["code"], "STATE");
        assert!(
            env["errors"][0]["message"]
                .as_str()
                .unwrap()
                .contains(taken_by),
            "{env}"
        );
        assert_eq!(
            env["result"]["checks"]["key_free"], false,
            "the plan is still shown"
        );
    }

    confluence.world().no_create_permission = true;
    let out = run_in(
        root.path(),
        &[
            "instance",
            "create",
            "NEW",
            "--name",
            "X",
            "--dry-run",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(kinds(&env), ["no_permission"]);
    assert_eq!(env["result"]["checks"]["may_create"], false);

    let out = run_in(
        root.path(),
        &[
            "instance",
            "create",
            "OLD",
            "--name",
            "X",
            "--dry-run",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7);
    assert_eq!(
        kinds(&envelope(&out, "instance").unwrap()),
        ["key_taken", "no_permission"]
    );
    assert_eq!(
        confluence.world().writes.len(),
        writes,
        "dry runs write nothing"
    );

    let out = run_in(
        root.path(),
        &["instance", "create", "NEW", "--name", "X", "-y", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(kinds(&env), ["no_permission"]);
    assert!(env["errors"][0]["message"]
        .as_str()
        .unwrap()
        .contains("Create Space"));
    assert!(!root.path().join("NEW").exists());

    confluence.world().no_create_permission = false;
    let out = run_in(
        root.path(),
        &["instance", "create", "OLD", "--name", "X", "-y", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7);
    assert_eq!(kinds(&envelope(&out, "instance").unwrap()), ["key_taken"]);
    assert_eq!(confluence.world().created.len(), 0);
}

#[tokio::test]
async fn a_bad_key_or_a_missing_name_is_exit_2_before_the_server_is_asked() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let requests = confluence.world().requests;

    for (args, kind, says) in [
        (&["NO-TES", "--name", "X"][..], "invalid_key", "A-Z"),
        (
            &["notes", "--name", "X"],
            "invalid_key",
            "did you mean NOTES",
        ),
        (&["NOTES"], "name_required", "--name"),
        (&["NOTES", "--name", " "], "name_required", "--name"),
    ] {
        let out = run_in(
            root.path(),
            &[&["instance", "create"][..], args, &["--json"]].concat(),
        )
        .unwrap();
        assert_eq!(exit_code(&out), 2, "{args:?}: {}", stderr(&out));
        let env = envelope(&out, "instance").unwrap();
        assert_eq!(kinds(&env), [kind], "{args:?}");
        assert_eq!(env["errors"][0]["code"], "USAGE");
        let text = format!(
            "{} {}",
            env["errors"][0]["message"], env["errors"][0]["hint"]
        );
        assert!(text.contains(says), "{args:?}: {text}");
    }
    let long = "A".repeat(256);
    let out = run_in(
        root.path(),
        &["instance", "create", &long, "--name", "X", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 2);
    assert!(envelope(&out, "instance").unwrap()["errors"][0]["message"]
        .as_str()
        .unwrap()
        .contains("255"));
    assert_eq!(
        confluence.world().requests,
        requests,
        "nothing was asked of the server"
    );
}

#[tokio::test]
async fn a_clone_that_fails_after_the_create_says_so_and_instance_clone_finishes_it() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    confluence.world().locked_out.push("NOTES".into());

    let out = run_in(
        root.path(),
        &[
            "instance", "create", "NOTES", "--name", "Notes", "-y", "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(kinds(&env), ["clone_failed"]);
    assert_eq!(
        env["result"]["space"]["key"], "NOTES",
        "the space is reported"
    );
    assert_eq!(env["result"]["cloned"], Value::Null);
    let error = &env["errors"][0];
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("was created on the server"),
        "{error}"
    );
    assert!(
        error["hint"]
            .as_str()
            .unwrap()
            .contains("confed instance clone NOTES"),
        "{error}"
    );
    assert_eq!(confluence.world().created.len(), 1);

    let out = run_in(
        root.path(),
        &["instance", "create", "NOTES", "--name", "Notes", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7);

    confluence.world().locked_out.clear();
    let out = run_in(root.path(), &["instance", "clone", "NOTES", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["result"]["spaces"][0]["status"], "cloned", "{env}");
    assert_eq!(env["result"]["spaces"][0]["pages"], 1);
    assert!(root.path().join("NOTES/Notes Home.md").exists());
    let out = run_in(
        root.path(),
        &["instance", "status", "--space", "NOTES", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(confluence.world().created.len(), 1, "never created twice");
}

#[tokio::test]
async fn space_create_only_creates_the_space() {
    let (server, confluence) = start_stateful_server().await;
    let dir = tempfile::tempdir().unwrap();
    let flags = [
        "--base-url",
        &server.uri(),
        "--flavor",
        "dc",
        "--token",
        TOKEN,
        "--json",
    ];

    let out = run_in(
        dir.path(),
        &[
            &["space", "create", "SOLO", "--name", "Solo", "--dry-run"][..],
            &flags,
        ]
        .concat(),
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "space").unwrap();
    assert_eq!(env["result"]["dry_run"], true);
    assert_eq!(confluence.world().created.len(), 0);

    let out = run_in(
        dir.path(),
        &[&["space", "create", "SOLO", "--name", "Solo"][..], &flags].concat(),
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "space").unwrap();
    assert_eq!(env["result"]["action"], "create");
    assert_eq!(env["result"]["space"]["key"], "SOLO");
    assert_eq!(env["result"]["space"]["home_page_id"], "9001");
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "no workspace is made"
    );

    let out = run_in(
        dir.path(),
        &[&["space", "create", "SOLO", "--name", "Solo"][..], &flags].concat(),
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7);
    assert_eq!(kinds(&envelope(&out, "space").unwrap()), ["key_taken"]);
}
