use crate::instance_root::create_root;
use crate::invocation::{envelope, exit_code, run_in, stderr};
use crate::stateful_server::{start_stateful_server, Xsrf};

#[tokio::test]
async fn on_data_center_without_the_rest_move_the_web_action_moves_the_tree() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    confluence.world().no_rest_move = true;

    let src = "DOCS:Team Handbook/Onboarding.md";
    let dst = "ENG:Engineering Home/Runbooks.md";
    let out = run_in(
        root.path(),
        &["instance", "mv", src, dst, "--dry-run", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let warned = env["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("pages/movepage.action"));
    assert!(warned, "the dry run says which way it will move: {env}");
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    let out = run_in(
        root.path(),
        &["instance", "mv", src, dst, "-y", "-m", "move", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    {
        let world = confluence.world();
        assert_eq!(world.pages["1002"].space, "ENG");
        assert_eq!(world.pages["1003"].space, "ENG");
        assert_eq!(world.pages["1002"].parent.as_deref(), Some("2002"));
        assert!(world
            .writes
            .iter()
            .any(|w| w == "POST /pages/movepage.action"));
    }
    for key in ["DOCS", "ENG"] {
        let out = run_in(&root.path().join(key), &["status", "--json"]).unwrap();
        let pages = envelope(&out, "status").unwrap()["result"]["pages"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            pages.iter().all(|p| p["state"] == "unchanged"),
            "{key}: {pages:?}"
        );
    }
}

#[tokio::test]
async fn a_web_action_that_wants_a_session_token_gets_one() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    {
        let mut world = confluence.world();
        world.no_rest_move = true;
        world.xsrf = Xsrf::TokenOnly;
    }
    let src = "DOCS:Team Handbook/Onboarding.md";
    let out = run_in(
        root.path(),
        &["instance", "mv", src, "ENG:", "--dry-run", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let out = run_in(
        root.path(),
        &["instance", "mv", src, "ENG:", "-y", "-m", "move", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(confluence.world().pages["1002"].space, "ENG");
}

#[tokio::test]
async fn several_trees_move_one_after_the_other_through_the_web_action() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    confluence.world().no_rest_move = true;

    let out = run_in(
        root.path(),
        &[
            "instance",
            "mv",
            "--children-of",
            "1001",
            "ENG:Engineering Home/Runbooks.md",
            "-y",
            "--json",
        ],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    assert_eq!(env["result"]["verified"]["at_destination"], 3);
    let world = confluence.world();
    assert_eq!(world.tasks.len(), 2, "one background task per tree");
    for id in ["1002", "1003", "1004"] {
        assert_eq!(world.pages[id].space, "ENG", "{id}");
    }
}

#[tokio::test]
async fn reordering_happens_on_the_server_or_not_at_all() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let docs = root.path().join("DOCS");
    let args = [
        "mv",
        "Team Handbook/Policies.md",
        "--before",
        "Team Handbook/Onboarding.md",
    ];

    let out = run_in(&docs, &args).unwrap();
    assert_eq!(
        exit_code(&out),
        2,
        "without --push there is nothing that could carry it"
    );

    let mut with_push = args.to_vec();
    with_push.extend(["--push", "--json"]);
    let out = run_in(&docs, &with_push).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(envelope(&out, "mv").unwrap()["result"]["reordered"], true);
    assert!(confluence
        .world()
        .writes
        .iter()
        .any(|w| w == "PUT /rest/api/content/1004/move/before/1002"));

    confluence.world().no_rest_move = true;
    let out = run_in(&docs, &with_push).unwrap();
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert!(confluence
        .world()
        .writes
        .iter()
        .any(|w| w == "POST /pages/movepage.action"));
}

#[tokio::test]
async fn a_dry_run_on_a_server_that_cannot_move_is_exit_9() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    {
        let mut world = confluence.world();
        world.no_rest_move = true;
        world.no_web_move = true;
    }
    let src = "DOCS:Team Handbook/Onboarding.md";
    let out = run_in(
        root.path(),
        &["instance", "mv", src, "ENG:", "--dry-run", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 9, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let message = env["errors"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("cannot move pages between spaces"),
        "{message}"
    );
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    let out = run_in(
        &root.path().join("DOCS"),
        &["whoami", "--probe-move", "--json"],
    )
    .unwrap();
    let env = envelope(&out, "whoami").unwrap();
    assert_eq!(
        env["result"]["capabilities"]["move_between_spaces"],
        "unavailable"
    );
}

#[tokio::test]
async fn a_server_whose_web_action_refuses_scripts_still_shows_the_whole_plan() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    {
        let mut world = confluence.world();
        world.no_rest_move = true;
        world.xsrf = Xsrf::RefusesAll;
    }
    let src = "DOCS:Team Handbook/Onboarding.md";
    let out = run_in(
        root.path(),
        &["instance", "mv", src, "ENG:", "--dry-run", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 9, "{}", stderr(&out));
    let env = envelope(&out, "instance").unwrap();
    let result = &env["result"];
    assert_eq!(
        result["pages"].as_array().unwrap().len(),
        2,
        "the plan is there: {env}"
    );
    assert_ne!(result["links"].as_array().unwrap().len(), 0);
    assert!(
        result["blocked"].as_str().unwrap().contains("XSRF"),
        "{env}"
    );
    let error = &env["errors"][0];
    assert_eq!(error["code"], "UNSUPPORTED");
    assert!(error["hint"]
        .as_str()
        .unwrap()
        .contains("confed instance pull"));

    let out = run_in(root.path(), &["instance", "mv", src, "ENG:", "--json"]).unwrap();
    assert_eq!(exit_code(&out), 9, "{}", stderr(&out));

    let out = run_in(
        root.path(),
        &["instance", "mv", "1001", "ENG:", "--dry-run", "--json"],
    )
    .unwrap();
    assert_eq!(exit_code(&out), 7, "{}", stderr(&out));
    let message = envelope(&out, "instance").unwrap()["errors"][0]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        message.contains("home page") && message.contains("XSRF"),
        "{message}"
    );
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    let out = run_in(
        &root.path().join("DOCS"),
        &["doctor", "--probe-move", "--json"],
    )
    .unwrap();
    let env = envelope(&out, "doctor").unwrap();
    let check = env["result"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "move between spaces")
        .unwrap()
        .clone();
    assert!(check["detail"].as_str().unwrap().contains("403"), "{check}");
}

#[tokio::test]
async fn nothing_probes_a_page_unless_asked_and_offline_asks_the_server_nothing() {
    let (server, confluence) = start_stateful_server().await;
    let root = create_root(&server).unwrap();
    let docs = root.path().join("DOCS");

    let before = confluence.world().requests;
    let moves_before = confluence.world().move_requests;
    for args in [&["whoami", "--json"][..], &["doctor", "--json"][..]] {
        let out = run_in(&docs, args).unwrap();
        assert!(
            exit_code(&out) == 0 || exit_code(&out) == 1,
            "{}",
            stderr(&out)
        );
    }
    let out = run_in(root.path(), &["instance", "doctor", "--json"]).unwrap();
    let env = envelope(&out, "instance").unwrap();
    let checks = env["result"]["instance"]["checks"].as_array().unwrap();
    assert!(!checks.iter().any(|c| c["name"] == "move between spaces"));
    assert!(confluence.world().requests > before);
    assert_eq!(
        confluence.world().move_requests,
        moves_before,
        "no move request, not even a probe"
    );
    let out = run_in(&docs, &["whoami", "--json"]).unwrap();
    assert!(envelope(&out, "whoami").unwrap()["result"]["capabilities"]
        .get("move_between_spaces")
        .is_none());

    let before = confluence.world().requests;
    let out = run_in(root.path(), &["instance", "doctor", "--offline", "--json"]).unwrap();
    assert!(
        exit_code(&out) == 0 || exit_code(&out) == 1,
        "{}",
        stderr(&out)
    );
    assert_eq!(
        confluence.world().requests,
        before,
        "--offline sends nothing, in any space"
    );
}
