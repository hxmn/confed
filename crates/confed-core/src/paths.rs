//! Mapping the page hierarchy onto the filesystem, and links between files.

use crate::error::{ConfedError, Result};
use crate::slug::{page_path, sidecar_dir_name, slugify, SlugAllocator};
use std::collections::HashMap;

/// The minimum a page needs for confed to decide where its file goes.
#[derive(Clone, Debug)]
pub struct PagePlacement {
    pub page_id: String,
    pub title: String,
    pub parent_id: Option<String>,
    pub position: Option<i64>,
}

/// Where a page's files live.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub slug: String,
    /// Workspace-relative path of the Markdown file.
    pub path: String,
    /// Workspace-relative path of the hidden sidecar directory.
    pub sidecar: String,
}

/// Assign a path to every page, honoring the hierarchy and resolving collisions.
///
/// `existing` maps page id → the slug already on disk, so a page that has been
/// pulled before keeps its filename even if a sibling would now sort first.
/// Where every live page's file goes, from what fetch recorded: the same
/// answer `pull` acts on, so `status` can name the file a new page will get.
pub fn plan_from_records(
    remote: &[crate::state::RemotePage],
    base: &[crate::state::PageRecord],
) -> HashMap<String, Placement> {
    let pages: Vec<PagePlacement> = remote
        .iter()
        .filter(|r| !r.deleted)
        .map(|r| PagePlacement {
            page_id: r.page_id.clone(),
            title: r.title.clone(),
            parent_id: r.parent_id.clone(),
            position: r.position,
        })
        .collect();
    // Every tracked page keeps the name it has on disk, and those names are
    // reserved before any other is given out: a sibling renamed on the server,
    // or a new page, never takes a file that is there. The one exception is a
    // page renamed on the server whose slug is still the one confed derived
    // from the title it last synced — its file follows the new title (a name
    // the user chose for it wins, and only the title changes).
    let titles: HashMap<&str, &str> = remote
        .iter()
        .map(|r| (r.page_id.as_str(), r.title.as_str()))
        .collect();
    let existing: HashMap<String, String> = base
        .iter()
        .filter(|b| {
            let renamed = titles
                .get(b.page_id.as_str())
                .is_some_and(|t| *t != b.title);
            !renamed || b.slug != slugify(&b.title)
        })
        .map(|b| (b.page_id.clone(), b.slug.clone()))
        .collect();
    plan_paths(&pages, &existing)
}

pub fn plan_paths(
    pages: &[PagePlacement],
    existing: &HashMap<String, String>,
) -> HashMap<String, Placement> {
    let by_id: HashMap<&str, &PagePlacement> =
        pages.iter().map(|p| (p.page_id.as_str(), p)).collect();

    // Group siblings so collisions are resolved per directory, not globally.
    // A page whose parent is not in the listing (a folder, a restricted or
    // trashed page) is placed at the top, so it is a sibling of the top-level
    // pages there, not of the other children of its unseen parent.
    let mut children: HashMap<Option<String>, Vec<&PagePlacement>> = HashMap::new();
    for page in pages {
        let parent = page
            .parent_id
            .clone()
            .filter(|id| by_id.contains_key(id.as_str()));
        children.entry(parent).or_default().push(page);
    }
    for siblings in children.values_mut() {
        siblings.sort_by(|a, b| {
            a.position
                .cmp(&b.position)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.page_id.cmp(&b.page_id))
        });
    }

    let mut slugs: HashMap<String, String> = HashMap::new();
    for siblings in children.values() {
        let mut allocator = SlugAllocator::new();
        // Names already on disk win, so a re-pull never renames a stable file.
        for page in siblings {
            if let Some(slug) = existing.get(&page.page_id) {
                allocator.reserve(slug, &page.page_id);
                slugs.insert(page.page_id.clone(), slug.clone());
            }
        }
        for page in siblings {
            if slugs.contains_key(&page.page_id) {
                continue;
            }
            let slug = allocator.allocate(&page.title, &page.page_id);
            slugs.insert(page.page_id.clone(), slug);
        }
    }

    let mut out = HashMap::new();
    for page in pages {
        let Some(slug) = slugs.get(&page.page_id) else {
            continue;
        };
        let ancestors = ancestor_slugs(page, &by_id, &slugs);
        let path = page_path(&ancestors, slug);
        let sidecar = {
            let mut parts = ancestors;
            parts.push(sidecar_dir_name(slug));
            parts.join("/")
        };
        out.insert(
            page.page_id.clone(),
            Placement {
                slug: slug.clone(),
                path,
                sidecar,
            },
        );
    }
    out
}

