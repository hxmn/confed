use crate::checker::{report, Raw};
use crate::site::{confed, confed_bare, exit_code, result, stderr, stdout, Site};
use crate::test_space::{TestSpace, PREFIX};
use serde_json::json;

#[tokio::test]
#[ignore = "slow"]
async fn whoami_space_clone_and_teardown() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();

    let out = confed(&site, dir.path(), &["whoami", "--json"]).unwrap();
    assert_ne!(
        exit_code(&out),
        3,
        "the token was refused (expired or revoked?): rotate it, as docs/scenarios/SCENARIO-0001-live-cloud.md \
         says\n{}",
        stderr(&out)
    );
    assert_eq!(exit_code(&out), 0, "whoami: {}", stderr(&out));
    assert_eq!(
        result(&out).unwrap()["flavor"],
        json!("cloud"),
        "{}",
        result(&out).unwrap()
    );

    let key = {
        let space = TestSpace::create(&site, dir.path()).unwrap();
        let raw = Raw::new(&site).unwrap();
        let (status, found) = raw
            .get(&format!("api/v2/spaces?keys={}", space.key))
            .await
            .unwrap();
        assert_eq!(status, 200, "{found}");
        assert_eq!(
            found["results"][0]["key"],
            json!(space.key),
            "the checker sees it: {found}"
        );

        let out = confed(
            &site,
            dir.path(),
            &[
                "clone",
                &space.key,
                "ws",
                "--credential-store",
                "sqlite",
                "--json",
            ],
        )
        .unwrap();
        assert_eq!(exit_code(&out), 0, "clone: {}", stderr(&out));
        let out = confed(
            &site,
            &dir.path().join("ws"),
            &["status", "--fetch", "--json"],
        )
        .unwrap();
        assert_eq!(exit_code(&out), 0, "status: {}", stderr(&out));
        assert_eq!(
            result(&out).unwrap()["clean"],
            json!(true),
            "{}",
            result(&out).unwrap()
        );
        space.key.clone()
    };

    assert!(
        Raw::new(&site)
            .unwrap()
            .wait_space_gone(&key)
            .await
            .unwrap(),
        "{key} is still there"
    );
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn init_stores_the_token_from_a_flag_or_the_environment() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let lower = space.key.to_lowercase();

    for (name, from_env, key) in [
        ("flag", false, space.key.as_str()),
        ("env", true, lower.as_str()),
    ] {
        let ws = dir.path().join(name);
        std::fs::create_dir(&ws).unwrap();
        let mut args = vec![
            "init",
            "--base-url",
            &site.base_url,
            "--user",
            &site.user,
            "--space",
            key,
            "--credential-store",
            "sqlite",
            "--json",
        ];
        let env: &[(&str, &str)] = if from_env {
            &[("CONFED_TOKEN", &site.token)]
        } else {
            &[]
        };
        if !from_env {
            args.extend(["--token", &site.token]);
        }
        let out = confed_bare(&ws, env, &args).unwrap();
        assert_eq!(exit_code(&out), 0, "init ({name}): {}", stderr(&out));
        let said = format!("{}{}", stdout(&out), stderr(&out));
        assert!(
            !said.contains(&site.token),
            "init ({name}) printed the token"
        );
        let init = result(&out).unwrap();
        assert_eq!(init["flavor"], json!("cloud"), "{init}");
        assert_eq!(init["credential_store"], json!("sqlite"), "{init}");
        assert_eq!(
            init["space"]["key"],
            json!(space.key),
            "the space's own key: {init}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(ws.join(".session.db"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, ".session.db is the owner's only");
        }

        let out = confed_bare(&ws, &[], &["whoami", "--json"]).unwrap();
        assert_eq!(
            exit_code(&out),
            0,
            "whoami from the stored token ({name}): {}",
            stderr(&out)
        );
        let out = confed_bare(&ws, &[], &["doctor", "--json"]).unwrap();
        let checks = result(&out).unwrap()["checks"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let credentials = checks.iter().find(|c| c["name"] == "credentials").cloned();
        let credentials = credentials.unwrap_or_else(|| panic!("no credentials check: {checks:?}"));
        assert_eq!(credentials["status"], json!("pass"), "{credentials}");
        assert!(
            credentials["detail"]
                .as_str()
                .is_some_and(|d| d.starts_with("api_token auth")),
            "the method stored: {credentials}"
        );
    }
    drop(space);
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn init_refusals_exit_as_documented() {
    let Some(site) = Site::from_env() else { return };
    let root = site.base_url.trim_end_matches("/wiki").to_string();
    let http = site.base_url.replacen("https://", "http://", 1);
    let wiki = site.base_url.as_str();
    let (user, token) = (site.user.as_str(), site.token.as_str());
    let cases = [
        ("no /wiki", root.as_str(), user, token, "DOCS", 2, "/wiki"),
        ("http", http.as_str(), user, token, "DOCS", 2, "https://"),
        (
            "no such site",
            "https://confed-no-such-site-4711.atlassian.net/wiki",
            user,
            token,
            "DOCS",
            6,
            "check the base URL",
        ),
        (
            "the token of another e-mail",
            wiki,
            "nobody@example.com",
            token,
            "DOCS",
            3,
            "authentication",
        ),
        (
            "a revoked token",
            wiki,
            user,
            "not-a-token",
            "DOCS",
            3,
            "authentication",
        ),
        (
            "no such space",
            wiki,
            user,
            token,
            "CFTNOSUCH",
            6,
            "CFTNOSUCH",
        ),
    ];
    for (what, base_url, user, token, space, exit, says) in cases {
        let dir = tempfile::tempdir().unwrap();
        let out = confed_bare(
            dir.path(),
            &[("CONFED_TOKEN", token)],
            &[
                "init",
                "--base-url",
                base_url,
                "--user",
                user,
                "--space",
                space,
                "--json",
            ],
        )
        .unwrap();
        let err = stderr(&out);
        let said = format!("{}{err}", stdout(&out));
        assert_eq!(exit_code(&out), exit, "{what}: {said}");
        assert!(said.contains(says), "{what}: says {says:?}: {said}");
        assert!(!said.contains(&site.token), "{what}: printed the token");
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert!(left.is_empty(), "{what}: wrote {left:?}");
    }
    report();
}

#[tokio::test]
#[ignore = "slow"]
async fn a_failing_test_leaves_no_space_behind() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let made = std::sync::Mutex::new(String::new());
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let space = TestSpace::create(&site, dir.path()).unwrap();
        *made.lock().unwrap() = space.key.clone();
        panic!("a test failing with its space in hand");
    }));
    assert!(failed.is_err());
    let key = made.into_inner().unwrap();
    assert!(key.starts_with(PREFIX), "{key}");
    assert!(
        Raw::new(&site)
            .unwrap()
            .wait_space_gone(&key)
            .await
            .unwrap(),
        "{key} is still there"
    );
    report();
}
