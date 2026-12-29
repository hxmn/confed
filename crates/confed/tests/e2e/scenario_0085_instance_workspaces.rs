use crate::instance_root::{clone_alone, create_root};
use crate::invocation::{envelope, exit_code, read, run_in, stderr};
use crate::stateful_server::{start_stateful_server, PERSONAL, TOKEN};
use serde_json::json;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn adopt_registers_existing_workspaces_and_shares_their_credential() {
    let (server, _) = start_stateful_server().await;
    let root = tempfile::tempdir().unwrap();
    clone_alone(root.path(), &server, "DOCS").unwrap();
    clone_alone(root.path(), &server, "ENG").unwrap();

    let out = run_in(root.path(), &["instance", "adopt", "--dry-run", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert!(!root.path().join(".confed-instance.db").exists());

    let out = run_in(
        root.path(),
        &[
            "instance",
            "adopt",
            "--dry-run",
            "--move-credentials",
            "--credential-store",
            "sqlite",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let credentials = envelope(&out, "instance").unwrap()["result"]["credentials"].clone();
    assert_eq!(credentials["would_share"], true);
    assert_eq!(credentials["source"], "DOCS/.session.db (in the file)");
    assert_eq!(credentials["store"], "sqlite");
    assert_eq!(
        credentials["remove"],
        json!(["DOCS/.session.db", "ENG/.session.db"])
    );
    assert_eq!(credentials["keyring_entries_deleted"], json!([]));
    let out = run_in(
        root.path(),
        &["instance", "adopt", "--dry-run", "--move-credentials"],
    )
    .unwrap();
    let human = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        human.contains("check the credential from DOCS/.session.db"),
        "{human}"
    );
    assert!(
        human.contains("remove DOCS/.session.db, ENG/.session.db"),
        "{human}"
    );
    assert!(
        root.path().join("DOCS/.session.db").exists(),
        "a dry run removes nothing"
    );

    let out = run_in(
        root.path(),
        &[
            "instance",
            "adopt",
            "--move-credentials",
            "--credential-store",
            "sqlite",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let registered: Vec<&str> = env["result"]["registered"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["space_key"].as_str().unwrap())
        .collect();
    assert_eq!(registered, ["DOCS", "ENG"]);
    assert_eq!(
        env["result"]["credentials"]["moved_from"],
        json!(["DOCS", "ENG"])
    );

    assert!(root.path().join(".confed-instance-session.db").exists());
    for key in ["DOCS", "ENG"] {
        assert!(
            !root.path().join(key).join(".session.db").exists(),
            "{key} keeps no credential"
        );
        assert!(read(root.path(), &format!("{key}/CLAUDE.md"))
            .unwrap()
            .contains("## Part of an instance"));
    }
    let gitignore = read(root.path(), ".gitignore").unwrap();
    for pattern in [
        ".confed-instance.db",
        ".confed-instance-session.db",
        "*/.session.db",
    ] {
        assert!(gitignore.contains(pattern), "{pattern} in {gitignore}");
    }
    assert!(read(root.path(), "CLAUDE.md")
        .unwrap()
        .contains("confed instance root"));

    let out = run_in(&root.path().join("ENG"), &["status", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let out = run_in(&root.path().join("ENG"), &["fetch", "--json"]).unwrap();
    assert_eq!(
        exit_code(&out),
        0,
        "fetch uses the shared credential: {}",
        stderr(&out)
    );
}

#[tokio::test]
async fn adopt_moves_no_credential_when_the_workspaces_hold_different_accounts() {
    let (server, _) = start_stateful_server().await;
    let root = tempfile::tempdir().unwrap();
    for (key, user) in [("DOCS", "alice.ng"), ("ENG", "bob.lee")] {
        let out = run_in(
            root.path(),
            &[
                "clone",
                key,
                "--json",
                "--base-url",
                &server.uri(),
                "--flavor",
                "dc",
                "--user",
                user,
                "--token",
                TOKEN,
                "--credential-store",
                "sqlite",
            ],
        )
        .unwrap();
        assert_eq!(exit_code(&out), 0, "clone {key}: {}", stderr(&out));
    }
    let out = run_in(
        root.path(),
        &[
            "instance",
            "adopt",
            "--move-credentials",
            "--user",
            "alice.ng",
            "--credential-store",
            "sqlite",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert!(
        env["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("bob.lee"),
        "{env}"
    );
    assert!(
        root.path().join("ENG/.session.db").exists(),
        "bob's credential stays"
    );
    assert!(root.path().join("DOCS/.session.db").exists());
}

#[tokio::test]
async fn adopt_refuses_workspaces_of_two_instances_and_names_them() {
    let (one, _) = start_stateful_server().await;
    let (two, _) = start_stateful_server().await;
    let root = tempfile::tempdir().unwrap();
    clone_alone(root.path(), &one, "DOCS").unwrap();
    clone_alone(root.path(), &two, "ENG").unwrap();

    let out = run_in(root.path(), &["instance", "adopt", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let message = env["errors"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("DOCS: ") && message.contains("ENG: "),
        "{message}"
    );
    assert!(!root.path().join(".confed-instance.db").exists());
}

#[tokio::test]
async fn clone_takes_only_the_missing_spaces_and_a_second_run_does_nothing() {
    let (server, confluence) = start_stateful_server().await;
    let root = tempfile::tempdir().unwrap();
    let out = run_in(
        root.path(),
        &[
            "instance",
            "init",
            "--base-url",
            &server.uri(),
            "--flavor",
            "dc",
            "--token",
            TOKEN,
            "--credential-store",
            "sqlite",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));

    let out = run_in(
        root.path(),
        &[
            "instance",
            "clone",
            "--all",
            "--exclude",
            "OPS,NOPE",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert!(
        env["warnings"].to_string().contains("--exclude NOPE"),
        "{env}"
    );
    let statuses: Vec<(String, String)> = env["result"]["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["space_key"].as_str().unwrap().into(),
                s["status"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        statuses,
        [
            ("DOCS".into(), "cloned".into()),
            ("ENG".into(), "cloned".into())
        ]
    );
    assert!(root
        .path()
        .join("DOCS/Team Handbook/Onboarding/Week One.md")
        .exists());
    assert!(!root.path().join("OPS").exists());
    assert!(
        !root.path().join("DOCS/.session.db").exists(),
        "the root's credential is used"
    );

    let writes = confluence.world().writes.len();
    let out = run_in(
        root.path(),
        &["instance", "clone", "--all", "--exclude", "OPS", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert!(env["result"]["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["status"] == "skipped"));
    assert_eq!(confluence.world().writes.len(), writes);
}

#[tokio::test]
async fn a_space_cloned_into_a_root_without_a_shared_credential_gets_its_own() {
    let (server, _) = start_stateful_server().await;
    let root = tempfile::tempdir().unwrap();
    clone_alone(root.path(), &server, "DOCS").unwrap();
    let out = run_in(root.path(), &["instance", "adopt", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert!(!root.path().join(".confed-instance-session.db").exists());

    let out = run_in(root.path(), &["instance", "clone", "OPS", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert!(root.path().join("OPS/.session.db").exists());
    let out = run_in(&root.path().join("OPS"), &["fetch", "--json"]).unwrap();
    assert_eq!(
        exit_code(&out),
        0,
        "the new space works on its own: {}",
        stderr(&out)
    );
}

#[tokio::test]
async fn a_personal_space_cloned_alone_is_not_a_tilde_folder() {
    let (server, _) = start_stateful_server().await;
    let dir = tempfile::tempdir().unwrap();
    clone_alone(dir.path(), &server, PERSONAL).unwrap();
    let at = format!("@{}", PERSONAL.trim_start_matches('~'));
    assert!(dir.path().join(&at).join(".state.db").exists(), "{at}");
    assert!(!dir.path().join(PERSONAL).exists());
}

#[tokio::test]
async fn a_personal_space_is_cloned_under_its_owners_name_and_tables_line_up() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();

    let out = run_in(root.path(), &["instance", "clone", PERSONAL, "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["result"]["spaces"][0]["dir"], "@alice");
    assert!(root.path().join("@alice/Alice Ng.md").exists());

    let out = run_in(root.path(), &["instance", "spaces", "--remote"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let table = String::from_utf8_lossy(&out.stdout).into_owned();
    let lines: Vec<&str> = table.lines().filter(|l| !l.trim().is_empty()).collect();
    let name_at = lines[0].find("NAME").unwrap();
    for line in &lines[1..] {
        let key_end = line.find(' ').unwrap();
        assert!(key_end <= name_at, "{table}");
        assert_ne!(&line[name_at..=name_at], " ", "misaligned row:\n{table}");
        assert_eq!(&line[name_at - 1..name_at], " ", "misaligned row:\n{table}");
    }
    assert!(table.contains("@alice"), "{table}");
}

#[tokio::test]
async fn adding_a_registered_space_elsewhere_needs_force() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let other = root.path().join("copies");
    std::fs::create_dir_all(&other).unwrap();
    clone_alone(&other, &server, "DOCS").unwrap();

    let out = run_in(
        root.path(),
        &["instance", "add", "DOCS", "copies/DOCS", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert!(env.to_string().contains("already registered"), "{env}");

    let out = run_in(
        root.path(),
        &[
            "instance",
            "add",
            "DOCS",
            "copies/DOCS",
            "--force",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "instance").unwrap()["result"]["dir"],
        json!("copies/DOCS")
    );
}

#[tokio::test]
async fn removing_with_files_keeps_a_workspace_with_unpushed_attachments() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let sidecar = root.path().join("DOCS/.Team Handbook");
    std::fs::create_dir_all(&sidecar).unwrap();
    std::fs::write(sidecar.join("new.png"), b"png").unwrap();

    let out = run_in(
        root.path(),
        &["instance", "remove", "DOCS", "--delete-files", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert!(
        env["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("unpushed"),
        "{env}"
    );
    assert!(sidecar.join("new.png").exists());
    assert!(root.path().join("DOCS/Team Handbook.md").exists());
}

#[tokio::test]
async fn status_reports_every_space_and_one_failing_space_is_exit_8() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();

    let out = run_in(root.path(), &["instance", "status", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["result"]["action"], "status");
    let spaces = env["result"]["spaces"].as_array().unwrap();
    assert_eq!(spaces.len(), 2);
    for (space, key) in spaces.iter().zip(["DOCS", "ENG"]) {
        assert_eq!(space["space_key"], key);
        assert_eq!(space["dir"], key);
        assert_eq!(space["ok"], true);
        assert_eq!(space["exit_code"], 0);
        assert!(space["result"]["pages"].is_array(), "{space}");
    }

    confluence.world().locked_out.push("ENG".into());
    let out = run_in(root.path(), &["instance", "status", "--fetch", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let spaces = env["result"]["spaces"].as_array().unwrap();
    assert_eq!(spaces[0]["ok"], true);
    assert!(
        spaces[0]["result"].is_object(),
        "the space that worked is intact"
    );
    assert_eq!(spaces[1]["ok"], false);
    assert_eq!(spaces[1]["exit_code"], 3);
    assert!(env["errors"][0]["message"]
        .as_str()
        .unwrap()
        .starts_with("ENG: "));

    let out = run_in(
        root.path(),
        &["instance", "status", "--space", "DOCS", "--fetch", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
}

#[tokio::test]
async fn instance_push_reports_a_space_whose_plan_was_refused() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let docs = root.path().join("DOCS/Team Handbook.md");
    let text = std::fs::read_to_string(&docs).unwrap();
    std::fs::write(&docs, format!("{text}\nAn ordinary edit.\n")).unwrap();
    let eng = root.path().join("ENG/Engineering Home/Runbooks.md");
    let text = std::fs::read_to_string(&eng).unwrap();
    std::fs::write(&eng, format!("{text}\nA local edit.\n")).unwrap();
    {
        let mut world = confluence.world();
        let page = world.pages.get_mut("2002").unwrap();
        page.version += 1;
        page.body.push_str("<p>Edited on the server.</p>");
    }
    assert_eq!(
        exit_code(&run_in(root.path(), &["instance", "fetch", "--json"]).unwrap()),
        0
    );

    let out = run_in(
        root.path(),
        &["instance", "push", "-m", "x", "--yes", "--json"],
    )
    .unwrap();
    assert_ne!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let keys: Vec<&str> = env["result"]["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["space_key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["DOCS", "ENG"], "{env}");
    assert!(!env["errors"].as_array().unwrap().is_empty(), "{env}");
}

#[tokio::test]
async fn doctor_says_unreachable_the_way_other_commands_do() {
    let (server, _) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let elsewhere = ["--base-url", "http://127.0.0.1:9", "--token", "t", "--json"];
    let out = run_in(
        &root.path().join("DOCS"),
        &[&["doctor"][..], &elsewhere].concat(),
    )
    .unwrap();
    assert_eq!(exit_code(&out), 5, "{}", stderr(&out));
    let out = run_in(
        &root.path().join("DOCS"),
        &[&["status", "--fetch"][..], &elsewhere].concat(),
    )
    .unwrap();
    assert_eq!(exit_code(&out), 5, "{}", stderr(&out));
}