/// Slugs of a page's ancestors, root first. Cycles and missing parents are
/// treated as "no parent" rather than looping forever.
fn ancestor_slugs(
    page: &PagePlacement,
    by_id: &HashMap<&str, &PagePlacement>,
    slugs: &HashMap<String, String>,
) -> Vec<String> {
    let mut chain = Vec::new();
    let mut seen = vec![page.page_id.clone()];
    let mut current = page.parent_id.clone();

    while let Some(parent_id) = current {
        if seen.contains(&parent_id) {
            break;
        }
        let Some(parent) = by_id.get(parent_id.as_str()) else {
            break;
        };
        let slug = slugs
            .get(&parent_id)
            .cloned()
            .unwrap_or_else(|| slugify(&parent.title));
        chain.push(slug);
        seen.push(parent_id.clone());
        current = parent.parent_id.clone();
    }
    chain.reverse();
    chain
}

/// A Markdown link from one workspace file to another, e.g.
/// `Handbook/Onboarding.md` → `Handbook/Policies.md` is `Policies.md`.
pub fn relative_link(from: &str, to: &str) -> String {
    let from_dir: Vec<&str> = {
        let mut parts: Vec<&str> = from.split('/').collect();
        parts.pop();
        parts
    };
    let to_parts: Vec<&str> = to.split('/').collect();

    let common = from_dir
        .iter()
        .zip(to_parts.iter())
        .take_while(|(a, b)| a == b)
        .count();

    let mut out: Vec<String> = std::iter::repeat_n("..".to_string(), from_dir.len() - common)
        .chain(to_parts[common..].iter().map(|s| (*s).to_string()))
        .collect();

    if out.is_empty() {
        out.push(to_parts.last().copied().unwrap_or_default().to_string());
    }
    out.join("/")
}

/// The page's body exactly as Confluence stores it, kept in the sidecar next to
/// the Markdown. It is a faithful copy for reading and diffing, not an input:
/// pushes are built from the Markdown and the block map, so editing this file
/// changes nothing.
pub const STORAGE_FILENAME: &str = "storage.xml";

/// Where a page's storage-format copy lives: `a/Page.md` → `a/.Page/storage.xml`.
pub fn storage_file_for(page_path: &str) -> String {
    format!("{}/{STORAGE_FILENAME}", sidecar_for(page_path))
}

/// The sidecar directory for a page file: `a/b/Page.md` → `a/b/.Page`.
/// `path` as a place inside the workspace — relative, and not climbing out
/// of it — or why it is not one. For paths a person typed: a page file goes
/// nowhere else.
pub fn checked_relative(path: &str) -> Result<String> {
    let path = path.replace('\\', "/");
    let absolute = path.starts_with('/')
        || path.as_bytes().get(1) == Some(&b':')
        || std::path::Path::new(&path).is_absolute();
    let mut parts: Vec<&str> = Vec::new();
    let mut climbs = absolute;
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => climbs |= parts.pop().is_none(),
            other => parts.push(other),
        }
    }
    if climbs || parts.is_empty() {
        return Err(ConfedError::usage(format!(
            "{path} is not a path inside this workspace"
        )));
    }
    Ok(parts.join("/"))
}

pub fn sidecar_for(path: &str) -> String {
    let stem = path.strip_suffix(".md").unwrap_or(path);
    match stem.rsplit_once('/') {
        Some((dir, name)) => format!("{dir}/.{name}"),
        None => format!(".{stem}"),
    }
}

/// The sidecar path as referenced from inside the page body (no directory part).
pub fn sidecar_ref(path: &str) -> String {
    let stem = path.strip_suffix(".md").unwrap_or(path);
    let name = stem.rsplit('/').next().unwrap_or(stem);
    format!(".{name}")
}

