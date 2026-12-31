//! Shared loader for the fixture corpus.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use confed_converter::{BlockEntry, ConvertOptions, PageLinks, PageTarget, UserIdAttr};

/// One page of the corpus.
pub struct Fixture {
    /// The file name without its extension.
    pub name: String,
    /// The page, in storage format.
    pub storage: String,
}

/// The directory the corpus is in.
#[must_use]
pub fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures")
}

/// Every `.xml` fixture, in a stable order.
pub fn load() -> Vec<Fixture> {
    let mut out: Vec<Fixture> = std::fs::read_dir(dir())
        .expect("fixtures directory")
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "xml"))
        .map(|e| Fixture {
            name: e.path().file_stem().unwrap().to_string_lossy().into_owned(),
            storage: std::fs::read_to_string(e.path()).expect("fixture is UTF-8"),
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(
        out.len() >= 25,
        "corpus must cover the mapping table; found {}",
        out.len()
    );
    out
}

/// The options the tests convert with: a sidecar directory, one known page link
/// and a site URL, so every link path in the mapping table is exercised.
#[must_use]
pub fn options() -> ConvertOptions {
    let mut page_links = PageLinks::default();
    page_links
        .by_title
        .insert("Runbook".to_string(), "runbook.md".to_string());
    let mut link_targets = HashMap::new();
    link_targets.insert(
        "runbook.md".to_string(),
        PageTarget::Title("Runbook".to_string()),
    );

    let mut users = HashMap::new();
    for (id, name) in [
        ("557058:abcd", "Dana Whitfield"),
        ("557058:aaaa-bbbb", "Sam Okonjo"),
    ] {
        users.insert(
            id.to_string(),
            confed_converter::UserLink {
                display_name: name.to_string(),
                profile_url: format!("https://wiki.example.test/people/{id}"),
                id_attr: UserIdAttr::AccountId,
                id_value: id.to_string(),
            },
        );
    }

    ConvertOptions {
        attachment_dir: ".page".to_string(),
        page_links,
        link_targets,
        base_url: "https://wiki.example.test".to_string(),
        space_key: "TEAM".to_string(),
        users,
        inline_marks: HashMap::default(),
        page_titles: HashMap::default(),
    }
}

/// The Markdown of one block: its lines from `md_span`, as the block map
/// counts them.
#[expect(dead_code, reason = "each test file includes this one and needs a part of it")]
#[must_use]
pub fn block_text(markdown: &str, block: &BlockEntry) -> String {
    let (start, end) = block.md_span;
    markdown
        .split_inclusive('\n')
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}
