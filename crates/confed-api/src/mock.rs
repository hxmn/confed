//! A stateful in-memory Confluence, for the tests of the sync engine and the commands.

use crate::client::ConfluenceClient;
use crate::error::{ApiError, ApiResult};
use crate::types::{
    Attachment, AttachmentId, BodyFormat, Capabilities, Comment, CommentActivity, CommentId,
    CommentKind, ContentActivity, Flavor, InlineAnchor, MovePosition, NewPage, Page, PageId,
    PageStatus, PageSummary, PageUpdate, PageVersion, Position, Probe, SearchResult, Space,
    SpaceId, User, UserReference,
};
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug)]
struct MockPage {
    summary: PageSummary,
    body: String,
    history: Vec<PageVersion>,
    bodies: HashMap<u32, String>,
    deleted: bool,
}

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one switches a single fault of the server on"
)]
struct MockState {
    users: HashMap<String, User>,
    pages: HashMap<String, MockPage>,
    attachments: HashMap<String, (Attachment, Vec<u8>)>,
    comments: Vec<Comment>,
    comment_modified: HashMap<String, SystemTime>,
    comment_listings: Vec<String>,
    comment_search_down: bool,
    comment_search_overflows: bool,
    comment_listings_down: Vec<String>,
    pages_down: Vec<String>,
    updates_down: Vec<String>,
    skipped_in_listing: Vec<String>,
    attachment_modified: HashMap<String, SystemTime>,
    attachment_listings: Vec<String>,
    attachment_search_down: bool,
    attachment_listings_down: Vec<String>,
    downloads_down: Vec<String>,
    spaces: HashMap<String, Space>,
    move_refusal: Option<u16>,
    move_unsupported: bool,
    refactor_links_on_move: bool,
    refactor_silently: bool,
    refactor_into_destination: bool,
    move_lag: u32,
    pending_move: Option<(PendingMove, u32)>,
    restrictions: HashMap<String, Vec<String>>,
    denied: HashMap<String, Vec<String>>,
    lose_create_answers: bool,
    lose_comment_answers: bool,
    refuse_inline_comments: bool,
    drop_creates: bool,
    refuse_labels: bool,
    folders: HashMap<String, String>,
    folder_parents: HashMap<String, String>,
    calls: Vec<String>,
}

/// An in-memory Confluence that behaves like a server: versions count up, a stale update is a
/// conflict, and answers differ by flavor the way the real ones do.
pub struct MockClient {
    state: Arc<Mutex<MockState>>,
    capabilities: Capabilities,
    base_url: String,
    next_id: Arc<AtomicU64>,
    user: User,
    inline_bumps_version: Arc<AtomicBool>,
    reorder_parameters: Arc<AtomicBool>,
    hooks: Arc<Mutex<Vec<(String, Hook)>>>,
}

type Hook = Arc<dyn Fn() + Send + Sync>;

impl MockClient {
    /// A server of this flavor with one empty space, `DOCS`, and one account, `Test User`.
    #[must_use]
    pub fn new(flavor: Flavor) -> Self {
        let capabilities = match flavor {
            Flavor::Cloud => Capabilities::cloud(),
            Flavor::DataCenter => Capabilities::data_center(),
        };
        let mut state = MockState::default();
        state.spaces.insert(
            "DOCS".to_string(),
            Space {
                id: SpaceId {
                    key: "DOCS".into(),
                    numeric: Some("1001".into()),
                },
                name: "Documentation".into(),
                kind: Some("global".into()),
                homepage_id: None,
                status: Some("current".into()),
            },
        );
        let user = User {
            user_key: Some("ff8081".into()),
            account_id: Some("acc-1".into()),
            username: Some("tester".into()),
            display_name: "Test User".into(),
            email: Some("tester@example.com".into()),
        };
        state.users.insert("acc-1".into(), user.clone());
        Self {
            state: Arc::new(Mutex::new(state)),
            capabilities,
            base_url: match flavor {
                Flavor::Cloud => "https://mock.atlassian.net/wiki".into(),
                Flavor::DataCenter => "https://wiki.mock.test".into(),
            },
            next_id: Arc::new(AtomicU64::new(1000)),
            inline_bumps_version: Arc::new(AtomicBool::new(false)),
            reorder_parameters: Arc::new(AtomicBool::new(false)),
            hooks: Arc::default(),
            user,
        }
    }

    fn lock(&self) -> MutexGuard<'_, MockState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_hooks(&self) -> MutexGuard<'_, Vec<(String, Hook)>> {
        self.hooks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Cloud names an author by account id, Data Center by name (SPEC-0002#s10)
    fn writer(&self) -> String {
        match self.capabilities.flavor {
            Flavor::Cloud => self.user.account_id.clone().unwrap_or_default(),
            Flavor::DataCenter => self.user.display_name.clone(),
        }
    }

    /// Adds an inline comment by somebody else on the `occurrence`-th (from 0) `text` of a page, as
    /// from the browser. The page gets the marker, on Cloud without a new version.
    ///
    /// # Panics
    ///
    /// When there is no such page, or the text does not occur that often on it.
    #[expect(
        clippy::must_use_candidate,
        reason = "called for what it does to the server"
    )]
    pub fn remote_inline_comment(&self, page: &str, text: &str, occurrence: usize) -> CommentId {
        let id = CommentId::new(self.fresh_id());
        let marker = format!("marker-{}", id.0);
        let mut state = self.lock();
        let p = state
            .pages
            .get_mut(page)
            .expect("the test seeded this page");
        let (pos, _) = p
            .body
            .match_indices(text)
            .nth(occurrence)
            .expect("the page has this text");
        let wrapped = format!(
            r#"<ac:inline-comment-marker ac:ref="{marker}">{text}</ac:inline-comment-marker>"#
        );
        p.body.replace_range(pos..pos + text.len(), &wrapped);
        if self.capabilities.flavor == Flavor::DataCenter
            && self.inline_bumps_version.load(Ordering::SeqCst)
        {
            p.summary.version += 1;
            p.history.push(PageVersion {
                number: p.summary.version,
                author: Some("Alice Ng".into()),
                when: Some("2026-08-16T00:00:00Z".into()),
                message: None,
            });
        }
        let version = p.summary.version;
        let body = p.body.clone();
        p.bodies.insert(version, body);
        let comment = Comment {
            id: id.clone(),
            page_id: PageId::new(page),
            parent_comment_id: None,
            kind: CommentKind::Inline,
            author: Some("Alice Ng".into()),
            created_at: Some("2026-08-16T00:00:00Z".into()),
            body_storage: "<p>Is this right?</p>".into(),
            resolved: false,
            anchor: Some(InlineAnchor {
                text: text.to_string(),
                marker_ref: Some(marker),
                ..Default::default()
            }),
        };
        state
            .comment_modified
            .insert(id.0.clone(), SystemTime::now());
        state.comments.push(comment);
        id
    }

    /// Puts a page in a Cloud folder: it is listed with no parent page, and a page moved beside it
    /// joins the folder.
    ///
    /// # Panics
    ///
    /// When there is no such page.
    pub fn put_in_folder(&self, page: &str, folder: &str) {
        let mut state = self.lock();
        let p = state
            .pages
            .get_mut(page)
            .expect("the test seeded this page");
        p.summary.parent_id = None;
        p.summary.container_parent = Some("folder".into());
        p.summary.container_id = Some(folder.into());
        state.folders.insert(page.to_string(), folder.to_string());
    }

    /// Puts a folder under a page.
    pub fn seed_folder(&self, folder: &str, parent_page: &str) {
        let mut state = self.lock();
        state
            .folder_parents
            .insert(folder.to_string(), parent_page.to_string());
    }

    /// The folder a page sits in, if any.
    #[must_use]
    pub fn page_folder(&self, page: &str) -> Option<String> {
        self.lock().folders.get(page).cloned()
    }

