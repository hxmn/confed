//! Live tests against a real Confluence Cloud site (#110, under #119).
//!
//! Every test is `#[ignore]`, so `cargo test` and `make ci` never touch the
//! network. `make test-live-cloud` runs them, serially, and each one skips
//! with a printed reason unless the site is named in the environment:
//!
//! - `CONFED_LIVE_CLOUD_URL` — the site's base URL, ending in `/wiki`
//! - `CONFED_LIVE_CLOUD_USER` — the test account's e-mail
//! - `CONFED_LIVE_CLOUD_TOKEN` — its classic API token
//!
//! See `docs/scenarios/SCENARIO-0001-live-cloud.md`. The site is a throwaway one: nothing about it —
//! hostname, account ids, page ids — goes into the repository, an issue or a
//! log that leaves the machine (`AGENTS.md`). Every space a test makes has a
//! key starting with [`PREFIX`], and is deleted when the test ends, also when
//! it fails; `make live-sweep` deletes any left behind.
//!
//! Assertions about the server go through [`Raw`], plain HTTP with the same
//! credentials, never through confed: a bug that confed both writes and reads
//! back wrongly cannot pass.

mod env;
mod live;

use live::*;
use serde_json::json;

/// The smallest round: who am I, a space of the test's own, a workspace
/// cloned from it and in step with it, and the space gone at the end.
#[tokio::test]
#[ignore = "live: needs CONFED_LIVE_CLOUD_*; run with `make test-live-cloud`"]
async fn whoami_space_clone_and_teardown() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();

    let out = confed(&site, dir.path(), &["whoami", "--json"]);
    // An expired or revoked token says so, rather than failing every test on.
    assert_ne!(
        code(&out),
        3,
        "the token was refused (expired or revoked?): rotate it, as docs/scenarios/SCENARIO-0001-live-cloud.md \
         says\n{}",
        stderr(&out)
    );
    assert_eq!(code(&out), 0, "whoami: {}", stderr(&out));
    assert_eq!(result(&out)["flavor"], json!("cloud"), "{}", result(&out));

    let key = {
        let space = TestSpace::create(&site, dir.path());
        let raw = Raw::new(&site);
        let (status, found) = raw.get(&format!("api/v2/spaces?keys={}", space.key)).await;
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
        );
        assert_eq!(code(&out), 0, "clone: {}", stderr(&out));
        let out = confed(
            &site,
            &dir.path().join("ws"),
            &["status", "--fetch", "--json"],
        );
        assert_eq!(code(&out), 0, "status: {}", stderr(&out));
        assert_eq!(result(&out)["clean"], json!(true), "{}", result(&out));
        space.key.clone()
    };

    assert!(
        Raw::new(&site).space_gone(&key).await,
        "{key} is still there"
    );
    report();
}

/// A test that panics still leaves no space behind: the space's guard
/// deletes it as the panic unwinds.
#[tokio::test]
#[ignore = "live: needs CONFED_LIVE_CLOUD_*; run with `make test-live-cloud`"]
async fn a_failing_test_leaves_no_space_behind() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let made = std::sync::Mutex::new(String::new());
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let space = TestSpace::create(&site, dir.path());
        *made.lock().unwrap() = space.key.clone();
        panic!("a test failing with its space in hand");
    }));
    assert!(failed.is_err());
    let key = made.into_inner().unwrap();
    assert!(key.starts_with(PREFIX), "{key}");
    assert!(
        Raw::new(&site).space_gone(&key).await,
        "{key} is still there"
    );
    report();
}

/// `init` takes the token from `--token` or from `CONFED_TOKEN`, never prints
/// it, and stores it with the `api_token` method: later commands run with
/// nothing in the environment. A lower-case key binds the space's own key.
#[tokio::test]
#[ignore = "live: needs CONFED_LIVE_CLOUD_*; run with `make test-live-cloud`"]
async fn init_stores_the_token_from_a_flag_or_the_environment() {
    let Some(site) = site() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path());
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
        let out = confed_bare(&ws, env, &args);
        assert_eq!(code(&out), 0, "init ({name}): {}", stderr(&out));
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), stderr(&out));
        assert!(
            !said.contains(&site.token),
            "init ({name}) printed the token"
        );
        let init = result(&out);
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

        // Stored: nothing in the environment from here on.
        let out = confed_bare(&ws, &[], &["whoami", "--json"]);
        assert_eq!(
            code(&out),
            0,
            "whoami from the stored token ({name}): {}",
            stderr(&out)
        );
        let out = confed_bare(&ws, &[], &["doctor", "--json"]);
        let checks = result(&out)["checks"]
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

/// Each way of getting connected wrong is refused with its documented exit
/// code (`docs/troubleshooting.md`), and leaves the directory as it was.
#[tokio::test]
#[ignore = "live: needs CONFED_LIVE_CLOUD_*; run with `make test-live-cloud`"]
async fn init_refusals_exit_as_documented() {
    let Some(site) = site() else { return };
    let root = site.base_url.trim_end_matches("/wiki").to_string();
    let http = site.base_url.replacen("https://", "http://", 1);
    let wiki = site.base_url.as_str();
    let (user, token) = (site.user.as_str(), site.token.as_str());
    // (what, base URL, user, token, space, exit code, said in the error)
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
        );
        let err = stderr(&out);
        let said = format!("{}{err}", String::from_utf8_lossy(&out.stdout));
        assert_eq!(code(&out), exit, "{what}: {said}");
        assert!(said.contains(says), "{what}: says {says:?}: {said}");
        assert!(!said.contains(&site.token), "{what}: printed the token");
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert!(left.is_empty(), "{what}: wrote {left:?}");
    }
    report();
}

/// `make live-sweep`: delete every test space older than a day — what a
/// killed run, or a deletion Cloud did not finish, left behind.
#[tokio::test]
#[ignore = "live: needs CONFED_LIVE_CLOUD_*; run with `make live-sweep`"]
async fn sweep() {
    let Some(site) = site() else { return };
    let raw = Raw::new(&site);
    let mut path = "api/v2/spaces?limit=250".to_string();
    let mut deleted = 0;
    loop {
        let (status, page) = raw.get(&path).await;
        assert_eq!(status, 200, "{page}");
        for space in page["results"].as_array().cloned().unwrap_or_default() {
            let key = space["key"].as_str().unwrap_or_default();
            let created = space["createdAt"].as_str().and_then(age);
            let kept = key == SCALE_KEY;
            if key.starts_with(PREFIX) && !kept && created.is_some_and(|age| age > SWEEP_AFTER) {
                let (status, body) = raw.delete(&format!("rest/api/space/{key}")).await;
                assert!(
                    status < 300 || status == 404,
                    "deleting {key}: {status} {body}"
                );
                deleted += 1;
            }
        }
        match page["_links"]["next"].as_str() {
            // `next` is a path from the site's root, `/wiki/api/v2/…`.
            Some(next) => path = next.trim_start_matches("/wiki/").to_string(),
            None => break,
        }
    }
    eprintln!("swept {deleted} test space(s)");
    report();
}
