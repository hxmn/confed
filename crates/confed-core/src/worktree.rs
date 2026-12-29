//! Scanning the working tree and deriving each page's sync status.
//!
//! A status compares three things confed already has: the working file, the base in
//! `.state.db`, and what the last fetch saw. Nothing here touches the network.

use crate::error::Result;
use crate::frontmatter::{self, Frontmatter, Managed, MarkdownFile, Tampering};
use crate::state::{PageRecord, RemotePage, SyncState};
use crate::workspace::Workspace;
use std::collections::{BTreeMap, HashMap, HashSet};
use walkdir::WalkDir;

/// Generated files that live in a workspace but are not pages.
pub const NON_PAGE_FILES: &[&str] = &["CLAUDE.md", "AGENTS.md"];

/// Where a page stands relative to base and remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageState {
    /// Local matches base, base matches remote.
    Unchanged,
    /// Edited locally; the remote has not moved.
    Modified,
    /// The remote moved ahead; no local edits. `pull` fast-forwards.
    Behind,
    /// Both sides moved. Needs a merge.
    Diverged,
    /// A file with no `page_id`: `push` will create it.
    LocalNew,
    /// A page `fetch` found that has no local file yet.
    RemoteNew,
    /// The file is gone but confed has a base record for it.
    LocalDeleted,
    /// The page was deleted or trashed on the server.
    RemoteDeleted,
    /// A merge left conflict markers; `push` refuses until resolved.
    Conflicted,
    /// The file names a page confed has no record of — usually a rebuilt
    /// `.state.db`. `fetch` repairs it.
    Untracked,
}

impl PageState {
    /// The stable name of the state, as `--json` prints it (`local_new`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            PageState::Unchanged => "unchanged",
            PageState::Modified => "modified",
            PageState::Behind => "behind",
            PageState::Diverged => "diverged",
            PageState::LocalNew => "local_new",
            PageState::RemoteNew => "remote_new",
            PageState::LocalDeleted => "local_deleted",
            PageState::RemoteDeleted => "remote_deleted",
            PageState::Conflicted => "conflicted",
            PageState::Untracked => "untracked",
        }
    }

    /// Single-letter code for `status --short`.
    #[must_use]
    pub fn short_code(self) -> char {
        match self {
            PageState::Unchanged => ' ',
            PageState::Modified => 'M',
            PageState::Behind => 'B',
            PageState::Diverged => 'V',
            PageState::LocalNew => 'A',
            PageState::RemoteNew => 'R',
            PageState::LocalDeleted => 'D',
            PageState::RemoteDeleted => 'X',
            PageState::Conflicted => 'C',
            PageState::Untracked => '?',
        }
    }

    /// True when `push` has something to send.
    #[must_use]
    pub fn has_local_work(self) -> bool {
        matches!(
            self,
            PageState::Modified
                | PageState::LocalNew
                | PageState::LocalDeleted
                | PageState::Diverged
        )
    }

    /// True when `pull` has something to write.
    #[must_use]
    pub fn has_remote_work(self) -> bool {
        matches!(
            self,
            PageState::Behind
                | PageState::RemoteNew
                | PageState::RemoteDeleted
                | PageState::Diverged
        )
    }
}

/// Which writable fields differ from the base record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FieldChanges {
    /// The page was renamed.
    pub title: bool,
    /// The set of labels differs.
    pub labels: bool,
    /// The page was given another parent.
    pub parent: bool,
}

impl FieldChanges {
    /// Whether anything differs.
    #[must_use]
    pub fn any(self) -> bool {
        self.title || self.labels || self.parent
    }
}

