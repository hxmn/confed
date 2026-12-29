use crate::checker::{report, Raw};
use crate::failure::Result;
use crate::page_files::{append, page_id};
use crate::site::{require_clean, run_json, Site};
use crate::test_space::TestSpace;
use serde_json::{json, Value};
use std::path::Path;

const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

#[tokio::test]
#[ignore = "slow"]
#[expect(
    clippy::too_many_lines,
    reason = "one story in one space, each step building on the last"
)]
async fn attachments_round_trip() {
    let Some(site) = Site::from_env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let space = TestSpace::create(&site, dir.path()).unwrap();
    let ws = space.clone_into(dir.path(), "ws").unwrap();
    let raw = Raw::new(&site).unwrap();

    run_json(&site, &ws, &["new", "Files", "--push"]).unwrap();
    let id = page_id(&ws.join("Files.md")).unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir(&src).unwrap();
    let mut names = vec!["plan v1.txt", "Отчёт.txt", "pic.png", "big.bin"];
    if cfg!(unix) {
        names.push("a:b?.txt");
    }
    for name in &names {
        let bytes = match *name {
            "pic.png" => PNG.to_vec(),
            "big.bin" => incompressible_bytes(),
            other => format!("{other}\n").into_bytes(),
        };
        std::fs::write(src.join(name), bytes).unwrap();
    }
    let paths: Vec<String> = names
        .iter()
        .map(|n| src.join(n).to_string_lossy().into_owned())
        .collect();
    let mut args = vec!["attach", "Files.md"];
    args.extend(paths.iter().map(String::as_str));
    args.push("--json");
    run_json(&site, &ws, &args).unwrap();
    append(&ws.join("Files.md"), "![](.Files/pic.png)").unwrap();
    run_json(&site, &ws, &["push", "--json"]).unwrap();

    let listed = raw
        .read(&format!("api/v2/pages/{id}/attachments?limit=50"))
        .await
        .unwrap();
    let on_server: Vec<&Value> = listed["results"].as_array().unwrap().iter().collect();
    let mut titles: Vec<&str> = on_server
        .iter()
        .filter_map(|a| a["title"].as_str())
        .collect();
    titles.sort_unstable();
    let mut want = names.clone();
    want.sort_unstable();
    assert_eq!(titles, want, "every file uploaded under its own name");
    let bytes_of = |name: &str| {
        on_server
            .iter()
            .find(|a| a["title"] == json!(name))
            .and_then(|a| a["fileSize"].as_u64())
    };
    assert_eq!(bytes_of("big.bin"), Some(20 * 1024 * 1024));
    let body = raw.read_storage(&id).await.unwrap();
    assert!(
        body.contains("ri:filename=\"pic.png\""),
        "the body shows the image: {body}"
    );
    require_clean(&site, &ws).unwrap();

    std::fs::write(ws.join(".Files/plan v1.txt"), "plan, second version\n").unwrap();
    run_json(&site, &ws, &["push", "--json"]).unwrap();
    let listed = raw
        .read(&format!("api/v2/pages/{id}/attachments?limit=50"))
        .await
        .unwrap();
    let plan = listed["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == json!("plan v1.txt"))
        .cloned();
    assert_eq!(
        plan.unwrap()["version"]["number"],
        json!(2),
        "a new version, not a new file"
    );

    let ws2 = space.clone_into(dir.path(), "ws2").unwrap();
    assert_eq!(
        read_sidecar(&ws2.join(".Files")).unwrap(),
        read_sidecar(&ws.join(".Files")).unwrap(),
        "the same bytes come back"
    );

    run_json(
        &site,
        &ws,
        &[
            "attach",
            "Files.md",
            "--rm",
            "plan v1.txt",
            "--push",
            "--json",
        ],
    )
    .unwrap();
    let listed = raw
        .read(&format!("api/v2/pages/{id}/attachments?limit=50"))
        .await
        .unwrap();
    assert!(
        !listed["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["title"] == json!("plan v1.txt")),
        "deleted on the server"
    );
    require_clean(&site, &ws).unwrap();
    report();
}

fn incompressible_bytes() -> Vec<u8> {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    (0..20 * 1024 * 1024)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[3]
        })
        .collect()
}

fn read_sidecar(dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        if entry.path().is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            files.push((name, std::fs::read(entry.path())?));
        }
    }
    files.sort();
    Ok(files)
}
