use crate::checker::{next_page, report, Raw};
use crate::failure::Result;
use crate::page_files::{page_id, page_paths, walk};
use crate::site::{confed, exit_code, run_json, stderr, stdout, Site};
use crate::test_space::{unique_number, SCALE_KEY};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

const SECTIONS: usize = 20;
const PER_SECTION: usize = 29;
const SCALE_PAGES: usize = SECTIONS * (1 + PER_SECTION);
const SCALE_FILES: usize = 200;

#[tokio::test]
#[ignore = "slow"]
async fn a_large_space_clones_through_the_rate_limit() {
    let Some(site) = Site::from_env() else { return };
    if std::env::var("CONFED_LIVE_CLOUD_SCALE").ok().as_deref() != Some("1") {
        eprintln!("skipped: set CONFED_LIVE_CLOUD_SCALE=1 to run the scale test");
        return;
    }
    let raw = Raw::new(&site).unwrap();
    let dir = tempfile::tempdir().unwrap();
    ensure_scale_space(&site, &raw, dir.path()).await.unwrap();

    let started = std::time::Instant::now();
    let out = confed(
        &site,
        dir.path(),
        &[
            "clone",
            SCALE_KEY,
            "big",
            "--credential-store",
            "sqlite",
            "--json",
            "--log",
            "confed::http=debug",
        ],
    )
    .unwrap();
    let took = started.elapsed();
    assert_eq!(exit_code(&out), 0, "clone: {}", stdout(&out));
    let log = stderr(&out);
    let requests = print_routes(&log);
    let limited = log
        .lines()
        .filter(|l| l.contains("retrying") && l.contains("429"))
        .count();
    eprintln!(
        "scale: cloned {SCALE_PAGES} pages and {SCALE_FILES} attachments in {:.1} s with {requests} \
         requests, {limited} answered 429",
        took.as_secs_f64()
    );
    // A 429 is a budget spent, not a failure, so only report it (SPEC-0002#s48)
    if limited > 0 {
        eprintln!("scale: {limited} requests were answered 429 and retried");
    }

    let ws = dir.path().join("big");
    let mut ids: Vec<String> = page_paths(&ws)
        .iter()
        .map(|file| page_id(file).unwrap())
        .collect();
    let attachments = walk(&ws).iter().filter(|file| is_attachment(file)).count();
    let pages = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), pages, "each page once");
    assert_eq!(pages, SCALE_PAGES + 1, "every page and the home page");
    assert_eq!(attachments, SCALE_FILES, "every attachment");

    let edited = page_id(&ws.join("Section 01/Page 01-01.md")).unwrap();
    let stamp = unique_number();
    raw.update_page(
        &edited,
        "Page 01-01",
        "storage",
        &format!("<p>Edited at {stamp}.</p>"),
    )
    .await
    .unwrap();
    let fetched = run_json(&site, &ws, &["fetch"]).unwrap();
    assert_eq!(
        fetched["fetched"],
        json!(1),
        "only the edited page's body: {fetched}"
    );
    report();
}

fn print_routes(log: &str) -> usize {
    let mut routes: BTreeMap<String, usize> = BTreeMap::new();
    for line in log.lines().filter(|l| l.contains(" response status=")) {
        let context = line.split("context=\"").nth(1).unwrap_or("?");
        let path = context.split(['"', '?']).next().unwrap_or_default();
        let without_ids = |segment| match segment {
            s if str::contains(s, |c: char| c.is_ascii_digit()) => "N",
            s => s,
        };
        let route: Vec<&str> = path.split('/').map(without_ids).collect();
        *routes.entry(route.join("/")).or_default() += 1;
    }
    let requests = routes.values().sum();
    let mut busiest: Vec<_> = routes.into_iter().collect();
    busiest.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    for (route, count) in busiest.iter().take(12) {
        eprintln!("scale: {count:>5}  {route}");
    }
    requests
}

fn is_attachment(file: &Path) -> bool {
    let in_sidecar = file
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|dir| dir.to_string_lossy().starts_with('.'));
    in_sidecar
        && file
            .file_name()
            .is_some_and(|name| name != "comments.md" && name != "storage.xml")
}

async fn count_pages(raw: &Raw, space_id: &str) -> Result<usize> {
    let mut path = Some(format!("api/v2/spaces/{space_id}/pages?limit=250"));
    let mut count = 0;
    while let Some(route) = path {
        let page = raw.read(&route).await?;
        count += page["results"].as_array().map_or(0, Vec::len);
        path = next_page(&page);
    }
    Ok(count)
}

async fn ensure_scale_space(site: &Site, raw: &Raw, dir: &Path) -> Result {
    if raw.get(&format!("rest/api/space/{SCALE_KEY}")).await?.0 == 404 {
        run_json(
            site,
            dir,
            &[
                "space",
                "create",
                SCALE_KEY,
                "--name",
                "confed live test, scale",
                "--description",
                "Made by the confed test suite for its scale test, and kept; the sweep leaves it.",
                "-y",
            ],
        )?;
    }
    let space_id = raw.read_space_id(SCALE_KEY).await?;
    if count_pages(raw, &space_id).await? > SCALE_PAGES {
        return Ok(());
    }
    let ws = dir.join("seed");
    run_json(
        site,
        dir,
        &["clone", SCALE_KEY, "seed", "--credential-store", "sqlite"],
    )?;
    let mut files = 0;
    for s in 1..=SECTIONS {
        let section = format!("Section {s:02}");
        let file = ws.join(format!("{section}.md"));
        if !file.exists() {
            std::fs::write(
                &file,
                format!("---\ntitle: {section}\n---\n\nPages of {section}.\n"),
            )?;
        }
        std::fs::create_dir_all(ws.join(&section))?;
        for p in 1..=PER_SECTION {
            let title = format!("Page {s:02}-{p:02}");
            let file = ws.join(&section).join(format!("{title}.md"));
            if !file.exists() {
                let body = format!("---\ntitle: {title}\n---\n\nText of {title}.\n");
                std::fs::write(&file, body)?;
            }
            if files < SCALE_FILES {
                let sidecar = ws.join(&section).join(format!(".{title}"));
                std::fs::create_dir_all(&sidecar)?;
                std::fs::write(
                    sidecar.join(format!("note-{s:02}-{p:02}.txt")),
                    title.as_bytes(),
                )?;
                files += 1;
            }
        }
    }
    run_json(site, &ws, &["push"])?;
    Ok(())
}