/// Where one page stands, and why.
#[derive(Clone, Debug)]
pub struct PageStanding {
    /// The page's id on the server, `None` for a new page.
    pub page_id: Option<String>,
    /// The Markdown file's path relative to the workspace root. For a page with no file
    /// yet, the path pull will give it.
    pub path: String,
    /// The title: the file's where there is one, the server's otherwise.
    pub title: String,
    /// The state that follows from everything below.
    pub state: PageState,
    /// The version the file came from, `None` without a base record.
    pub base_version: Option<u32>,
    /// The version fetch last saw, `None` when it never saw the page.
    pub remote_version: Option<u32>,
    /// Whether the content differs from the base; true for a file with no base.
    pub local_dirty: bool,
    /// Whether the server has a newer version, or other labels.
    pub remote_ahead: bool,
    /// The writable fields that differ from the base.
    pub field_changes: FieldChanges,
    /// Set when the file moved since the last sync (base recorded another path).
    pub moved_from: Option<String>,
    /// Hand edits to the tool-managed `confed:` block.
    pub tampering: Vec<Tampering>,
    /// Inline comments drafted in the body as `new` marks, waiting for a push.
    pub comment_drafts: usize,
}

impl PageStanding {
    /// Whether nothing is to be done and nothing was tampered with.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.state == PageState::Unchanged && self.tampering.is_empty()
    }
}

/// Everything a scan found.
#[derive(Clone, Debug, Default)]
pub struct Scan {
    /// The status of every page, ordered by path, pages with no file yet last.
    pub pages: Vec<PageStanding>,
    /// `.md` files that are not confed pages (no frontmatter).
    pub untracked_files: Vec<String>,
    /// Files that could not be parsed, with the reason.
    pub unreadable: Vec<(String, String)>,
}

impl Scan {
    /// Whether every page is clean and every file could be read.
    pub fn is_clean(&self) -> bool {
        self.pages.iter().all(PageStanding::is_clean) && self.unreadable.is_empty()
    }

    /// The pages in one state.
    pub fn by_state(&self, state: PageState) -> impl Iterator<Item = &PageStanding> {
        self.pages.iter().filter(move |p| p.state == state)
    }

    /// The pages with a merge conflict to resolve.
    pub fn conflicted(&self) -> impl Iterator<Item = &PageStanding> {
        self.by_state(PageState::Conflicted)
    }

    /// The status of the page with this id.
    #[must_use]
    pub fn find(&self, page_id: &str) -> Option<&PageStanding> {
        self.pages
            .iter()
            .find(|p| p.page_id.as_deref() == Some(page_id))
    }

    /// The status of the page at this path, relative to the workspace root.
    #[must_use]
    pub fn find_path(&self, path: &str) -> Option<&PageStanding> {
        self.pages.iter().find(|p| p.path == path)
    }
}

/// One parsed working file.
#[derive(Clone, Debug)]
pub struct LocalFile {
    /// Its path relative to the workspace root.
    pub path: String,
    /// What is in it.
    pub file: MarkdownFile,
    /// [`MarkdownFile::content_hash`] of `file`.
    pub content_hash: String,
}

/// Read every page file in the workspace, ordered by path. The [`Scan`] returned beside
/// them has no statuses yet, only the files that are not pages or could not be read.
///
/// # Errors
///
/// Fails for no file: one that cannot be read or parsed is listed in the scan.
pub fn read_working_files(ws: &Workspace) -> Result<(Vec<LocalFile>, Scan)> {
    let mut files = Vec::new();
    let mut scan = Scan::default();

    for entry in WalkDir::new(ws.root())
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            e.depth() == 0 || !name.starts_with('.')
        })
        .filter_map(std::result::Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let Some(relative) = ws.relative(path) else {
            continue;
        };
        if NON_PAGE_FILES.contains(&relative.as_str()) {
            continue;
        }

        let content = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) => {
                scan.unreadable.push((relative, e.to_string()));
                continue;
            }
        };
        if frontmatter::split(&content).is_none() {
            scan.untracked_files.push(relative);
            continue;
        }
        match frontmatter::parse(&content, &relative) {
            Ok(file) => {
                let content_hash = file.content_hash();
                files.push(LocalFile {
                    path: relative,
                    file,
                    content_hash,
                });
            }
            Err(e) => scan.unreadable.push((relative, e.full_message())),
        }
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));
    scan.untracked_files.sort();
    scan.unreadable.sort();
    Ok((files, scan))
}

/// Whether two sets of labels are the same, whatever their order and case.
#[must_use]
pub fn same_labels(a: &[String], b: &[String]) -> bool {
    let norm = |labels: &[String]| -> std::collections::BTreeSet<String> {
        labels.iter().map(|l| l.trim().to_lowercase()).collect()
    };
    norm(a) == norm(b)
}