    /// Which Confluence this mock behaves like.
    #[must_use]
    pub fn flavor(&self) -> Flavor {
        self.capabilities.flavor
    }

    /// Makes a Data Center inline comment save a new page version, as some releases do.
    pub fn inline_comments_bump_version(&self, bump: bool) {
        self.inline_bumps_version.store(bump, Ordering::SeqCst);
    }

    fn stored(&self, body: &str) -> String {
        let body = match self.capabilities.flavor {
            Flavor::Cloud => cloud_stored(body),
            Flavor::DataCenter => body.to_string(),
        };
        // Callers may hold the state lock, so this must not take it (ADR-0021#d40)
        if self.reorder_parameters.load(Ordering::SeqCst) {
            reverse_parameters(&body)
        } else {
            body
        }
    }

    /// Stores each macro's parameters in reverse order from now on, as Cloud was once seen to.
    pub fn reorder_macro_parameters(&self, reorder: bool) {
        self.reorder_parameters.store(reorder, Ordering::SeqCst);
    }

    fn fresh_id(&self) -> String {
        self.next_id.fetch_add(1, Ordering::SeqCst).to_string()
    }

    fn record(&self, call: impl Into<String>) {
        let call = call.into();
        self.lock().calls.push(call.clone());
        self.fire(&call);
    }

    /// Runs `hook` before each call whose name starts with `prefix`, such as `update_page:1001` or
    /// `list_attachments:1002`. For what must happen in the middle of an operation.
    pub fn on_call(&self, prefix: &str, hook: impl Fn() + Send + Sync + 'static) {
        self.lock_hooks().push((prefix.to_string(), Arc::new(hook)));
    }

    fn fire(&self, call: &str) {
        let hooks: Vec<Hook> = self
            .lock_hooks()
            .iter()
            .filter(|(prefix, _)| call.starts_with(prefix.as_str()))
            .map(|(_, hook)| hook.clone())
            .collect();
        for hook in hooks {
            hook();
        }
    }

    /// Every call made so far that writes, such as `update_page:1001`, in order.
    #[must_use]
    pub fn calls(&self) -> Vec<String> {
        self.lock().calls.clone()
    }

