use crate::docs_space::{init, mutations, start_dc_server, ROOT_FILE, ROOT_PAGE, SPACE};
use crate::invocation::{confed_authed, envelope, exit_code, read, run, stderr, stdout};
use serde_json::json;
use std::path::Path;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const NOT_ATTACHED: u8 = 0;
const ATTACHED: u8 = 1;
const DELETED: u8 = 2;

// A new file leaves the version of its page alone, and no search shows a deletion (SPEC-0003#s32)
async fn mount_attached_root(server: &MockServer) -> std::sync::Arc<std::sync::atomic::AtomicU8> {
    use std::sync::atomic::{AtomicU8, Ordering};
    let stage = std::sync::Arc::new(AtomicU8::new(NOT_ATTACHED));

    let current = stage.clone();
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{ROOT_PAGE}/child/attachment")))
        .respond_with(move |_: &Request| {
            let results = if current.load(Ordering::SeqCst) == ATTACHED {
                json!([{
                    "id": "3001", "type": "attachment", "status": "current",
                    "title": "report.pdf",
                    "container": { "id": ROOT_PAGE, "type": "page" },
                    "version": { "number": 1 },
                    "extensions": { "fileSize": 17, "mediaType": "application/pdf" },
                    "_links": {
                        "download": format!("/download/attachments/{ROOT_PAGE}/report.pdf?version=1")
                    }
                }])
            } else {
                json!([])
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "results": results, "start": 0, "limit": 100, "_links": {}
            }))
        })
        .with_priority(1)
        .mount(server)
        .await;

    let current = stage.clone();
    Mock::given(method("GET"))
        .and(path("/rest/api/search"))
        .and(is_attachment_search)
        .respond_with(move |_: &Request| {
            let results = if current.load(Ordering::SeqCst) == ATTACHED {
                json!([{
                    "content": {
                        "id": "3001", "type": "attachment", "status": "current",
                        "title": "report.pdf",
                        "container": { "id": ROOT_PAGE, "type": "page" }
                    },
                    "title": "report.pdf",
                    "url": format!("/pages/viewpage.action?pageId={ROOT_PAGE}")
                }])
            } else {
                json!([])
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "results": results, "start": 0, "limit": 100, "_links": {}
            }))
        })
        .with_priority(1)
        .mount(server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!(
            "/download/attachments/{ROOT_PAGE}/report.pdf"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"quarterly numbers".to_vec()))
        .mount(server)
        .await;
    stage
}

fn is_attachment_search(request: &Request) -> bool {
    request.url.query_pairs().any(|(key, value)| {
        key == "cql"
            && value.starts_with(&format!("space = \"{SPACE}\" and type = attachment and "))
            && value.contains("lastmodified >= now(\"-")
    })
}

async fn attachment_reads(server: &MockServer) -> usize {
    let route = format!("/rest/api/content/{ROOT_PAGE}/child/attachment");
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == route)
        .count()
}

