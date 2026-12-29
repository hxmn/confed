use crate::docs_space::{
    init, mutations, start_dc_server, summary, CHILD_FILE, CHILD_PAGE, ROOT_FILE, ROOT_PAGE,
};
use crate::invocation::{confed_authed, envelope, exit_code, read, run, stderr};
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, Request, ResponseTemplate};

#[tokio::test]
async fn an_inline_anchor_must_name_one_place_before_anything_is_sent() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let before = read(dir.path(), ROOT_FILE).unwrap();

    let output = run(confed_authed(
        dir.path(),
        &[
            "comment", "add", ROOT_FILE, "--anchor", "e", "-m", "x", "--push", "--json",
        ],
    ))
    .unwrap();
    assert_eq!(
        exit_code(&output),
        2,
        "ambiguous anchor: {}",
        stderr(&output)
    );

    let output = run(confed_authed(
        dir.path(),
        &[
            "comment",
            "add",
            ROOT_FILE,
            "--anchor",
            "not on the page",
            "-m",
            "x",
            "--push",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 6, "missing anchor: {}", stderr(&output));

    assert!(mutations(&server).await.is_empty(), "nothing was sent");
    assert_eq!(
        read(dir.path(), ROOT_FILE).unwrap(),
        before,
        "nothing was written"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn an_inline_comment_on_data_center_leaves_the_tree_clean() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );

    let fixtures = format!(
        "{}/../confed-dc/tests/fixtures/dc-inline",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut created: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{fixtures}/create.response.json")).unwrap(),
    )
    .unwrap();
    created["originalSelection"] = json!("Welcome");
    let marker = created["markerRef"].as_str().unwrap().to_string();

    Mock::given(method("GET"))
        .and(path("/rest/applinks/1.0/manifest"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("<manifest><version>9.5.4</version></manifest>"),
        )
        .mount(&server)
        .await;

    // Data Center saves a new page version with the marker in it (SPEC-0003#s31)
    let posted = Arc::new(AtomicBool::new(false));
    let seen = posted.clone();
    let wrapped = format!(
        "<p><ac:inline-comment-marker ac:ref=\"{marker}\">Welcome</ac:inline-comment-marker> to the team.</p>"
    );
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{ROOT_PAGE}")))
        .respond_with(move |_: &Request| {
            let (version, body) = if seen.load(Ordering::SeqCst) {
                (4, wrapped.clone())
            } else {
                (3, "<p>Welcome to the team.</p>".to_string())
            };
            let mut page = summary(ROOT_PAGE, "Team Handbook", None, version);
            page["body"] = json!({ "storage": { "value": body, "representation": "storage" } });
            ResponseTemplate::new(200).set_body_json(page)
        })
        .with_priority(1)
        .mount(&server)
        .await;
    let flag = posted.clone();
    Mock::given(method("POST"))
        .and(path("/rest/inlinecomments/1.0/comments"))
        .respond_with(move |req: &Request| {
            let sent: Value = serde_json::from_slice(&req.body).unwrap();
            assert_eq!(sent["originalSelection"], json!("Welcome"));
            assert_eq!(
                (sent["matchIndex"].clone(), sent["numMatches"].clone()),
                (json!(0), json!(1))
            );
            assert_eq!(sent["containerVersion"], json!("3"));
            flag.store(true, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_json(created.clone())
        })
        .expect(1)
        .mount(&server)
        .await;

    let output = run(confed_authed(
        dir.path(),
        &[
            "comment", "add", ROOT_FILE, "--anchor", "Welcome", "-m", "test", "--push", "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "comment").unwrap();
    let posted = &value["result"]["comments"][0];
    assert_eq!(posted["id"], json!("900000099220"), "{value}");
    assert_eq!(posted["kind"], json!("inline"));
    assert_eq!(posted["marker_ref"], json!(marker));
    assert_eq!(posted["anchor"], json!("Welcome"));

    let file = read(dir.path(), ROOT_FILE).unwrap();
    assert!(
        file.contains("<!--c 900000099220 "),
        "the mark carries the real id: {file}"
    );

    let status = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    assert_eq!(status["result"]["clean"], json!(true), "{status}");

    let before = mutations(&server).await.len();
    let dry = run(confed_authed(dir.path(), &["push", "--dry-run", "--json"])).unwrap();
    assert_eq!(exit_code(&dry), 0, "stderr: {}", stderr(&dry));
    assert_eq!(
        mutations(&server).await.len(),
        before,
        "a dry run sends nothing"
    );
    let dry = envelope(&dry, "push").unwrap();
    assert!(
        dry["result"]["pushed"].as_array().is_none_or(Vec::is_empty),
        "nothing to upload: {dry}"
    );

    let list = envelope(
        &run(confed_authed(
            dir.path(),
            &["comment", "list", ROOT_FILE, "--json"],
        ))
        .unwrap(),
        "comment",
    )
    .unwrap();
    let listed = &list["result"]["comments"][0];
    assert_eq!(listed["kind"], json!("inline"), "{list}");
    assert_eq!(listed["anchor"]["text"], json!("Welcome"));
}

#[tokio::test]
async fn markers_without_a_comment_are_reported() {
    let server = start_dc_server().await;
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{CHILD_PAGE}")))
        .respond_with({
            let mut page = summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), 1);
            page["body"] = json!({ "storage": { "value": "<p>First <ac:inline-comment-marker ac:ref=\"gone-1\">week</ac:inline-comment-marker> checklist.</p>", "representation": "storage" } });
            ResponseTemplate::new(200).set_body_json(page)
        })
        .with_priority(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );

    let value = envelope(
        &run(confed_authed(
            dir.path(),
            &["comment", "list", CHILD_FILE, "--json"],
        ))
        .unwrap(),
        "comment",
    )
    .unwrap();
    assert_eq!(
        value["result"]["orphan_markers"],
        json!([{ "ref": "gone-1", "text": "week" }])
    );
}

#[tokio::test]
async fn an_anchor_inside_a_raw_table_is_drafted_in_the_sidecar() {
    let server = start_dc_server().await;
    let storage = "<p>Intro.</p><ac:structured-macro ac:name=\"mystery\"><ac:rich-text-body><table><tbody><tr><td>Ширину данной колонки пользователь может менять.</td></tr></tbody></table></ac:rich-text-body></ac:structured-macro>";
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{CHILD_PAGE}")))
        .respond_with({
            let mut page = summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), 1);
            page["body"] = json!({ "storage": { "value": storage, "representation": "storage" } });
            ResponseTemplate::new(200).set_body_json(page)
        })
        .with_priority(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    assert!(
        read(dir.path(), CHILD_FILE)
            .unwrap()
            .contains("```confluence"),
        "the table is raw"
    );

    let anchor = "Ширину данной колонки пользователь может менять.";
    let output = run(confed_authed(
        dir.path(),
        &[
            "comment",
            "add",
            CHILD_FILE,
            "--anchor",
            anchor,
            "-m",
            "Почему?",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let value = envelope(&output, "comment").unwrap();
    assert_eq!(value["result"]["written_to"], json!("sidecar"), "{value}");
    assert!(
        !read(dir.path(), CHILD_FILE).unwrap().contains("<!--c new"),
        "nothing in the fence"
    );

    let dry = envelope(
        &run(confed_authed(dir.path(), &["push", "--dry-run", "--json"])).unwrap(),
        "push",
    )
    .unwrap();
    let pending = dry["result"]["comments_pending"].to_string();
    assert!(
        pending.contains(anchor),
        "the dry run lists the draft: {dry}"
    );

    let output = run(confed_authed(
        dir.path(),
        &[
            "comment",
            "add",
            CHILD_FILE,
            "--anchor",
            "Intro.",
            "-m",
            "line one\nline two",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(
        envelope(&output, "comment").unwrap()["result"]["written_to"],
        json!("sidecar")
    );
    let sidecar = read(dir.path(), "Team Handbook/.Onboarding/comments.md").unwrap();
    assert!(sidecar.contains("line one\nline two"), "{sidecar}");
}