    /// The calls so far that changed the server, for a test that nothing was written.
    #[must_use]
    pub fn mutating_calls(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|c| {
                c.starts_with("create")
                    || c.starts_with("update")
                    || c.starts_with("delete")
                    || c.starts_with("move")
                    || c.starts_with("add")
                    || c.starts_with("remove")
                    || c.starts_with("upload")
                    || c.starts_with("resolve")
            })
            .collect()
    }

    /// Puts a page in `DOCS` without a call.
    #[expect(
        clippy::must_use_candidate,
        reason = "called for what it does to the server"
    )]
    pub fn seed_page(
        &self,
        id: &str,
        title: &str,
        parent: Option<&str>,
        body_storage: &str,
    ) -> PageId {
        self.seed_page_in("DOCS", id, title, parent, body_storage)
    }

    /// Adds a space beside `DOCS`, with its home page if it has one.
    pub fn seed_space(&self, key: &str, name: &str, kind: &str, homepage: Option<&str>) {
        let numeric = (2000 + self.lock().spaces.len()).to_string();
        self.lock().spaces.insert(
            key.to_string(),
            Space {
                id: SpaceId {
                    key: key.into(),
                    numeric: Some(numeric),
                },
                name: name.into(),
                kind: Some(kind.into()),
                homepage_id: homepage.map(PageId::new),
                status: Some("current".into()),
            },
        );
    }

    /// Archives a space, as an administrator does.
    pub fn archive_space(&self, key: &str) {
        if let Some(space) = self.lock().spaces.get_mut(key) {
            space.status = Some("archived".into());
        }
    }

    /// Makes a seeded page the home page of a space.
    pub fn set_homepage(&self, key: &str, page_id: &str) {
        let mut state = self.lock();
        if let Some(space) = state.spaces.get_mut(key) {
            space.homepage_id = Some(PageId::new(page_id));
        }
    }

    /// The key of the space a page is in now.
    #[must_use]
    pub fn page_space(&self, id: &str) -> Option<String> {
        self.lock()
            .pages
            .get(id)
            .map(|p| p.summary.space_key.clone())
    }

    /// The id of the page a page is under now.
    #[must_use]
    pub fn page_parent(&self, id: &str) -> Option<String> {
        let state = self.lock();
        state
            .pages
            .get(id)
            .and_then(|p| p.summary.parent_id.as_ref().map(|p| p.0.clone()))
    }

    /// Answers every move between spaces with this HTTP status, or moves again with `None`.
    pub fn refuse_moves(&self, status: Option<u16>) {
        self.lock().move_refusal = status;
    }

    /// Makes the server one without the move endpoint.
    pub fn without_move_endpoint(&self, missing: bool) {
        self.lock().move_unsupported = missing;
    }

    /// Makes a move between spaces fix the links around it without a new version, as Data Center
    /// 9.5.4 does.
    pub fn refactor_links_silently(&self, refactor: bool) {
        let mut state = self.lock();
        state.refactor_links_on_move = refactor;
        state.refactor_silently = refactor;
    }

    /// Sets who the listing says saved a page; on Cloud an account id.
    pub fn set_page_author(&self, id: &str, author: &str) {
        let mut state = self.lock();
        if let Some(page) = state.pages.get_mut(id) {
            page.summary.author = Some(author.into());
        }
    }

    /// Archives a page, as from the browser: the listing leaves it out, and reading it says
    /// `archived`.
    pub fn archive_page(&self, id: &str) {
        let mut state = self.lock();
        if let Some(page) = state.pages.get_mut(id) {
            page.summary.status = PageStatus::Archived;
        }
    }

    /// Refuses every new inline comment, as Cloud does for a selection it cannot find.
    pub fn refuse_inline_comments(&self, refuse: bool) {
        self.lock().refuse_inline_comments = refuse;
    }

    /// Makes a move between spaces give a moved page's links to pages left behind the destination's
    /// key, which leads nowhere.
    pub fn refactor_links_into_destination(&self, wrong: bool) {
        let mut state = self.lock();
        state.refactor_links_on_move = wrong;
        state.refactor_into_destination = wrong;
    }

    /// Makes a move take effect only after this many page reads.
    pub fn lag_moves(&self, reads: u32) {
        self.lock().move_lag = reads;
    }

    /// Makes a move between spaces fix the links around it, as a new version of each page it
    /// changes.
    pub fn refactor_links_on_move(&self, refactor: bool) {
        self.lock().refactor_links_on_move = refactor;
    }

    /// Restricts operations on a page to somebody.
    pub fn restrict_page(&self, id: &str, operations: &[&str]) {
        self.lock().restrictions.insert(
            id.to_string(),
            operations.iter().map(ToString::to_string).collect(),
        );
    }

    /// Takes an operation on one page away from the signed-in user.
    pub fn deny(&self, id: &str, operation: &str) {
        self.lock()
            .denied
            .entry(id.to_string())
            .or_default()
            .push(operation.to_string());
    }

    /// Puts a page in a space without a call.
    pub fn seed_page_in(
        &self,
        space: &str,
        id: &str,
        title: &str,
        parent: Option<&str>,
        body_storage: &str,
    ) -> PageId {
        let summary = PageSummary {
            id: PageId::new(id),
            title: title.to_string(),
            space_key: space.into(),
            parent_id: parent.map(PageId::new),
            position: None,
            version: 1,
            status: PageStatus::Current,
            labels: Some(vec![]),
            author: Some("Test User".into()),
            created_at: Some("2026-01-01T00:00:00Z".into()),
            updated_at: Some("2026-01-01T00:00:00Z".into()),
            container_parent: None,
            container_id: None,
        };
        let mut bodies = HashMap::new();
        bodies.insert(1, body_storage.to_string());
        let page = MockPage {
            summary,
            body: body_storage.to_string(),
            history: vec![PageVersion {
                number: 1,
                author: Some("Test User".into()),
                when: Some("2026-01-01T00:00:00Z".into()),
                message: Some("created".into()),
            }],
            bodies,
            deleted: false,
        };
        self.lock().pages.insert(id.to_string(), page);
        PageId::new(id)
    }

    /// Saves a new body as somebody else, and returns the new version.
    ///
    /// # Panics
    ///
    /// When there is no such page.
    #[expect(
        clippy::must_use_candidate,
        reason = "called for what it does to the server"
    )]
    pub fn remote_edit(&self, id: &str, new_body: &str) -> u32 {
        let mut state = self.lock();
        let page = state.pages.get_mut(id).expect("the test seeded this page");
        page.summary.version += 1;
        page.body = new_body.to_string();
        page.bodies
            .insert(page.summary.version, new_body.to_string());
        page.summary.updated_at = Some("2026-08-14T12:00:00Z".into());
        page.history.push(PageVersion {
            number: page.summary.version,
            author: Some("Alice Ng".into()),
            when: Some("2026-08-14T12:00:00Z".into()),
            message: Some("remote edit".into()),
        });
        page.summary.version
    }

    /// Adds a person who can be looked up by `id`, as a mention carries it.
    pub fn seed_user(&self, id: &str, username: &str, display_name: &str) {
        self.lock().users.insert(
            id.to_string(),
            User {
                user_key: Some(id.to_string()),
                account_id: Some(id.to_string()),
                username: Some(username.to_string()),
                display_name: display_name.to_string(),
                email: None,
            },
        );
    }

    /// Adds a comment by somebody else without a call. An inline one is on "first week checklist",
    /// which gets a marker when the page has that text.
    #[expect(
        clippy::must_use_candidate,
        reason = "called for what it does to the server"
    )]
    pub fn seed_comment(&self, page_id: &str, body_storage: &str, kind: CommentKind) -> CommentId {
        let id = CommentId::new(self.fresh_id());
        let mut state = self.lock();
        state
            .comment_modified
            .insert(id.0.clone(), SystemTime::now());
        if kind == CommentKind::Inline {
            if let Some(page) = state.pages.get_mut(page_id) {
                let text = "first week checklist";
                if page.body.contains(text) && !page.body.contains("ac:ref=\"marker-1\"") {
                    page.body = page.body.replacen(
                        text,
                        &format!(r#"<ac:inline-comment-marker ac:ref="marker-1">{text}</ac:inline-comment-marker>"#),
                        1,
                    );
                    let version = page.summary.version;
                    let body = page.body.clone();
                    page.bodies.insert(version, body);
                }
            }
        }
        state.comments.push(Comment {
            id: id.clone(),
            page_id: PageId::new(page_id),
            parent_comment_id: None,
            kind,
            author: Some("Alice Ng".into()),
            created_at: Some("2026-07-30T10:02:00Z".into()),
            body_storage: body_storage.to_string(),
            resolved: false,
            anchor: (kind == CommentKind::Inline).then(|| InlineAnchor {
                text: "first week checklist".into(),
                context_before: "during your ".into(),
                context_after: " and then".into(),
                marker_ref: Some("marker-1".into()),
                orphaned: false,
                ..Default::default()
            }),
        });
        id
    }

    /// Gives a seeded inline comment another selection and marker.
    ///
    /// # Panics
    ///
    /// When there is no such comment.
    pub fn set_comment_anchor(&self, id: &CommentId, text: &str, marker_ref: &str) {
        let mut state = self.lock();
        let comment = state
            .comments
            .iter_mut()
            .find(|c| c.id == *id)
            .expect("the test seeded this comment");
        comment.anchor = Some(InlineAnchor {
            text: text.into(),
            marker_ref: Some(marker_ref.into()),
            ..Default::default()
        });
    }

    /// Edits a comment as from the browser. The page's version does not change.
    ///
    /// # Panics
    ///
    /// When there is no such comment.
    pub fn edit_comment_directly(&self, id: &CommentId, body_storage: &str) {
        let mut state = self.lock();
        let comment = state
            .comments
            .iter_mut()
            .find(|c| c.id == *id)
            .expect("the test seeded this comment");
        comment.body_storage = body_storage.to_string();
        state
            .comment_modified
            .insert(id.0.clone(), SystemTime::now());
    }

    /// Deletes a comment and its replies as from the browser. No search finds a trace of it.
    pub fn delete_comment_directly(&self, id: &CommentId) {
        let mut state = self.lock();
        state
            .comments
            .retain(|c| c.id != *id && c.parent_comment_id.as_ref() != Some(id));
    }

    /// Lets `minutes` pass for every comment.
    pub fn age_comments(&self, minutes: u64) {
        let mut state = self.lock();
        for at in state.comment_modified.values_mut() {
            *at -= Duration::from_secs(minutes * 60);
        }
    }

    /// Makes the search for changed comments fail, or work again.
    pub fn break_comment_search(&self, down: bool) {
        self.lock().comment_search_down = down;
    }

    /// Makes the search for changed comments find more than it will list.
    pub fn overflow_comment_search(&self, overflows: bool) {
        self.lock().comment_search_overflows = overflows;
    }

    /// Stores new pages and fails the create with a network error, or answers normally again.
    pub fn lose_create_answers(&self, lose: bool) {
        self.lock().lose_create_answers = lose;
    }

    /// Stores new comments and fails the post with a network error, or answers normally again.
    pub fn lose_comment_answers(&self, lose: bool) {
        self.lock().lose_comment_answers = lose;
    }

    /// Refuses every label added, or accepts them again.
    pub fn refuse_labels(&self, refuse: bool) {
        self.lock().refuse_labels = refuse;
    }

    /// Fails every create with a network error before the page is stored, or creates normally
    /// again.
    pub fn drop_creates(&self, drop: bool) {
        self.lock().drop_creates = drop;
    }

    /// Makes listing one page's comments fail, or work again.
    pub fn break_comment_listing(&self, page_id: &str, down: bool) {
        let mut state = self.lock();
        state.comment_listings_down.retain(|p| p != page_id);
        if down {
            state.comment_listings_down.push(page_id.to_string());
        }
    }

    /// Makes fetching one page fail, or work again. The listing still names it.
    pub fn break_page_fetch(&self, page_id: &str, down: bool) {
        let mut state = self.lock();
        state.pages_down.retain(|p| p != page_id);
        if down {
            state.pages_down.push(page_id.to_string());
        }
    }

    fn title_taken(&self, space: &str, title: &str, except: Option<&str>) -> bool {
        let state = self.lock();
        state.pages.values().any(|p| {
            !p.deleted
                && p.summary.space_key == space
                && Some(p.summary.id.as_str()) != except
                && p.summary.title.eq_ignore_ascii_case(title)
        })
    }

    /// Refuses updates of a page with a 500, or accepts them again.
    pub fn break_update(&self, page_id: &str, down: bool) {
        let mut state = self.lock();
        state.updates_down.retain(|p| p != page_id);
        if down {
            state.updates_down.push(page_id.to_string());
        }
    }

    /// Leaves a page that exists out of the listing, as when the listing shifts between two of its
    /// requests.
    pub fn skip_in_listing(&self, page_id: &str, skipped: bool) {
        let mut state = self.lock();
        state.skipped_in_listing.retain(|p| p != page_id);
        if skipped {
            state.skipped_in_listing.push(page_id.to_string());
        }
    }

    /// Brings back a page deleted with [`Self::delete_page_directly`], at the same version with the
    /// same body.
    pub fn restore_page_directly(&self, id: &str) {
        let mut state = self.lock();
        if let Some(page) = state.pages.get_mut(id) {
            page.deleted = false;
            page.summary.status = PageStatus::Current;
        }
    }

    /// The page of every `list_comments` call so far, in order.
    #[must_use]
    pub fn comment_listings(&self) -> Vec<String> {
        self.lock().comment_listings.clone()
    }

    /// Attaches a file as from the browser. The page's version does not change. A name the page
    /// already has becomes a new version of that attachment.
    #[expect(
        clippy::must_use_candidate,
        reason = "called for what it does to the server"
    )]
    pub fn attach_directly(&self, page_id: &str, filename: &str, bytes: &[u8]) -> AttachmentId {
        let fresh = self.fresh_id();
        let mut state = self.lock();
        let existing = state
            .attachments
            .values()
            .find(|(a, _)| a.page_id.0 == page_id && a.filename == filename)
            .map(|(a, _)| (a.id.clone(), a.version));
        let (id, version) = match existing {
            Some((id, version)) => (id, version + 1),
            None => (AttachmentId::new(fresh), 1),
        };
        let attachment = Attachment {
            id: id.clone(),
            page_id: PageId::new(page_id),
            filename: filename.to_string(),
            media_type: Some("application/octet-stream".into()),
            file_size: Some(bytes.len() as u64),
            version,
            download_url: format!("/download/attachments/{page_id}/{filename}"),
        };
        state
            .attachment_modified
            .insert(id.0.clone(), SystemTime::now());
        state
            .attachments
            .insert(id.0.clone(), (attachment, bytes.to_vec()));
        id
    }

    /// Deletes an attachment as from the browser. No search finds a trace of it.
    pub fn delete_attachment_directly(&self, id: &AttachmentId) {
        let mut state = self.lock();
        state.attachments.remove(id.as_str());
        state.attachment_modified.remove(id.as_str());
    }

    /// Lets `minutes` pass for every attachment.
    pub fn age_attachments(&self, minutes: u64) {
        let mut state = self.lock();
        for at in state.attachment_modified.values_mut() {
            *at -= Duration::from_secs(minutes * 60);
        }
    }

    /// Makes the search for changed attachments fail, or work again.
    pub fn break_attachment_search(&self, down: bool) {
        self.lock().attachment_search_down = down;
    }

    /// Makes listing one page's attachments fail, or work again.
    pub fn break_attachment_listing(&self, page_id: &str, down: bool) {
        let mut state = self.lock();
        state.attachment_listings_down.retain(|p| p != page_id);
        if down {
            state.attachment_listings_down.push(page_id.to_string());
        }
    }

    /// Makes downloading every attachment of this name fail, or work again.
    pub fn break_download(&self, filename: &str, down: bool) {
        let mut state = self.lock();
        state.downloads_down.retain(|f| f != filename);
        if down {
            state.downloads_down.push(filename.to_string());
        }
    }

    /// The page of every `list_attachments` call so far, in order.
    #[must_use]
    pub fn attachment_listings(&self) -> Vec<String> {
        self.lock().attachment_listings.clone()
    }

    /// Resolves a comment as from the browser.
    pub fn resolve_seeded(&self, id: &CommentId) {
        let mut state = self.lock();
        if let Some(c) = state.comments.iter_mut().find(|c| c.id == *id) {
            c.resolved = true;
        }
    }

    /// The body of a page as the server has it.
    #[must_use]
    pub fn page_body(&self, id: &str) -> Option<String> {
        self.lock().pages.get(id).map(|p| p.body.clone())
    }

    /// The current version of a page.
    #[must_use]
    pub fn page_version(&self, id: &str) -> Option<u32> {
        self.lock().pages.get(id).map(|p| p.summary.version)
    }

    /// The title of a page.
    #[must_use]
    pub fn page_title(&self, id: &str) -> Option<String> {
        self.lock().pages.get(id).map(|p| p.summary.title.clone())
    }

    /// Renames a page as somebody else, and returns the new version.
    ///
    /// # Panics
    ///
    /// When there is no such page.
    #[expect(
        clippy::must_use_candidate,
        reason = "called for what it does to the server"
    )]
    pub fn rename_page(&self, id: &str, title: &str) -> u32 {
        let mut state = self.lock();
        let page = state.pages.get_mut(id).expect("the test seeded this page");
        page.summary.version += 1;
        page.summary.title = title.to_string();
        page.history.push(PageVersion {
            number: page.summary.version,
            author: Some("Alice Ng".into()),
            when: Some("2026-08-14T12:00:00Z".into()),
            message: Some("renamed".into()),
        });
        page.summary.version
    }

    /// Deletes a page as somebody else.
    pub fn delete_page_directly(&self, id: &str) {
        let mut state = self.lock();
        if let Some(page) = state.pages.get_mut(id) {
            page.deleted = true;
            page.summary.status = PageStatus::Trashed;
        }
    }

    /// Whether a page is there and not deleted.
    #[must_use]
    pub fn page_exists(&self, id: &str) -> bool {
        self.lock().pages.get(id).is_some_and(|p| !p.deleted)
    }
}

