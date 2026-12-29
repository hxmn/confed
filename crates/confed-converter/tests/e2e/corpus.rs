use std::collections::HashMap;
use std::io;
use std::path::Path;

use confed_converter::{BlockEntry, ConvertOptions, PageLinks, PageTarget, UserIdAttr};

pub struct Fixture {
    pub name: String,
    pub storage: String,
}

const SMALLEST_CORPUS: usize = 25;

pub fn load() -> io::Result<Vec<Fixture>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut fixtures = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|extension| extension == "xml") {
            let name = path.file_stem().unwrap_or_default();
            fixtures.push(Fixture {
                name: name.to_string_lossy().into_owned(),
                storage: std::fs::read_to_string(&path)?,
            });
        }
    }
    fixtures.sort_by(|a, b| a.name.cmp(&b.name));
    if fixtures.len() < SMALLEST_CORPUS {
        return Err(io::Error::other(format!(
            "the corpus must cover the mapping table; found {} fixtures",
            fixtures.len()
        )));
    }
    Ok(fixtures)
}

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
        inline_marks: HashMap::new(),
        page_titles: HashMap::new(),
    }
}

pub fn block_text(markdown: &str, block: &BlockEntry) -> String {
    let (start, end) = block.md_span;
    markdown
        .split_inclusive('\n')
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}