/// Derive the status of every page from working files, base records, and the
/// last fetched remote state.
pub fn compute_status(
    files: &[LocalFile],
    base: &[PageRecord],
    remote: &[RemotePage],
) -> Vec<PageStanding> {
    let base_by_id: HashMap<&str, &PageRecord> =
        base.iter().map(|p| (p.page_id.as_str(), p)).collect();
    let remote_by_id: HashMap<&str, &RemotePage> =
        remote.iter().map(|p| (p.page_id.as_str(), p)).collect();

    let mut out: BTreeMap<String, PageStanding> = BTreeMap::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    for local in files {
        let page_id = local.file.frontmatter.page_id();
        let remote_record = page_id.and_then(|id| remote_by_id.get(id).copied());
        seen_ids.extend(page_id.map(str::to_string));
        let status = match page_id.and_then(|id| base_by_id.get(id).copied()) {
            Some(record) => tracked_status(local, record, remote_record),
            None => untracked_status(local, remote_record),
        };
        out.insert(local.path.clone(), status);
    }

    for record in base {
        if seen_ids.contains(&record.page_id) {
            continue;
        }
        // the `page_id` was edited by hand: a deletion would remove the real page (ADR-0021#d71)
        if let Some(found) = out.get_mut(&record.local_path) {
            let named = found.page_id.clone().unwrap_or_default();
            found.tampering.push(frontmatter::Tampering {
                field: "page_id",
                expected: record.page_id.clone(),
                found: named,
            });
            found.page_id = Some(record.page_id.clone());
            found.state = PageState::Modified;
            found.base_version = Some(record.version);
            continue;
        }
        let remote_record = remote_by_id.get(record.page_id.as_str()).copied();
        out.insert(
            record.local_path.clone(),
            missing_status(record, remote_record),
        );
    }

    let planned = crate::paths::plan_from_records(remote, base);
    for record in remote {
        // a page some file names is that file's, not a second one (ADR-0021#d72)
        if record.deleted
            || base_by_id.contains_key(record.page_id.as_str())
            || seen_ids.contains(&record.page_id)
        {
            continue;
        }
        let key = format!("\u{10ffff}remote:{}", record.page_id);
        out.insert(
            key,
            PageStanding {
                page_id: Some(record.page_id.clone()),
                path: planned
                    .get(&record.page_id)
                    .map(|p| p.path.clone())
                    .unwrap_or_default(),
                title: record.title.clone(),
                state: PageState::RemoteNew,
                base_version: None,
                remote_version: Some(record.version),
                local_dirty: false,
                remote_ahead: true,
                field_changes: FieldChanges::default(),
                moved_from: None,
                tampering: Vec::new(),
                comment_drafts: 0,
            },
        );
    }

    out.into_values().collect()
}

fn untracked_status(local: &LocalFile, remote: Option<&RemotePage>) -> PageStanding {
    let fm = &local.file.frontmatter;
    PageStanding {
        page_id: fm.page_id().map(str::to_string),
        path: local.path.clone(),
        title: fm.title.clone(),
        state: if fm.is_new() {
            PageState::LocalNew
        } else {
            PageState::Untracked
        },
        base_version: None,
        remote_version: remote.map(|r| r.version),
        local_dirty: true,
        remote_ahead: remote.is_some(),
        field_changes: FieldChanges::default(),
        moved_from: None,
        tampering: Vec::new(),
        comment_drafts: local.file.drafts().count(),
    }
}