#[tokio::test]
async fn attaching_a_file_from_its_own_sidecar_keeps_its_bytes() {
    let server = start_dc_server().await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/rest/api/content/{ROOT_PAGE}/child/attachment"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "att-9", "type": "attachment", "title": "a.png",
                "version": { "number": 1 },
                "extensions": { "fileSize": 150_000, "mediaType": "image/png" }
            }],
            "size": 1
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"])).unwrap()),
        0
    );

    let bytes: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
    let inside = dir.path().join(".Team Handbook/a.png");
    std::fs::create_dir_all(inside.parent().unwrap()).unwrap();
    std::fs::write(&inside, &bytes).unwrap();

    let output = run(confed_authed(
        dir.path(),
        &[
            "attach",
            ROOT_FILE,
            inside.to_str().unwrap(),
            "--push",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "attach").unwrap();
    assert_eq!(
        value["result"]["attached"][0]["size"],
        json!(150_000),
        "{value}"
    );
    assert_eq!(
        std::fs::read(&inside).unwrap(),
        bytes,
        "the file on disk is untouched"
    );

    let uploads: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/child/attachment"))
        .collect();
    assert_eq!(uploads.len(), 1);
    assert!(
        uploads[0]
            .body
            .windows(bytes.len())
            .any(|w| w == bytes.as_slice()),
        "the upload carries the file's bytes"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn attach_rm_deletes_on_the_server_or_says_it_did_not() {
    let server = start_dc_server().await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/rest/api/content/{ROOT_PAGE}/child/attachment"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "att-9", "type": "attachment", "title": "diagram.png",
                "version": { "number": 1 },
                "extensions": { "fileSize": 7, "mediaType": "image/png" }
            }],
            "size": 1
        })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/rest/api/content/att-9"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull", "--json"])).unwrap()),
        0
    );

    std::fs::write(dir.path().join("notes.txt"), "keep").unwrap();
    for name in ["../notes.txt", "/etc/hostname", "..", "a/b.png"] {
        let output = run(confed_authed(
            dir.path(),
            &["attach", ROOT_FILE, "--rm", name],
        ))
        .unwrap();
        assert_eq!(exit_code(&output), 2, "{name}: {}", stderr(&output));
    }
    assert!(dir.path().join("notes.txt").exists());

    let output = run(confed_authed(
        dir.path(),
        &["attach", ROOT_FILE, "--rm", "ghost.png"],
    ))
    .unwrap();
    assert_ne!(
        exit_code(&output),
        0,
        "a no-op must not exit 0: {}",
        stdout(&output)
    );
    assert!(
        stderr(&output).contains("ghost.png"),
        "stderr: {}",
        stderr(&output)
    );

    let source = dir.path().join("diagram.png");
    std::fs::write(&source, b"content").unwrap();
    let output = run(confed_authed(
        dir.path(),
        &[
            "attach",
            ROOT_FILE,
            source.to_str().unwrap(),
            "--push",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "attach").unwrap();
    assert_eq!(
        value["result"]["push"]["attachments_uploaded"],
        json!([".Team Handbook/diagram.png"]),
        "push names the file it uploaded"
    );

    let output = run(confed_authed(
        dir.path(),
        &["attach", ROOT_FILE, "--rm", "diagram.png", "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "attach").unwrap();
    assert_eq!(value["result"]["removed_locally"], json!(true));
    assert_eq!(value["result"]["removed_on_server"], json!(false));
    assert_eq!(value["result"]["staged"], json!(true));
    assert_eq!(value["result"]["needs"], json!("--allow-delete"));
    assert!(
        value["warnings"].to_string().contains("--allow-delete"),
        "{value}"
    );
    assert!(
        !mutations(&server)
            .await
            .contains(&"DELETE /rest/api/content/att-9".to_string()),
        "nothing was deleted yet"
    );

    let dry = envelope(
        &run(confed_authed(dir.path(), &["push", "--dry-run", "--json"])).unwrap(),
        "push",
    )
    .unwrap();
    let held = dry["result"]["skipped"].to_string();
    assert!(
        held.contains("diagram.png") && held.contains("--allow-delete"),
        "{dry}"
    );

    let value = envelope(
        &run(confed_authed(dir.path(), &["push", "--json"])).unwrap(),
        "push",
    )
    .unwrap();
    assert_eq!(value["result"]["attachments_deleted"], json!([]));
    let blocked = value["result"]["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["path"] == json!(".Team Handbook/diagram.png"))
        .unwrap_or_else(|| panic!("the refusal is reported: {}", value["result"]));
    assert!(blocked["reason"]
        .as_str()
        .unwrap()
        .contains("--allow-delete"));

    let value = envelope(
        &run(confed_authed(
            dir.path(),
            &["push", "--allow-delete", "--json"],
        ))
        .unwrap(),
        "push",
    )
    .unwrap();
    assert_eq!(
        value["result"]["attachments_deleted"],
        json!([".Team Handbook/diagram.png"]),
        "the deletion finally happens and is named"
    );
    assert!(
        mutations(&server)
            .await
            .contains(&"DELETE /rest/api/content/att-9".to_string()),
        "the request really left the machine"
    );

    assert_eq!(
        exit_code(
            &run(confed_authed(
                dir.path(),
                &[
                    "attach",
                    ROOT_FILE,
                    source.to_str().unwrap(),
                    "--push",
                    "--json"
                ]
            ))
            .unwrap()
        ),
        0
    );
    let before = mutations(&server).await.len();
    let output = run(confed_authed(
        dir.path(),
        &[
            "attach",
            ROOT_FILE,
            "--rm",
            "diagram.png",
            "--push",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "attach").unwrap();
    assert_eq!(value["result"]["removed_on_server"], json!(true));
    assert_eq!(value["result"]["staged"], json!(false));
    assert_eq!(
        value["result"]["push"]["attachments_deleted"],
        json!([".Team Handbook/diagram.png"])
    );
    assert!(
        mutations(&server).await.len() > before,
        "--push made a request"
    );
    assert!(
        !dir.path().join(".Team Handbook/diagram.png").exists(),
        "and the local copy is gone too"
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one workspace, each step building on the last"
)]
async fn a_file_attached_on_the_server_is_pulled_though_its_page_did_not_change() {
    use std::sync::atomic::Ordering;

    let server = start_dc_server().await;
    let stage = mount_attached_root(&server).await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );
    let local = ".Team Handbook/report.pdf";
    let listed = |dir: &Path| {
        let list = envelope(
            &run(confed_authed(
                dir,
                &["attach", ROOT_FILE, "--list", "--json"],
            ))
            .unwrap(),
            "attach",
        )
        .unwrap();
        list["result"]["attachments"].clone()
    };
    assert_eq!(listed(dir.path()), json!([]));

    let reads = attachment_reads(&server).await;
    let quiet = run(confed_authed(dir.path(), &["pull", "--json"])).unwrap();
    assert_eq!(exit_code(&quiet), 0, "stderr: {}", stderr(&quiet));
    let quiet = envelope(&quiet, "pull").unwrap();
    assert_eq!(quiet["result"]["updated"], json!([]), "{quiet}");
    assert_eq!(
        attachment_reads(&server).await,
        reads,
        "an unchanged page costs no listing"
    );
    let searches = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| is_attachment_search(r))
        .count();
    assert_eq!(
        searches, 1,
        "the first pull fetched everything; the second one asked"
    );

    stage.store(ATTACHED, Ordering::SeqCst);
    let output = run(confed_authed(dir.path(), &["pull", "--json"])).unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull").unwrap();
    assert_eq!(value["warnings"], json!([]), "{value}");
    let updated = value["result"]["updated"].as_array().expect("updated");
    assert_eq!(updated.len(), 1, "{value}");
    assert_eq!(updated[0]["page_id"], json!(ROOT_PAGE));
    assert_eq!(updated[0]["path"], json!(ROOT_FILE));
    assert_eq!(updated[0]["ops"], json!(["attachments"]));
    assert_eq!(
        (&updated[0]["from_version"], &updated[0]["to_version"]),
        (&json!(3), &json!(3))
    );
    assert_eq!(value["result"]["attachments_downloaded"], json!(1));
    assert_eq!(value["result"]["attachments_removed"], json!(0));

    assert_eq!(
        std::fs::read(dir.path().join(local)).unwrap(),
        b"quarterly numbers"
    );
    let page = read(dir.path(), ROOT_FILE).unwrap();
    assert!(
        page.contains("file: report.pdf"),
        "the frontmatter lists it: {page}"
    );
    assert!(page.contains("version: 3"), "{page}");
    let attachments = listed(dir.path());
    assert_eq!(attachments[0]["file"], json!("report.pdf"), "{attachments}");
    assert_eq!(attachments[0]["downloaded"], json!(true), "{attachments}");
    let status = envelope(
        &run(confed_authed(dir.path(), &["status", "--json"])).unwrap(),
        "status",
    )
    .unwrap();
    assert_eq!(
        status["result"]["clean"],
        json!(true),
        "an attachment is not a page edit: {status}"
    );

    for args in [
        &["pull", "--page", ROOT_PAGE, "--json"][..],
        &["pull", "--force", "--page", ROOT_PAGE, "--json"][..],
        &["pull", ROOT_FILE, "--json"][..],
        &["fetch", "--page", ROOT_PAGE, "--json"][..],
    ] {
        let before = attachment_reads(&server).await;
        let output = run(confed_authed(dir.path(), args)).unwrap();
        assert_eq!(exit_code(&output), 0, "{args:?}: {}", stderr(&output));
        let value = envelope(&output, args[0]).unwrap();
        assert_eq!(attachment_reads(&server).await, before + 1, "{args:?}");
        if args[0] == "pull" {
            assert_eq!(
                value["result"]["attachments_downloaded"],
                json!(0),
                "{args:?}: {value}"
            );
        }
    }

    stage.store(DELETED, Ordering::SeqCst);
    let value = envelope(
        &run(confed_authed(dir.path(), &["pull", "--json"])).unwrap(),
        "pull",
    )
    .unwrap();
    assert_eq!(value["result"]["updated"], json!([]), "{value}");
    assert!(dir.path().join(local).exists());

    let output = run(confed_authed(
        dir.path(),
        &["pull", "--page", ROOT_PAGE, "--json"],
    ))
    .unwrap();
    assert_eq!(exit_code(&output), 0, "stderr: {}", stderr(&output));
    let value = envelope(&output, "pull").unwrap();
    assert_eq!(value["warnings"], json!([]), "{value}");
    assert_eq!(
        value["result"]["updated"][0]["ops"],
        json!(["attachments"]),
        "{value}"
    );
    assert_eq!(value["result"]["attachments_removed"], json!(1), "{value}");
    assert!(
        !dir.path().join(local).exists(),
        "the local copy went with it"
    );
    assert!(
        !read(dir.path(), ROOT_FILE).unwrap().contains("report.pdf"),
        "and so did its entry"
    );
    assert_eq!(listed(dir.path()), json!([]));

    let push = envelope(
        &run(confed_authed(dir.path(), &["push", "--json"])).unwrap(),
        "push",
    )
    .unwrap();
    assert_eq!(push["result"]["attachments_uploaded"], json!([]), "{push}");
    assert!(
        mutations(&server).await.is_empty(),
        "none of this changes anything on the server"
    );
}

#[tokio::test]
async fn a_failed_attachment_search_is_a_warning_not_silence() {
    let server = start_dc_server().await;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(exit_code(&init(dir.path(), &server).unwrap()), 0);
    assert_eq!(
        exit_code(&run(confed_authed(dir.path(), &["pull"])).unwrap()),
        0
    );

    Mock::given(method("GET"))
        .and(path("/rest/api/search"))
        .and(is_attachment_search)
        .respond_with(ResponseTemplate::new(400).set_body_string("Could not parse cql"))
        .with_priority(1)
        .mount(&server)
        .await;

    let output = run(confed_authed(dir.path(), &["pull", "--json"])).unwrap();
    assert_eq!(
        exit_code(&output),
        0,
        "the pages still pull: {}",
        stderr(&output)
    );
    let value = envelope(&output, "pull").unwrap();
    let warnings = value["warnings"].as_array().expect("warnings");
    assert_eq!(warnings.len(), 1, "{value}");
    let warning = warnings[0].as_str().unwrap();
    assert!(warning.contains("which attachments changed"), "{warning}");
    assert!(
        warning.contains("confed pull <page>"),
        "it names the way out: {warning}"
    );

    let output = run(confed_authed(dir.path(), &["fetch", "--json"])).unwrap();
    let value = envelope(&output, "fetch").unwrap();
    assert!(
        value["result"]["attachment_check_failed"].is_string(),
        "{value}"
    );
    assert_eq!(
        value["warnings"].as_array().map(Vec::len),
        Some(1),
        "{value}"
    );
}