// Cloud was seen to store a macro's parameters in another order (SPEC-0002#s10)
fn reverse_parameters(body: &str) -> String {
    const OPEN: &str = "<ac:parameter ";
    const CLOSE: &str = "</ac:parameter>";
    let mut out = String::with_capacity(body.len());
    let mut run: Vec<&str> = Vec::new();
    for piece in body.split_inclusive(CLOSE) {
        let (before, parameter) = match piece.find(OPEN) {
            Some(at) if piece.ends_with(CLOSE) => piece.split_at(at),
            _ => (piece, ""),
        };
        if !before.is_empty() {
            out.extend(run.drain(..).rev());
            out.push_str(before);
        }
        if !parameter.is_empty() {
            run.push(parameter);
        }
    }
    out.extend(run.into_iter().rev());
    out
}

// Cloud keeps a page link by title and drops the id of one by id (SPEC-0002#s10)
fn cloud_stored(body: &str) -> String {
    const PAGE: &str = "<ri:page";
    let mut parts = body.split(PAGE);
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let (tag, after) = part.split_at(part.find('>').unwrap_or(part.len()));
        out.push_str(PAGE);
        out.push_str(&without_page_id(tag));
        out.push_str(after);
    }
    out
}

fn without_page_id(tag: &str) -> String {
    let mut parts = tag.split(" ri:content-id=\"");
    let mut kept = parts.next().unwrap_or_default().to_string();
    for part in parts {
        kept.push_str(part.split_once('"').map_or("", |(_, after)| after));
    }
    kept
}