fn tracked_status(
    local: &LocalFile,
    base: &PageRecord,
    remote: Option<&RemotePage>,
) -> PageStanding {
    let local_dirty =
        local.content_hash != base.markdown_hash && !local.file.matches_hash(&base.markdown_hash);
    // labels change on the server without a new version of the page (SPEC-0002#s28)
    let remote_ahead = remote.is_some_and(|r| {
        !r.deleted
            && (r.version > base.version
                || (r.version == base.version && !same_labels(&r.labels, &base.labels)))
    });

    let state = if base.sync_state == SyncState::Conflicted {
        PageState::Conflicted
    } else if remote.is_some_and(|r| r.deleted) {
        PageState::RemoteDeleted
    } else {
        match (local_dirty, remote_ahead) {
            (false, false) => PageState::Unchanged,
            (true, false) => PageState::Modified,
            (false, true) => PageState::Behind,
            (true, true) => PageState::Diverged,
        }
    };

    let fm = &local.file.frontmatter;
    PageStanding {
        page_id: Some(base.page_id.clone()),
        path: local.path.clone(),
        title: fm.title.clone(),
        state,
        base_version: Some(base.version),
        remote_version: remote.map(|r| r.version),
        local_dirty,
        remote_ahead,
        field_changes: field_changes(fm, base),
        moved_from: (base.local_path != local.path).then(|| base.local_path.clone()),
        tampering: fm
            .managed
            .as_ref()
            .map(|managed| tampering(managed, base))
            .unwrap_or_default(),
        comment_drafts: local.file.drafts().count(),
    }
}

fn field_changes(fm: &Frontmatter, base: &PageRecord) -> FieldChanges {
    let mut base_labels = base.labels.clone();
    base_labels.sort();
    let mut local_labels = fm.labels.clone();
    local_labels.sort();
    local_labels.dedup();
    FieldChanges {
        title: fm.title != base.title,
        labels: local_labels != base_labels,
        parent: fm.parent_id != base.parent_id,
    }
}

fn tampering(managed: &Managed, base: &PageRecord) -> Vec<Tampering> {
    let expected = Managed {
        schema: managed.schema.min(frontmatter::SCHEMA_VERSION),
        page_id: base.page_id.clone(),
        space_key: managed.space_key.clone(),
        version: base.version,
        status: base.status.clone(),
        position: base.position,
        created: base.created_at.clone(),
        updated: base.updated_at.clone(),
        author: base.author.clone(),
        attachments: managed.attachments.clone(),
    };
    frontmatter::detect_tampering(managed, &expected)
}

fn missing_status(base: &PageRecord, remote: Option<&RemotePage>) -> PageStanding {
    let gone = remote.is_some_and(|r| r.deleted);
    PageStanding {
        page_id: Some(base.page_id.clone()),
        path: base.local_path.clone(),
        title: base.title.clone(),
        state: if gone {
            PageState::RemoteDeleted
        } else {
            PageState::LocalDeleted
        },
        base_version: Some(base.version),
        remote_version: remote.map(|r| r.version),
        // gone on both sides, there is no local work left to lose (ADR-0021#d73)
        local_dirty: !gone,
        remote_ahead: remote.is_some_and(|r| r.version > base.version),
        field_changes: FieldChanges::default(),
        moved_from: None,
        tampering: Vec::new(),
        comment_drafts: 0,
    }
}