/// The directory a page's children live in: `a/Page.md` → `a/Page`.
pub fn children_dir(path: &str) -> String {
    path.strip_suffix(".md").unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_inside_the_workspace_are_taken() {
        assert_eq!(
            checked_relative("Team Handbook/./Onboarding.md").unwrap(),
            "Team Handbook/Onboarding.md"
        );
        assert_eq!(checked_relative("a/b/../Фраза.md").unwrap(), "a/Фраза.md");
        for outside in [
            "../x.md",
            "a/../../x.md",
            "/tmp/x.md",
            "C:/x.md",
            "\\\\host\\share\\x.md",
            "",
            ".",
        ] {
            assert!(checked_relative(outside).is_err(), "{outside:?}");
        }
    }

    fn page(id: &str, title: &str, parent: Option<&str>) -> PagePlacement {
        PagePlacement {
            page_id: id.into(),
            title: title.into(),
            parent_id: parent.map(str::to_string),
            position: None,
        }
    }

    #[test]
    fn children_nest_under_a_directory_named_for_the_parent() {
        let pages = vec![
            page("1", "Team Handbook", None),
            page("2", "Onboarding", Some("1")),
            page("3", "Week One", Some("2")),
        ];
        let placed = plan_paths(&pages, &HashMap::new());

        assert_eq!(placed["1"].path, "Team Handbook.md");
        assert_eq!(placed["2"].path, "Team Handbook/Onboarding.md");
        assert_eq!(placed["3"].path, "Team Handbook/Onboarding/Week One.md");
        assert_eq!(placed["2"].sidecar, "Team Handbook/.Onboarding");
    }

    #[test]
    fn siblings_with_the_same_title_get_distinct_files() {
        let pages = vec![
            page("1", "Parent", None),
            page("2", "Plan", Some("1")),
            page("3", "Plan", Some("1")),
        ];
        let placed = plan_paths(&pages, &HashMap::new());
        assert_ne!(placed["2"].path, placed["3"].path);
        assert!(placed["3"].path.contains('~'));
    }

    #[test]
    fn a_page_whose_parent_is_not_listed_does_not_share_a_top_level_file() {
        // Its parent (a folder, or a restricted page) is not in the listing,
        // so it lands at the top, beside a page with the same slug.
        let pages = vec![
            page("1002", "Notes?", None),
            page("1003", "Notes:", Some("9999")),
        ];
        let placed = plan_paths(&pages, &HashMap::new());
        assert_ne!(placed["1002"].path, placed["1003"].path);
        assert_ne!(placed["1002"].sidecar, placed["1003"].sidecar);
        assert!(
            !placed["1003"].path.contains('/'),
            "{}",
            placed["1003"].path
        );
    }

    #[test]
    fn identical_titles_under_different_parents_do_not_collide() {
        let pages = vec![
            page("1", "A", None),
            page("2", "B", None),
            page("3", "Notes", Some("1")),
            page("4", "Notes", Some("2")),
        ];
        let placed = plan_paths(&pages, &HashMap::new());
        assert_eq!(placed["3"].path, "A/Notes.md");
        assert_eq!(placed["4"].path, "B/Notes.md");
    }

    #[test]
    fn a_filename_already_on_disk_is_kept() {
        let pages = vec![
            page("1", "Parent", None),
            page("2", "Renamed On Server", Some("1")),
        ];
        let existing = [("2".to_string(), "Original Name".to_string())]
            .into_iter()
            .collect();
        let placed = plan_paths(&pages, &existing);
        assert_eq!(placed["2"].path, "Parent/Original Name.md");
    }

    #[test]
    fn a_missing_parent_places_the_page_at_the_root() {
        let pages = vec![page("2", "Orphan", Some("does-not-exist"))];
        let placed = plan_paths(&pages, &HashMap::new());
        assert_eq!(placed["2"].path, "Orphan.md");
    }

    #[test]
    fn a_parent_cycle_does_not_hang() {
        let pages = vec![page("1", "A", Some("2")), page("2", "B", Some("1"))];
        let placed = plan_paths(&pages, &HashMap::new());
        assert_eq!(placed.len(), 2, "both pages still get a path");
    }

    #[test]
    fn ordering_by_position_decides_who_keeps_the_plain_slug() {
        let mut first = page("9", "Plan", None);
        first.position = Some(1);
        let mut second = page("1", "Plan", None);
        second.position = Some(2);

        let placed = plan_paths(&[second, first], &HashMap::new());
        assert_eq!(
            placed["9"].path, "Plan.md",
            "position 1 wins the plain name"
        );
        assert!(placed["1"].path.contains('~'));
    }

    fn remote(id: &str, title: &str) -> crate::state::RemotePage {
        crate::state::RemotePage {
            page_id: id.into(),
            title: title.into(),
            parent_id: None,
            position: None,
            version: 2,
            status: "current".into(),
            labels: vec![],
            author: None,
            created_at: None,
            updated_at: None,
            storage_body: None,
            storage_hash: None,
            fetched_at: String::new(),
            deleted: false,
        }
    }

    fn base(id: &str, title: &str, slug: &str) -> crate::state::PageRecord {
        crate::state::PageRecord {
            page_id: id.into(),
            title: title.into(),
            slug: slug.into(),
            local_path: format!("{slug}.md"),
            parent_id: None,
            position: None,
            version: 1,
            status: "current".into(),
            labels: vec![],
            author: None,
            created_at: None,
            updated_at: None,
            storage_body: String::new(),
            storage_hash: String::new(),
            markdown_hash: String::new(),
            block_map: None,
            sync_state: crate::state::SyncState::Clean,
            synced_at: String::new(),
            render_key: String::new(),
        }
    }

    /// A page renamed on the server onto the name of a sibling's file never
    /// takes that file: every tracked page keeps the name it has on disk, and
    /// the renamed one is told apart — whichever sorts first, and also when
    /// the names differ only in case, Unicode normalization or a trailing dot.
    #[test]
    fn a_server_rename_never_takes_a_siblings_file() {
        for (sibling, renamed_to) in [
            ("Q3-Q4", "Q3/Q4"),
            ("Plan", "Plan."),
            ("trailing space", "trailing space."),
            ("Notes", "notes"),
            ("Caf\u{e9}", "Cafe\u{301}"),
        ] {
            let sibling_slug = slugify(sibling);
            // The renamed page sorts first, so it would win the plain name.
            let mut first = remote("1001", renamed_to);
            first.position = Some(1);
            let mut second = remote("1002", sibling);
            second.position = Some(2);
            let remote = [first, second];
            let bases = [
                base("1001", "Planning", "Planning"),
                base("1002", sibling, &sibling_slug),
            ];
            let placed = plan_from_records(&remote, &bases);
            assert_eq!(
                placed["1002"].path,
                format!("{sibling_slug}.md"),
                "{renamed_to:?}"
            );
            assert!(
                placed["1001"].path.contains('~'),
                "{renamed_to:?}: {}",
                placed["1001"].path
            );
        }
    }

    /// A rename with no sibling in the way still moves the file.
    #[test]
    fn a_server_rename_moves_the_file() {
        let placed = plan_from_records(
            &[remote("1001", "Roadmap"), remote("1002", "Other")],
            &[
                base("1001", "Planning", "Planning"),
                base("1002", "Other", "Other"),
            ],
        );
        assert_eq!(placed["1001"].path, "Roadmap.md");
    }

    /// A new page whose name a tracked sibling already has on disk is the
    /// one told apart, even when it sorts first.
    #[test]
    fn a_new_page_never_takes_a_tracked_siblings_file() {
        let mut first = remote("1001", "nul-page");
        first.position = Some(1);
        let mut second = remote("1002", "nul");
        second.position = Some(2);
        let placed = plan_from_records(&[first, second], &[base("1002", "nul", "nul-page")]);
        assert_eq!(placed["1002"].path, "nul-page.md");
        assert!(placed["1001"].path.contains('~'), "{}", placed["1001"].path);
    }

    #[test]
    fn relative_links_between_pages() {
        assert_eq!(
            relative_link("Handbook/Onboarding.md", "Handbook/Policies.md"),
            "Policies.md"
        );
        assert_eq!(
            relative_link("Handbook/Onboarding.md", "Index.md"),
            "../Index.md"
        );
        assert_eq!(
            relative_link("Index.md", "Handbook/Onboarding.md"),
            "Handbook/Onboarding.md"
        );
        assert_eq!(
            relative_link("A/B/Deep.md", "A/C/Other.md"),
            "../C/Other.md"
        );
        assert_eq!(relative_link("Page.md", "Page.md"), "Page.md");
    }

    #[test]
    fn sidecar_paths_follow_the_page_file() {
        assert_eq!(
            sidecar_for("Handbook/Onboarding.md"),
            "Handbook/.Onboarding"
        );
        assert_eq!(sidecar_for("Onboarding.md"), ".Onboarding");
        assert_eq!(sidecar_ref("Handbook/Onboarding.md"), ".Onboarding");
        assert_eq!(
            storage_file_for("Handbook/Onboarding.md"),
            "Handbook/.Onboarding/storage.xml"
        );
        assert_eq!(storage_file_for("Onboarding.md"), ".Onboarding/storage.xml");
        assert_eq!(
            children_dir("Handbook/Onboarding.md"),
            "Handbook/Onboarding"
        );
    }
}