// A link by title that resolved in the old space keeps resolving (SPEC-0003#s9)
fn refactor_links(
    state: &mut MockState,
    moved: &[String],
    titles: &[String],
    old_space: &str,
    new_space: &str,
) {
    let silently = state.refactor_silently;
    let left_behind_in = if state.refactor_into_destination {
        new_space.to_string()
    } else {
        old_space.to_string()
    };
    for page in state.pages.values_mut().filter(|p| !p.deleted) {
        let own = page.summary.space_key.clone();
        let was_moved = moved.contains(&page.summary.id.0);
        let mut body = page.body.clone();
        for title in titles {
            let bare = format!(r#"<ri:page ri:content-title="{title}""#);
            let in_old =
                format!(r#"<ri:page ri:space-key="{old_space}" ri:content-title="{title}""#);
            let in_new =
                format!(r#"<ri:page ri:space-key="{new_space}" ri:content-title="{title}""#);
            if !was_moved && own == old_space {
                body = body.replace(&bare, &in_new);
            }
            body = body.replace(&in_old, &in_new);
        }
        if was_moved {
            body = key_links_left_behind(&body, titles, &left_behind_in);
        }
        if body != page.body && silently {
            page.body.clone_from(&body);
            page.bodies.insert(page.summary.version, body);
        } else if body != page.body {
            page.summary.version += 1;
            page.body.clone_from(&body);
            page.bodies.insert(page.summary.version, body);
            page.history.push(PageVersion {
                number: page.summary.version,
                author: Some("Confluence".into()),
                when: Some("2026-08-16T00:00:00Z".into()),
                message: Some("links updated after a move".into()),
            });
        }
    }
}

fn key_links_left_behind(body: &str, moved_titles: &[String], space: &str) -> String {
    const BARE: &str = r#"<ri:page ri:content-title=""#;
    let keyed = format!(r#"<ri:page ri:space-key="{space}" ri:content-title=""#);
    let mut parts = body.split(BARE);
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let title = part.split('"').next().unwrap_or_default();
        let moved = moved_titles.iter().any(|t| t == title);
        out.push_str(if moved { BARE } else { &keyed });
        out.push_str(part);
    }
    out
}

struct PendingMove {
    root: String,
    moved: Vec<String>,
    new_parent: Option<String>,
    old_space: String,
    new_space: String,
}

fn apply_move(state: &mut MockState, pending: PendingMove) {
    let mut titles = Vec::new();
    for page_id in &pending.moved {
        if let Some(page) = state.pages.get_mut(page_id) {
            page.summary.space_key.clone_from(&pending.new_space);
            titles.push(page.summary.title.clone());
        }
    }
    if let Some(root) = state.pages.get_mut(&pending.root) {
        root.summary.parent_id = pending.new_parent.map(PageId::new);
    }
    if state.refactor_links_on_move && pending.old_space != pending.new_space {
        refactor_links(
            state,
            &pending.moved,
            &titles,
            &pending.old_space,
            &pending.new_space,
        );
    }
}

fn tick(state: &mut MockState) {
    if let Some((pending, reads)) = state.pending_move.take() {
        match reads.saturating_sub(1) {
            0 => apply_move(state, pending),
            left => state.pending_move = Some((pending, left)),
        }
    }
}

#[async_trait]
impl ConfluenceClient for MockClient {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn page_url(&self, page: &PageId, space_key: &str) -> String {
        match self.capabilities.flavor {
            Flavor::Cloud => format!("{}/spaces/{}/pages/{}", self.base_url, space_key, page),
            Flavor::DataCenter => {
                format!("{}/pages/viewpage.action?pageId={}", self.base_url, page)
            }
        }
    }

    async fn whoami(&self) -> ApiResult<User> {
        Ok(self.user.clone())
    }

    async fn lookup_user(&self, reference: &UserReference) -> ApiResult<User> {
        self.lock()
            .users
            .get(reference.value())
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("user {}", reference.value())))
    }

    fn user_profile_url(&self, user: &User) -> String {
        match self.capabilities.flavor {
            Flavor::Cloud => {
                format!(
                    "{}/people/{}",
                    self.base_url,
                    user.account_id.clone().unwrap_or_default()
                )
            }
            Flavor::DataCenter => {
                format!(
                    "{}/display/~{}",
                    self.base_url,
                    user.username.clone().unwrap_or_default()
                )
            }
        }
    }

    async fn get_space(&self, key: &str) -> ApiResult<Space> {
        self.lock()
            .spaces
            .get(key)
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("space {key}")))
    }

    async fn list_spaces(&self, _limit: Option<usize>) -> ApiResult<Vec<Space>> {
        let state = self.lock();
        let mut spaces: Vec<Space> = state
            .spaces
            .values()
            .filter(|s| s.status.as_deref() != Some("archived"))
            .cloned()
            .collect();
        spaces.sort_by(|a, b| a.id.key.cmp(&b.id.key));
        Ok(spaces)
    }

    async fn list_archived_spaces(&self) -> ApiResult<Vec<Space>> {
        let state = self.lock();
        Ok(state
            .spaces
            .values()
            .filter(|s| s.status.as_deref() == Some("archived"))
            .cloned()
            .collect())
    }

    async fn list_pages(&self, space: &SpaceId) -> ApiResult<Vec<PageSummary>> {
        let state = self.lock();
        let mut pages: Vec<_> = state
            .pages
            .values()
            .filter(|p| !p.deleted && p.summary.space_key == space.key)
            .filter(|p| p.summary.status != PageStatus::Archived)
            .filter(|p| !state.skipped_in_listing.contains(&p.summary.id.0))
            .map(|p| {
                let mut summary = p.summary.clone();
                // The Cloud listing carries no labels (SPEC-0002#s10)
                if self.capabilities.flavor == Flavor::Cloud {
                    summary.labels = None;
                }
                summary
            })
            .collect();
        pages.sort_by(|a, b| a.id.0.cmp(&b.id.0));
        Ok(pages)
    }

    async fn container_parent(&self, _kind: &str, id: &str) -> ApiResult<Option<(String, String)>> {
        let state = self.lock();
        Ok(state
            .folder_parents
            .get(id)
            .map(|page| ("page".to_string(), page.clone())))
    }

    async fn get_page(&self, id: &PageId, _body: BodyFormat) -> ApiResult<Page> {
        let mut state = self.lock();
        tick(&mut state);
        if state.pages_down.contains(&id.0) {
            return Err(ApiError::Server {
                status: 503,
                body: format!("page {id}"),
            });
        }
        let page = state
            .pages
            .get(id.as_str())
            .filter(|p| !p.deleted)
            .ok_or_else(|| ApiError::NotFound(format!("page {id}")))?;
        Ok(Page {
            summary: page.summary.clone(),
            body_storage: page.body.clone(),
        })
    }

    async fn create_page(&self, new: &NewPage) -> ApiResult<Page> {
        if self.lock().drop_creates {
            self.record(format!("create_page:{}", new.title));
            return Err(ApiError::network("POST rest/api/content: connection reset"));
        }
        self.record(format!("create_page:{}", new.title));
        if self.title_taken(&new.space.key, &new.title, None) {
            return Err(ApiError::from_status(
                400,
                format!("A page with this title already exists: {}", new.title),
                "POST rest/api/content",
            ));
        }
        let id = self.fresh_id();
        let summary = PageSummary {
            id: PageId::new(&id),
            title: new.title.clone(),
            space_key: new.space.key.clone(),
            parent_id: new.parent_id.clone(),
            position: None,
            version: 1,
            status: PageStatus::Current,
            labels: Some(new.labels.clone()),
            author: Some(self.writer()),
            created_at: Some("2026-08-16T00:00:00Z".into()),
            updated_at: Some("2026-08-16T00:00:00Z".into()),
            container_parent: None,
            container_id: None,
        };
        let stored = self.stored(&new.body_storage);
        let mut bodies = HashMap::new();
        bodies.insert(1, stored.clone());
        let page = MockPage {
            summary: summary.clone(),
            body: stored.clone(),
            history: vec![PageVersion {
                number: 1,
                author: Some(self.writer()),
                when: Some("2026-08-16T00:00:00Z".into()),
                message: None,
            }],
            bodies,
            deleted: false,
        };
        let mut state = self.lock();
        state.pages.insert(id, page);
        if state.lose_create_answers {
            return Err(ApiError::network(format!(
                "POST rest/api/content: HTTP 504 from a gateway in front of Confluence ({})",
                new.title
            )));
        }
        Ok(Page {
            summary,
            body_storage: stored,
        })
    }

    async fn update_page(&self, id: &PageId, update: &PageUpdate) -> ApiResult<Page> {
        self.record(format!("update_page:{id}"));
        let space = self.page_space(id.as_str()).unwrap_or_default();
        if self.title_taken(&space, &update.title, Some(id.as_str())) {
            return Err(ApiError::from_status(
                400,
                format!("A page with this title already exists: {}", update.title),
                &format!("PUT rest/api/content/{id}"),
            ));
        }
        let stored_body = update.body_storage.as_deref().map(|b| self.stored(b));
        let mut state = self.lock();
        if state.updates_down.contains(&id.0) {
            return Err(ApiError::Server {
                status: 500,
                body: format!("PUT content/{id}"),
            });
        }
        let page = state
            .pages
            .get_mut(id.as_str())
            .filter(|p| !p.deleted)
            .ok_or_else(|| ApiError::NotFound(format!("page {id}")))?;

        if update.version != page.summary.version + 1 {
            return Err(ApiError::Conflict(format!(
                "page {id}: expected version {}, got {}",
                page.summary.version + 1,
                update.version
            )));
        }
        page.summary.version = update.version;
        page.summary.title.clone_from(&update.title);
        if let Some(body) = &update.body_storage {
            page.body = stored_body.unwrap_or_else(|| body.clone());
        }
        if let Some(parent) = &update.parent_id {
            page.summary.parent_id = Some(parent.clone());
        }
        if let Some(status) = update.status {
            page.summary.status = status;
        }
        page.bodies.insert(page.summary.version, page.body.clone());
        page.summary.updated_at = Some("2026-08-16T00:00:00Z".into());
        page.history.push(PageVersion {
            number: page.summary.version,
            author: Some(self.writer()),
            when: Some("2026-08-16T00:00:00Z".into()),
            message: update.message.clone(),
        });
        Ok(Page {
            summary: page.summary.clone(),
            body_storage: page.body.clone(),
        })
    }

    async fn delete_page(&self, id: &PageId) -> ApiResult<()> {
        self.record(format!("delete_page:{id}"));
        let mut state = self.lock();
        let page = state
            .pages
            .get_mut(id.as_str())
            .ok_or_else(|| ApiError::NotFound(format!("page {id}")))?;
        page.deleted = true;
        page.summary.status = PageStatus::Trashed;
        Ok(())
    }

    async fn move_page(&self, id: &PageId, new_parent: &PageId, _pos: Position) -> ApiResult<()> {
        self.record(format!("move_page:{id}"));
        let mut state = self.lock();
        let page = state
            .pages
            .get_mut(id.as_str())
            .ok_or_else(|| ApiError::NotFound(format!("page {id}")))?;
        page.summary.parent_id = Some(new_parent.clone());
        Ok(())
    }

    async fn move_page_to(
        &self,
        id: &PageId,
        position: MovePosition,
        target: &PageId,
    ) -> ApiResult<()> {
        let mut state = self.lock();
        if state.move_unsupported {
            return Err(ApiError::unsupported(
                self.capabilities.flavor,
                "move a page",
            ));
        }
        if let Some(status) = state.move_refusal {
            let body = format!(r#"{{"statusCode":{status},"message":"refused"}}"#);
            return Err(ApiError::from_status(
                status,
                body,
                &format!("PUT move {id}"),
            ));
        }
        let live_space = |state: &MockState, id: &PageId| {
            let page = state.pages.get(id.as_str()).filter(|p| !p.deleted);
            page.map(|p| p.summary.space_key.clone())
                .ok_or_else(|| ApiError::NotFound(format!("page {id}")))
        };
        let old_space = live_space(&state, id)?;
        let new_space = live_space(&state, target)?;
        let parent_of = |state: &MockState, id: &str| {
            state
                .pages
                .get(id)
                .and_then(|p| p.summary.parent_id.as_ref().map(|p| p.0.clone()))
        };
        let mut cursor = Some(target.0.clone());
        while let Some(at) = cursor {
            if at == id.0 {
                return Err(ApiError::Server {
                    status: 400,
                    body: "a page cannot be moved under itself".into(),
                });
            }
            cursor = parent_of(&state, &at);
        }
        let new_parent = match position {
            MovePosition::Append => Some(target.0.clone()),
            MovePosition::Before | MovePosition::After => parent_of(&state, target.as_str()),
        };
        let mut moved = vec![id.0.clone()];
        let mut visited = 0;
        while let Some(parent) = moved.get(visited).cloned() {
            let children = state.pages.values().filter(|p| {
                p.summary.parent_id.as_ref().map(PageId::as_str) == Some(parent.as_str())
            });
            moved.extend(children.map(|p| p.summary.id.0.clone()));
            visited += 1;
        }
        state
            .calls
            .push(format!("move_page_to:{id}:{}:{target}", position.as_str()));
        let folder = match position {
            MovePosition::Append => None,
            MovePosition::Before | MovePosition::After => state.folders.get(&target.0).cloned(),
        };
        let container = folder.as_ref().map(|_| "folder".to_string());
        match folder {
            Some(folder) => state.folders.insert(id.0.clone(), folder),
            None => state.folders.remove(&id.0),
        };
        let container_id = state.folders.get(&id.0).cloned();
        if let Some(page) = state.pages.get_mut(id.as_str()) {
            page.summary.container_parent = container;
            page.summary.container_id = container_id;
        }
        let pending = PendingMove {
            root: id.0.clone(),
            moved,
            new_parent,
            old_space,
            new_space,
        };
        match state.move_lag {
            0 => apply_move(&mut state, pending),
            lag => state.pending_move = Some((pending, lag)),
        }
        Ok(())
    }

    async fn find_page_by_title(
        &self,
        space_key: &str,
        title: &str,
    ) -> ApiResult<Option<PageSummary>> {
        let mut state = self.lock();
        tick(&mut state);
        Ok(state
            .pages
            .values()
            .find(|p| !p.deleted && p.summary.space_key == space_key && p.summary.title == title)
            .map(|p| p.summary.clone()))
    }

    async fn probe_move(&self, _page: &PageId) -> ApiResult<Probe> {
        let state = self.lock();
        Ok(if state.move_unsupported {
            Probe::Unavailable
        } else {
            Probe::Available
        })
    }

    async fn page_restrictions(&self, id: &PageId) -> ApiResult<Vec<String>> {
        let state = self.lock();
        Ok(state
            .restrictions
            .get(id.as_str())
            .cloned()
            .unwrap_or_default())
    }

    async fn page_operations(&self, id: &PageId) -> ApiResult<Option<Vec<String>>> {
        let state = self.lock();
        let denied = state.denied.get(id.as_str()).cloned().unwrap_or_default();
        Ok(Some(
            ["create", "delete", "read", "update"]
                .iter()
                .filter(|op| !denied.iter().any(|d| d == *op))
                .map(ToString::to_string)
                .collect(),
        ))
    }

    async fn get_labels(&self, id: &PageId) -> ApiResult<Vec<String>> {
        let state = self.lock();
        Ok(state
            .pages
            .get(id.as_str())
            .and_then(|p| p.summary.labels.clone())
            .unwrap_or_default())
    }

    async fn add_label(&self, id: &PageId, label: &str) -> ApiResult<()> {
        self.record(format!("add_label:{id}:{label}"));
        let mut state = self.lock();
        if state.refuse_labels {
            return Err(ApiError::Forbidden(format!(
                "POST labels of {id}: HTTP 403"
            )));
        }
        let label = label.to_lowercase();
        if let Some(page) = state.pages.get_mut(id.as_str()) {
            let labels = page.summary.labels.get_or_insert_with(Vec::new);
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        Ok(())
    }

    async fn remove_label(&self, id: &PageId, label: &str) -> ApiResult<()> {
        self.record(format!("remove_label:{id}:{label}"));
        let mut state = self.lock();
        if let Some(page) = state.pages.get_mut(id.as_str()) {
            if let Some(labels) = page.summary.labels.as_mut() {
                labels.retain(|l| l != label);
            }
        }
        Ok(())
    }

    async fn list_attachments(&self, id: &PageId) -> ApiResult<Vec<Attachment>> {
        self.fire(&format!("list_attachments:{id}"));
        let mut state = self.lock();
        state.attachment_listings.push(id.0.clone());
        if state.attachment_listings_down.contains(&id.0) {
            return Err(ApiError::Server {
                status: 500,
                body: format!("attachments of {id}"),
            });
        }
        let mut out: Vec<_> = state
            .attachments
            .values()
            .filter(|(a, _)| a.page_id == *id)
            .map(|(a, _)| a.clone())
            .collect();
        out.sort_by(|a, b| a.filename.cmp(&b.filename));
        Ok(out)
    }

    async fn download_attachment(&self, attachment: &Attachment, dest: &Path) -> ApiResult<u64> {
        self.fire(&format!("download_attachment:{}", attachment.page_id));
        let bytes = {
            let state = self.lock();
            if state.downloads_down.contains(&attachment.filename) {
                let body = format!("download of {}", attachment.filename);
                return Err(ApiError::Server { status: 503, body });
            }
            state
                .attachments
                .get(attachment.id.as_str())
                .map(|(_, b)| b.clone())
                .ok_or_else(|| ApiError::NotFound(format!("attachment {}", attachment.id)))?
        };
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(dest, &bytes).await?;
        Ok(bytes.len() as u64)
    }

    async fn upload_attachment(
        &self,
        page: &PageId,
        file: &Path,
        existing: Option<&AttachmentId>,
    ) -> ApiResult<Attachment> {
        let bytes = tokio::fs::read(file).await?;
        let filename = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_string();
        self.record(format!("upload_attachment:{page}:{filename}"));
        let id = existing
            .cloned()
            .unwrap_or_else(|| AttachmentId::new(self.fresh_id()));
        let mut state = self.lock();
        let version = state
            .attachments
            .get(id.as_str())
            .map_or(1, |(a, _)| a.version + 1);
        let attachment = Attachment {
            id: id.clone(),
            page_id: page.clone(),
            filename: filename.clone(),
            media_type: Some(crate::http::media_type_for(&filename).into()),
            file_size: Some(bytes.len() as u64),
            version,
            download_url: format!("/download/attachments/{page}/{filename}"),
        };
        state
            .attachment_modified
            .insert(id.0.clone(), SystemTime::now());
        state.attachments.insert(id.0, (attachment.clone(), bytes));
        Ok(attachment)
    }

    async fn delete_attachment(&self, id: &AttachmentId) -> ApiResult<()> {
        self.record(format!("delete_attachment:{id}"));
        let mut state = self.lock();
        state.attachments.remove(id.as_str());
        state.attachment_modified.remove(id.as_str());
        Ok(())
    }

    async fn recent_attachment_activity(
        &self,
        _space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<ContentActivity> {
        let state = self.lock();
        if state.attachment_search_down {
            return Err(ApiError::Server {
                status: 503,
                body: "search is unavailable".into(),
            });
        }
        let since = SystemTime::now() - Duration::from_secs(minutes * 60);
        let mut pages: Vec<PageId> = Vec::new();
        for (attachment, _) in state.attachments.values() {
            let recent = state
                .attachment_modified
                .get(attachment.id.as_str())
                .is_some_and(|at| *at >= since);
            if recent && !pages.contains(&attachment.page_id) {
                pages.push(attachment.page_id.clone());
            }
        }
        pages.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(ContentActivity::Pages(pages))
    }

    async fn list_comments(&self, page: &PageId) -> ApiResult<Vec<Comment>> {
        let mut state = self.lock();
        state.comment_listings.push(page.0.clone());
        if state.comment_listings_down.contains(&page.0) {
            return Err(ApiError::Server {
                status: 500,
                body: format!("comments of {page}"),
            });
        }
        Ok(state
            .comments
            .iter()
            .filter(|c| c.page_id == *page)
            .cloned()
            .collect())
    }

    async fn recent_comment_activity(
        &self,
        _space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<CommentActivity> {
        let state = self.lock();
        if state.comment_search_down {
            return Err(ApiError::Server {
                status: 503,
                body: "search is unavailable".into(),
            });
        }
        if state.comment_search_overflows {
            return Ok(CommentActivity::Unbounded);
        }
        let since = SystemTime::now() - Duration::from_secs(minutes * 60);
        let mut pages: Vec<PageId> = Vec::new();
        for comment in &state.comments {
            let recent = state
                .comment_modified
                .get(comment.id.as_str())
                .is_some_and(|at| *at >= since);
            if recent && !pages.contains(&comment.page_id) {
                pages.push(comment.page_id.clone());
            }
        }
        Ok(CommentActivity::Pages(pages))
    }

    async fn add_footer_comment(
        &self,
        page: &PageId,
        body_storage: &str,
        reply_to: Option<&CommentId>,
    ) -> ApiResult<Comment> {
        self.record(format!("add_footer_comment:{page}"));
        let comment = Comment {
            id: CommentId::new(self.fresh_id()),
            page_id: page.clone(),
            parent_comment_id: reply_to.cloned(),
            kind: CommentKind::Footer,
            author: Some(self.writer()),
            created_at: Some("2026-08-16T00:00:00Z".into()),
            body_storage: self.stored(body_storage),
            resolved: false,
            anchor: None,
        };
        let mut state = self.lock();
        state
            .comment_modified
            .insert(comment.id.0.clone(), SystemTime::now());
        state.comments.push(comment.clone());
        if state.lose_comment_answers {
            return Err(ApiError::network(
                "POST comment: HTTP 504 from a gateway in front of Confluence",
            ));
        }
        Ok(comment)
    }

    async fn add_inline_comment(
        &self,
        page: &PageId,
        anchor: &InlineAnchor,
        body_storage: &str,
    ) -> ApiResult<Comment> {
        if !self.capabilities.inline_comment_create {
            return Err(ApiError::unsupported(
                self.capabilities.flavor,
                "create inline comment",
            ));
        }
        self.record(format!("add_inline_comment:{page}"));
        if self.lock().refuse_inline_comments {
            return Err(ApiError::Rejected(format!(
                "Confluence refused an inline comment on \"{}\" on page {page}",
                anchor.text
            )));
        }
        let id = CommentId::new(self.fresh_id());
        let marker = format!("marker-{}", id.0);
        let data_center = self.capabilities.flavor == Flavor::DataCenter;
        let bump = data_center && self.inline_bumps_version.load(Ordering::SeqCst);
        let mut state = self.lock();
        let mut anchor = anchor.clone();
        if let Some(p) = state.pages.get_mut(page.as_str()) {
            let wanted = anchor.match_index.unwrap_or(0);
            let count = p.body.matches(&anchor.text).count();
            // Data Center refuses a count of occurrences that is not its own (SPEC-0003#s9)
            if data_center && anchor.match_count.unwrap_or(1) != count {
                return Err(ApiError::Rejected(format!(
                    "create inline comment: HTTP 412: the text selection is wrong \
                     (\"{}\" occurs {count} time(s), request said {})",
                    anchor.text,
                    anchor.match_count.unwrap_or(1)
                )));
            }
            if let Some((pos, _)) = p.body.match_indices(&anchor.text).nth(wanted) {
                let wrapped = format!(
                    r#"<ac:inline-comment-marker ac:ref="{marker}">{}</ac:inline-comment-marker>"#,
                    anchor.text
                );
                p.body.replace_range(pos..pos + anchor.text.len(), &wrapped);
                if bump {
                    p.summary.version += 1;
                    p.history.push(PageVersion {
                        number: p.summary.version,
                        author: Some(self.writer()),
                        when: Some("2026-08-16T00:00:00Z".into()),
                        message: None,
                    });
                }
                p.bodies.insert(p.summary.version, p.body.clone());
                anchor.marker_ref = Some(marker);
            }
        }
        // Cloud's answer has the text and the marker, not the occurrence (SPEC-0002#s10)
        if !data_center {
            anchor = InlineAnchor {
                text: anchor.text.clone(),
                marker_ref: anchor.marker_ref.clone(),
                ..Default::default()
            };
        }
        let comment = Comment {
            id,
            page_id: page.clone(),
            parent_comment_id: None,
            kind: CommentKind::Inline,
            author: Some(self.writer()),
            created_at: Some("2026-08-16T00:00:00Z".into()),
            body_storage: self.stored(body_storage),
            resolved: false,
            anchor: Some(anchor),
        };
        state
            .comment_modified
            .insert(comment.id.0.clone(), SystemTime::now());
        state.comments.push(comment.clone());
        if state.lose_comment_answers {
            return Err(ApiError::network(
                "POST inline comment: HTTP 504 from a gateway in front of Confluence",
            ));
        }
        Ok(comment)
    }

    async fn add_inline_reply(
        &self,
        page: &PageId,
        parent: &CommentId,
        body_storage: &str,
    ) -> ApiResult<Comment> {
        self.record(format!("add_inline_reply:{page}"));
        let comment = Comment {
            id: CommentId::new(self.fresh_id()),
            page_id: page.clone(),
            parent_comment_id: Some(parent.clone()),
            kind: CommentKind::Inline,
            author: Some(self.writer()),
            created_at: Some("2026-08-16T00:00:00Z".into()),
            body_storage: self.stored(body_storage),
            resolved: false,
            anchor: None,
        };
        let mut state = self.lock();
        state
            .comment_modified
            .insert(comment.id.0.clone(), SystemTime::now());
        state.comments.push(comment.clone());
        Ok(comment)
    }

    async fn resolve_comment(&self, id: &CommentId) -> ApiResult<()> {
        if !self.capabilities.comment_resolve {
            return Err(ApiError::unsupported(
                self.capabilities.flavor,
                "resolve comment",
            ));
        }
        self.record(format!("resolve_comment:{id}"));
        let mut state = self.lock();
        if let Some(c) = state.comments.iter_mut().find(|c| c.id == *id) {
            c.resolved = true;
        }
        Ok(())
    }

    async fn update_comment(
        &self,
        id: &CommentId,
        _kind: CommentKind,
        body_storage: &str,
    ) -> ApiResult<()> {
        self.record(format!("update_comment:{id}"));
        let mut state = self.lock();
        let comment = state
            .comments
            .iter_mut()
            .find(|c| c.id == *id)
            .ok_or_else(|| ApiError::NotFound(format!("comment {id}")))?;
        comment.body_storage = self.stored(body_storage);
        state
            .comment_modified
            .insert(id.0.clone(), SystemTime::now());
        Ok(())
    }

    async fn delete_comment(&self, id: &CommentId, _kind: CommentKind) -> ApiResult<()> {
        self.record(format!("delete_comment:{id}"));
        let mut state = self.lock();
        let before = state.comments.len();
        // The replies go with their root, and the marker stays in the page (SPEC-0003#s9)
        state
            .comments
            .retain(|c| c.id != *id && c.parent_comment_id.as_ref() != Some(id));
        if state.comments.len() == before {
            return Err(ApiError::NotFound(format!("comment {id}")));
        }
        Ok(())
    }

    async fn search_users(&self, query: &str, limit: usize) -> ApiResult<Vec<User>> {
        let needle = query.to_lowercase();
        let state = self.lock();
        Ok(state
            .users
            .values()
            .filter(|u| u.display_name.to_lowercase().contains(&needle))
            .take(limit.max(1))
            .cloned()
            .collect())
    }

    async fn search_cql(&self, cql: &str, limit: usize) -> ApiResult<Vec<SearchResult>> {
        let needle = cql.to_ascii_lowercase();
        let by_text = needle.contains('~');
        let state = self.lock();
        let mut hits: Vec<_> = state
            .pages
            .values()
            .filter(|p| !p.deleted)
            .filter(|p| !by_text || needle.contains(&p.summary.title.to_ascii_lowercase()))
            .collect();
        if needle.contains("order by lastmodified desc") {
            hits.sort_by(|a, b| b.summary.updated_at.cmp(&a.summary.updated_at));
        }
        Ok(hits
            .into_iter()
            .take(limit)
            .map(|p| SearchResult {
                page_id: p.summary.id.clone(),
                title: p.summary.title.clone(),
                space_key: Some(p.summary.space_key.clone()),
                url: format!("{}/pages/{}", self.base_url, p.summary.id),
                excerpt: None,
                version: Some(p.summary.version),
                author: p.summary.author.clone(),
                when: p.summary.updated_at.clone(),
            })
            .collect())
    }

    async fn get_page_versions(&self, id: &PageId, limit: usize) -> ApiResult<Vec<PageVersion>> {
        let state = self.lock();
        let page = state
            .pages
            .get(id.as_str())
            .ok_or_else(|| ApiError::NotFound(format!("page {id}")))?;
        Ok(page.history.iter().rev().take(limit).cloned().collect())
    }

    async fn get_page_at_version(&self, id: &PageId, version: u32) -> ApiResult<Page> {
        let state = self.lock();
        let page = state
            .pages
            .get(id.as_str())
            .ok_or_else(|| ApiError::NotFound(format!("page {id}")))?;
        let body = page
            .bodies
            .get(&version)
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("page {id} version {version}")))?;
        let mut summary = page.summary.clone();
        summary.version = version;
        Ok(Page {
            summary,
            body_storage: body,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cloud_drops_the_id_of_a_page_link() {
        let by_id = r#"<p><ac:link><ri:page ri:content-id="1002" /></ac:link></p>"#;
        let by_title =
            r#"<p><ac:link><ri:page ri:space-key="ENG" ri:content-title="Notes" /></ac:link></p>"#;
        let cloud = MockClient::new(Flavor::Cloud);
        let id = cloud.seed_page("1001", "Page", None, "<p>hi</p>");
        let update = |body: &str| PageUpdate {
            title: "Page".into(),
            body_storage: Some(body.into()),
            version: 2,
            parent_id: None,
            status: None,
            message: None,
        };
        cloud.update_page(&id, &update(by_id)).await.unwrap();
        assert_eq!(
            cloud.page_body("1001").unwrap(),
            "<p><ac:link><ri:page /></ac:link></p>"
        );
        let c = cloud
            .add_footer_comment(&id, &format!("{by_id}{by_title}"), None)
            .await
            .unwrap();
        assert_eq!(
            c.body_storage,
            format!("<p><ac:link><ri:page /></ac:link></p>{by_title}")
        );

        let dc = MockClient::new(Flavor::DataCenter);
        let id = dc.seed_page("1001", "Page", None, "<p>hi</p>");
        dc.update_page(&id, &update(by_id)).await.unwrap();
        assert_eq!(dc.page_body("1001").unwrap(), by_id);
    }

    #[tokio::test]
    async fn stale_updates_are_rejected() {
        let mock = MockClient::new(Flavor::Cloud);
        let id = mock.seed_page("1001", "Page", None, "<p>hi</p>");
        mock.remote_edit("1001", "<p>changed</p>");

        let stale = PageUpdate {
            title: "Page".into(),
            body_storage: Some("<p>mine</p>".into()),
            version: 2,
            parent_id: None,
            status: None,
            message: None,
        };
        let err = mock.update_page(&id, &stale).await.unwrap_err();
        assert!(matches!(err, ApiError::Conflict(_)), "got {err:?}");

        let fresh = PageUpdate {
            version: 3,
            ..stale
        };
        assert_eq!(
            mock.update_page(&id, &fresh).await.unwrap().summary.version,
            3
        );
    }

    #[tokio::test]
    async fn data_center_inline_comments_add_a_version_and_check_the_count() {
        let mock = MockClient::new(Flavor::DataCenter);
        mock.inline_comments_bump_version(true);
        let id = mock.seed_page("1001", "Page", None, "<p>hi there, hi</p>");
        let anchor = |count| InlineAnchor {
            text: "hi".into(),
            match_index: Some(1),
            match_count: Some(count),
            ..Default::default()
        };
        let err = mock
            .add_inline_comment(&id, &anchor(1), "<p>note</p>")
            .await
            .unwrap_err();
        assert!(matches!(err, ApiError::Rejected(_)), "{err:?}");
        assert_eq!(mock.page_version("1001"), Some(1));

        let c = mock
            .add_inline_comment(&id, &anchor(2), "<p>note</p>")
            .await
            .unwrap();
        assert_eq!(
            mock.page_version("1001"),
            Some(2),
            "creating one saves a page version"
        );
        let marker = c.anchor.unwrap().marker_ref.unwrap();
        assert!(mock.page_body("1001").unwrap().ends_with(&format!(
            "hi there, <ac:inline-comment-marker ac:ref=\"{marker}\">hi</ac:inline-comment-marker></p>"
        )));
    }
}