/// Scan the workspace: read its files and work out the status of every page.
///
/// # Errors
///
/// Fails when the state database cannot be read.
pub fn scan(ws: &Workspace) -> Result<Scan> {
    let (files, mut scan) = read_working_files(ws)?;
    scan.pages = compute_status(
        &files,
        &ws.state().all_pages_meta()?,
        &ws.state().all_remote_meta()?,
    );
    Ok(scan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::now;

    fn base_record(id: &str, version: u32, markdown_hash: &str) -> PageRecord {
        PageRecord {
            page_id: id.into(),
            title: "Onboarding".into(),
            slug: "Onboarding".into(),
            local_path: "Onboarding.md".into(),
            parent_id: None,
            position: None,
            version,
            status: "current".into(),
            labels: vec!["hr".into()],
            author: None,
            created_at: None,
            updated_at: None,
            storage_body: "<p>base</p>".into(),
            storage_hash: "sh".into(),
            markdown_hash: markdown_hash.into(),
            block_map: None,
            sync_state: SyncState::Clean,
            synced_at: now(),
            render_key: String::new(),
        }
    }

    fn remote_record(id: &str, version: u32, deleted: bool) -> RemotePage {
        RemotePage {
            page_id: id.into(),
            title: "Onboarding".into(),
            parent_id: None,
            position: None,
            version,
            status: "current".into(),
            labels: vec!["hr".into()],
            author: None,
            created_at: None,
            updated_at: None,
            storage_body: None,
            storage_hash: None,
            fetched_at: now(),
            deleted,
        }
    }

    fn local_file(path: &str, page_id: Option<&str>, version: u32, body: &str) -> LocalFile {
        let managed = page_id.map(|id| {
            let mut m = Managed::new(id, "DOCS", version);
            m.status = "current".into();
            m
        });
        let file = MarkdownFile::new(
            Frontmatter {
                title: "Onboarding".into(),
                labels: vec!["hr".into()],
                parent_id: None,
                managed,
                extra: serde_norway::Mapping::default(),
            },
            body,
        );
        let content_hash = file.content_hash();
        LocalFile {
            path: path.into(),
            file,
            content_hash,
        }
    }

    #[test]
    fn the_four_core_states_follow_from_dirty_and_ahead() {
        let clean = local_file("Onboarding.md", Some("1"), 7, "body\n");
        let dirty = local_file("Onboarding.md", Some("1"), 7, "edited body\n");

        let cases = [
            (&clean, 7u32, PageState::Unchanged),
            (&dirty, 7, PageState::Modified),
            (&clean, 9, PageState::Behind),
            (&dirty, 9, PageState::Diverged),
        ];
        for (file, remote_version, expected) in cases {
            let base = base_record("1", 7, &clean.content_hash);
            let status = compute_status(
                std::slice::from_ref(file),
                &[base],
                &[remote_record("1", remote_version, false)],
            );
            assert_eq!(status[0].state, expected, "remote v{remote_version}");
        }
    }

    #[test]
    fn a_file_without_a_page_id_is_a_new_page() {
        let file = local_file("Draft.md", None, 0, "body\n");
        let status = compute_status(&[file], &[], &[]);
        assert_eq!(status[0].state, PageState::LocalNew);
        assert_eq!(status[0].page_id, None);
        assert!(status[0].state.has_local_work());
    }

    #[test]
    fn a_missing_file_is_a_local_deletion() {
        let base = base_record("1", 7, "hash");
        let status = compute_status(&[], &[base], &[remote_record("1", 7, false)]);
        assert_eq!(status[0].state, PageState::LocalDeleted);
        assert_eq!(status[0].path, "Onboarding.md");
    }

    #[test]
    fn a_page_only_on_the_server_is_remote_new() {
        let status = compute_status(&[], &[], &[remote_record("1", 3, false)]);
        assert_eq!(status[0].state, PageState::RemoteNew);
        assert!(status[0].state.has_remote_work());
    }

    #[test]
    fn remote_deletion_wins_over_local_edits_so_pull_can_warn() {
        let dirty = local_file("Onboarding.md", Some("1"), 7, "edited\n");
        let clean = local_file("Onboarding.md", Some("1"), 7, "body\n");
        let base = base_record("1", 7, &clean.content_hash);
        let status = compute_status(&[dirty], &[base], &[remote_record("1", 7, true)]);
        assert_eq!(status[0].state, PageState::RemoteDeleted);
    }

    #[test]
    fn a_conflicted_page_stays_conflicted_regardless_of_hashes() {
        let file = local_file("Onboarding.md", Some("1"), 7, "body\n");
        let mut base = base_record("1", 7, &file.content_hash);
        base.sync_state = SyncState::Conflicted;
        let status = compute_status(&[file], &[base], &[remote_record("1", 7, false)]);
        assert_eq!(status[0].state, PageState::Conflicted);
    }

    #[test]
    fn a_page_id_with_no_base_record_is_untracked_not_new() {
        let file = local_file("Onboarding.md", Some("1"), 7, "body\n");
        let status = compute_status(&[file], &[], &[]);
        assert_eq!(status[0].state, PageState::Untracked);
        assert_eq!(status[0].page_id.as_deref(), Some("1"));
    }

    #[test]
    fn frontmatter_field_changes_are_reported_separately_from_the_body() {
        let mut file = local_file("Onboarding.md", Some("1"), 7, "body\n");
        let base = base_record("1", 7, &file.content_hash);

        file.file.frontmatter.title = "Renamed".into();
        file.file.frontmatter.labels = vec!["hr".into(), "new".into()];
        file.file.frontmatter.parent_id = Some("42".into());
        file.content_hash = file.file.content_hash();

        let status = compute_status(&[file], &[base], &[]);
        let changes = status[0].field_changes;
        assert!(changes.title && changes.labels && changes.parent);
        assert!(changes.any());
    }

    #[test]
    fn reordering_labels_is_not_a_change() {
        let mut file = local_file("Onboarding.md", Some("1"), 7, "body\n");
        file.file.frontmatter.labels = vec!["b".into(), "a".into()];
        file.content_hash = file.file.content_hash();

        let mut base = base_record("1", 7, &file.content_hash);
        base.labels = vec!["a".into(), "b".into()];

        let status = compute_status(&[file], &[base], &[]);
        assert!(!status[0].field_changes.labels);
        assert_eq!(status[0].state, PageState::Unchanged);
    }

    #[test]
    fn a_renamed_file_is_tracked_by_page_id_not_path() {
        let file = local_file("Renamed.md", Some("1"), 7, "body\n");
        let base = base_record("1", 7, &file.content_hash);

        let status = compute_status(&[file], &[base], &[remote_record("1", 7, false)]);
        assert_eq!(status.len(), 1, "the page must not appear twice");
        assert_eq!(status[0].path, "Renamed.md");
        assert_eq!(status[0].moved_from.as_deref(), Some("Onboarding.md"));
    }

    #[test]
    fn edits_to_the_managed_block_are_detected() {
        let mut file = local_file("Onboarding.md", Some("1"), 7, "body\n");
        let base = base_record("1", 7, &file.content_hash);
        file.file.frontmatter.managed.as_mut().unwrap().version = 999;

        let status = compute_status(&[file], &[base], &[]);
        assert!(status[0].tampering.iter().any(|t| t.field == "version"));
        assert!(!status[0].is_clean());
    }

    #[test]
    fn scanning_skips_hidden_directories_and_generated_files() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::create(dir.path()).unwrap();

        std::fs::write(
            dir.path().join("Page.md"),
            "---\ntitle: Page\n---\n\nbody\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("CLAUDE.md"), "# agent contract\n").unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "# agent contract\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "not markdown\n").unwrap();
        std::fs::create_dir_all(dir.path().join(".Page")).unwrap();
        std::fs::write(dir.path().join(".Page/comments.md"), "---\ntitle: c\n---\n").unwrap();

        let (files, scan) = read_working_files(&ws).unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            ["Page.md"],
            "sidecars and generated docs are not pages"
        );
        assert_eq!(scan.untracked_files, [] as [String; 0]);
    }

    #[test]
    fn markdown_without_frontmatter_is_reported_untracked_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::create(dir.path()).unwrap();
        std::fs::write(dir.path().join("README.md"), "# just a readme\n").unwrap();
        std::fs::write(
            dir.path().join("Page.md"),
            "---\ntitle: Page\n---\n\nbody\n",
        )
        .unwrap();

        let (files, scan) = read_working_files(&ws).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(scan.untracked_files, ["README.md"]);
    }

    #[test]
    fn a_malformed_page_does_not_abort_the_whole_scan() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::create(dir.path()).unwrap();
        std::fs::write(dir.path().join("Bad.md"), "---\nlabels: []\n---\nbody\n").unwrap();
        std::fs::write(
            dir.path().join("Good.md"),
            "---\ntitle: Good\n---\n\nbody\n",
        )
        .unwrap();

        let (files, scan) = read_working_files(&ws).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(scan.unreadable.len(), 1);
        assert!(scan.unreadable[0].0.contains("Bad.md"));
        assert!(!scan.is_clean());
    }

    #[test]
    fn statuses_come_back_sorted_by_path() {
        let files = vec![
            local_file("z.md", None, 0, "b\n"),
            local_file("a.md", None, 0, "b\n"),
            local_file("m.md", None, 0, "b\n"),
        ];
        let status = compute_status(&files, &[], &[]);
        let paths: Vec<&str> = status.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, ["a.md", "m.md", "z.md"]);
    }
}
