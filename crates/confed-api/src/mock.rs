//! A stateful in-memory Confluence, used by sync-engine and command tests.
//!
//! It behaves like a server rather than a fixture: versions increment, stale
//! updates are rejected with [`ApiError::Conflict`], and capability gaps follow
//! the configured flavor. The same scenario test can therefore run against both
//! flavors by flipping [`MockClient::new`]'s argument.

use crate::client::ConfluenceClient;
use crate::error::{ApiError, ApiResult};
use crate::types::*;
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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
struct MockState {
    /// People resolvable by the id a mention would carry.
    users: HashMap<String, User>,
    pages: HashMap<String, MockPage>,
    attachments: HashMap<String, (Attachment, Vec<u8>)>,
    comments: Vec<Comment>,
    /// When each comment was last added or edited, which is what a search by
    /// `lastmodified` goes by.
    comment_modified: HashMap<String, SystemTime>,
    /// Pages whose comments were listed, in order: reads are not `calls`.
    comment_listings: Vec<String>,
    /// Whether the comment search answers at all.
    comment_search_down: bool,
    /// Whether the comment search has more hits than it will list.
    comment_search_overflows: bool,
    /// Pages whose comments cannot be listed.
    comment_listings_down: Vec<String>,
    /// Pages whose body cannot be fetched.
    pages_down: Vec<String>,
    /// Pages whose next update is refused with a server error, as when one
    /// write of several fails part-way.
    updates_down: Vec<String>,
    /// Pages the listing skips although they exist, as a page list that
    /// shifted under its paginator would.
    skipped_in_listing: Vec<String>,
    /// When each attachment was added or last given a new version.
    attachment_modified: HashMap<String, SystemTime>,
    /// Pages whose attachments were listed, in order.
    attachment_listings: Vec<String>,
    /// Whether the attachment search answers at all.
    attachment_search_down: bool,
    /// Pages whose attachments cannot be listed.
    attachment_listings_down: Vec<String>,
    /// Attachments, by filename, that cannot be downloaded.
    downloads_down: Vec<String>,
    spaces: HashMap<String, Space>,
    /// The status every `move_page_to` answers with instead of moving, to
    /// exercise a server that refuses (403), cannot find (404) or conflicts (409).
    move_refusal: Option<u16>,
    /// Whether the server lacks the move endpoint altogether.
    move_unsupported: bool,
    /// Whether a cross-space move fixes the page links that point at the
    /// moved pages, the way Confluence's link refactoring would.
    refactor_links_on_move: bool,
    /// …in place, without a new version, as part of the move: what a 9.5.4
    /// Data Center does.
    refactor_silently: bool,
    /// …wrongly: a moved page's link to a page left behind is given the
    /// destination's key, where no such page is — seen once in seven moves
    /// on a live Cloud site.
    refactor_into_destination: bool,
    /// Reads a move takes to show: Data Center's web move runs as a
    /// background task and returns before the pages have moved.
    move_lag: u32,
    /// A move accepted but not yet visible, and the reads left until it is.
    pending_move: Option<(PendingMove, u32)>,
    /// Restricted operations, by page.
    restrictions: HashMap<String, Vec<String>>,
    /// Operations the signed-in user may not perform, by page.
    denied: HashMap<String, Vec<String>>,
    /// Whether a create is stored and its answer then lost, as when a
    /// gateway times out after Confluence took the request.
    lose_create_answers: bool,
    /// Whether a new comment is stored but its answer lost.
    lose_comment_answers: bool,
    /// Whether creating an inline comment is refused with a 400, as Cloud
    /// refuses a selection it cannot find.
    refuse_inline_comments: bool,
    /// Whether a create fails with a network error before the page is
    /// stored: a request that never reached the server.
    drop_creates: bool,
    /// Whether adding a label is refused (403), as for a page whose labels
    /// the user may not change.
    refuse_labels: bool,
    /// Pages that sit in a Cloud folder (or whiteboard, database), by the
    /// folder's id. Like the real listing, such a page shows no parent page.
    folders: HashMap<String, String>,
    /// The page each folder sits under; one not here is at the top.
    folder_parents: HashMap<String, String>,
    /// Every mutating call recorded, so tests can assert "--dry-run wrote nothing".
    calls: Vec<String>,
}

pub struct MockClient {
    state: Arc<Mutex<MockState>>,
    capabilities: Capabilities,
    base_url: String,
    next_id: Arc<AtomicU64>,
    user: User,
    /// Whether a Data Center inline comment saves a new page version. 9.5.4
    /// wraps the marker in place; the switch exercises servers that do not.
    inline_bumps_version: Arc<std::sync::atomic::AtomicBool>,
    /// Whether a stored body has the parameters of each macro in reverse
    /// order, as Cloud sometimes stores a macro it re-serializes.
    reorder_parameters: Arc<std::sync::atomic::AtomicBool>,
    /// Run when a call whose name starts with the key is made — something a
    /// test needs to happen in the middle of an operation.
    hooks: Arc<Mutex<Vec<(String, Hook)>>>,
}

type Hook = Arc<dyn Fn() + Send + Sync>;

impl MockClient {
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
        // The test account can be looked up by the id Cloud names it by.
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
            inline_bumps_version: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            reorder_parameters: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            hooks: Arc::default(),
            user,
        }
    }

    /// The author of what the test account writes, as the server's answer
    /// names it: Cloud gives the account id (v2's `authorId`), Data Center
    /// the name.
    fn writer(&self) -> String {
        match self.capabilities.flavor {
            Flavor::Cloud => self.user.account_id.clone().unwrap_or_default(),
            Flavor::DataCenter => self.user.display_name.clone(),
        }
    }

    /// Somebody else adds an inline comment on the `occurrence`-th (0-based)
    /// `text` of a page, as from the browser: the server wraps it in a marker
    /// — on Cloud without a new page version — and no call is recorded.
    pub fn remote_inline_comment(&self, page: &str, text: &str, occurrence: usize) -> CommentId {
        let id = CommentId::new(self.fresh_id());
        let marker = format!("marker-{}", id.0);
        let mut state = self.state.lock().expect("mock poisoned");
        let p = state.pages.get_mut(page).expect("no such page");
        let (pos, _) = p
            .body
            .match_indices(text)
            .nth(occurrence)
            .expect("no such text");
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

    /// Put a page in a folder, as Cloud allows: it lists with no parent page
    /// and `container_parent` set, and a page moved beside it joins it there.
    pub fn put_in_folder(&self, page: &str, folder: &str) {
        let mut state = self.state.lock().expect("mock poisoned");
        let p = state.pages.get_mut(page).expect("no such page");
        p.summary.parent_id = None;
        p.summary.container_parent = Some("folder".into());
        p.summary.container_id = Some(folder.into());
        state.folders.insert(page.to_string(), folder.to_string());
    }

    /// Put a folder under a page.
    pub fn seed_folder(&self, folder: &str, parent_page: &str) {
        let mut state = self.state.lock().expect("mock poisoned");
        state
            .folder_parents
            .insert(folder.to_string(), parent_page.to_string());
    }

    /// The folder a page sits in, if any.
    pub fn page_folder(&self, page: &str) -> Option<String> {
        self.state
            .lock()
            .expect("mock poisoned")
            .folders
            .get(page)
            .cloned()
    }

    /// Which Confluence this mock behaves like.
    pub fn flavor(&self) -> Flavor {
        self.capabilities.flavor
    }

    /// Make a Data Center inline comment save a new page version.
    pub fn inline_comments_bump_version(&self, bump: bool) {
        self.inline_bumps_version.store(bump, Ordering::SeqCst);
    }

    /// A body as this server stores it: what Cloud keeps of it (see
    /// [`cloud_stored`]), or the body as it is on Data Center.
    fn stored(&self, body: &str) -> String {
        let body = match self.capabilities.flavor {
            Flavor::Cloud => cloud_stored(body),
            Flavor::DataCenter => body.to_string(),
        };
        // Not under the state lock: callers may hold it.
        if self.reorder_parameters.load(Ordering::SeqCst) {
            reverse_parameters(&body)
        } else {
            body
        }
    }

    /// Store each macro's parameters in reverse order from now on, as Cloud
    /// was once seen to after a push.
    pub fn reorder_macro_parameters(&self, reorder: bool) {
        self.reorder_parameters.store(reorder, Ordering::SeqCst);
    }

    fn fresh_id(&self) -> String {
        self.next_id.fetch_add(1, Ordering::SeqCst).to_string()
    }

    fn record(&self, call: impl Into<String>) {
        let call = call.into();
        self.state
            .lock()
            .expect("mock poisoned")
            .calls
            .push(call.clone());
        self.fire(&call);
    }

    /// Run `hook` whenever a call named `prefix…` is made (`update_page:1001`,
    /// `list_attachments:1002`), before the call does its work.
    pub fn on_call(&self, prefix: &str, hook: impl Fn() + Send + Sync + 'static) {
        self.hooks
            .lock()
            .expect("mock poisoned")
            .push((prefix.to_string(), Arc::new(hook)));
    }

    fn fire(&self, call: &str) {
        let hooks: Vec<Hook> = self
            .hooks
            .lock()
            .expect("mock poisoned")
            .iter()
            .filter(|(prefix, _)| call.starts_with(prefix.as_str()))
            .map(|(_, hook)| hook.clone())
            .collect();
        for hook in hooks {
            hook();
        }
    }

    /// Every mutating call made so far, e.g. `update_page:1001`.
    pub fn calls(&self) -> Vec<String> {
        self.state.lock().expect("mock poisoned").calls.clone()
    }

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

    /// Seed a page directly, bypassing the API (test setup).
    pub fn seed_page(
        &self,
        id: &str,
        title: &str,
        parent: Option<&str>,
        body_storage: &str,
    ) -> PageId {
        self.seed_page_in("DOCS", id, title, parent, body_storage)
    }

    /// Add a space beside `DOCS`, with its home page if it has one.
    pub fn seed_space(&self, key: &str, name: &str, kind: &str, homepage: Option<&str>) {
        let numeric = (2000 + self.state.lock().expect("mock poisoned").spaces.len()).to_string();
        self.state.lock().expect("mock poisoned").spaces.insert(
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

    /// Archive a space, as an administrator would.
    pub fn archive_space(&self, key: &str) {
        if let Some(space) = self
            .state
            .lock()
            .expect("mock poisoned")
            .spaces
            .get_mut(key)
        {
            space.status = Some("archived".into());
        }
    }

    /// Make a seeded page the home page of its space.
    pub fn set_homepage(&self, key: &str, page_id: &str) {
        let mut state = self.state.lock().expect("mock poisoned");
        if let Some(space) = state.spaces.get_mut(key) {
            space.homepage_id = Some(PageId::new(page_id));
        }
    }

    /// The space a page is in now.
    pub fn page_space(&self, id: &str) -> Option<String> {
        self.state
            .lock()
            .expect("mock poisoned")
            .pages
            .get(id)
            .map(|p| p.summary.space_key.clone())
    }

    pub fn page_parent(&self, id: &str) -> Option<String> {
        let state = self.state.lock().expect("mock poisoned");
        state
            .pages
            .get(id)
            .and_then(|p| p.summary.parent_id.as_ref().map(|p| p.0.clone()))
    }

    /// Make every move answer with this HTTP status instead, or move again.
    pub fn refuse_moves(&self, status: Option<u16>) {
        self.state.lock().expect("mock poisoned").move_refusal = status;
    }

    /// Make the server one without the move endpoint.
    pub fn without_move_endpoint(&self, missing: bool) {
        self.state.lock().expect("mock poisoned").move_unsupported = missing;
    }

    /// Make a cross-space move fix the links to the pages it moves, as a
    /// new version of each page it changes.
    /// Make a cross-space move fix the links around it in place, with no new
    /// version — as Data Center 9.5.4 does, inside its background task.
    pub fn refactor_links_silently(&self, refactor: bool) {
        let mut state = self.state.lock().expect("mock poisoned");
        state.refactor_links_on_move = refactor;
        state.refactor_silently = refactor;
    }

    /// Make a page's author, as the listing gives it, `author` — on Cloud an
    /// account id.
    pub fn set_page_author(&self, id: &str, author: &str) {
        let mut state = self.state.lock().expect("mock poisoned");
        if let Some(page) = state.pages.get_mut(id) {
            page.summary.author = Some(author.into());
        }
    }

    /// Archive a page, as from the browser: it drops out of the listing of
    /// current pages, and reading it says `archived`.
    pub fn archive_page(&self, id: &str) {
        let mut state = self.state.lock().expect("mock poisoned");
        if let Some(page) = state.pages.get_mut(id) {
            page.summary.status = PageStatus::Archived;
        }
    }

    /// Refuse every inline-comment create with a 400, as Cloud does a
    /// selection it cannot find ("Can not create inline comment").
    pub fn refuse_inline_comments(&self, refuse: bool) {
        self.state
            .lock()
            .expect("mock poisoned")
            .refuse_inline_comments = refuse;
    }

    /// Make the link refactoring of a move between spaces give a moved page's
    /// links to pages left behind the destination's key — a link to nothing.
    pub fn refactor_links_into_destination(&self, wrong: bool) {
        let mut state = self.state.lock().expect("mock poisoned");
        state.refactor_links_on_move = wrong;
        state.refactor_into_destination = wrong;
    }

    /// Make every move take effect only after this many page reads.
    pub fn lag_moves(&self, reads: u32) {
        self.state.lock().expect("mock poisoned").move_lag = reads;
    }

    pub fn refactor_links_on_move(&self, refactor: bool) {
        self.state
            .lock()
            .expect("mock poisoned")
            .refactor_links_on_move = refactor;
    }

    /// Restrict operations on a page to somebody.
    pub fn restrict_page(&self, id: &str, operations: &[&str]) {
        self.state
            .lock()
            .expect("mock poisoned")
            .restrictions
            .insert(
                id.to_string(),
                operations.iter().map(|o| o.to_string()).collect(),
            );
    }

    /// Take an operation away from the signed-in user on one page.
    pub fn deny(&self, id: &str, operation: &str) {
        self.state
            .lock()
            .expect("mock poisoned")
            .denied
            .entry(id.to_string())
            .or_default()
            .push(operation.to_string());
    }

    /// Seed a page into a given space.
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
        self.state
            .lock()
            .expect("mock poisoned")
            .pages
            .insert(id.to_string(), page);
        PageId::new(id)
    }

    /// Simulate somebody else editing the page on the server.
    pub fn remote_edit(&self, id: &str, new_body: &str) -> u32 {
        let mut state = self.state.lock().expect("mock poisoned");
        let page = state.pages.get_mut(id).expect("page seeded");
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

    /// Make somebody resolvable, keyed by the id a mention carries.
    pub fn seed_user(&self, id: &str, username: &str, display_name: &str) {
        self.state.lock().expect("mock poisoned").users.insert(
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

    pub fn seed_comment(&self, page_id: &str, body_storage: &str, kind: CommentKind) -> CommentId {
        let id = CommentId::new(self.fresh_id());
        let mut state = self.state.lock().expect("mock poisoned");
        state
            .comment_modified
            .insert(id.0.clone(), SystemTime::now());
        // An inline comment's text carries its marker on the page, as on a
        // server, wherever the page has the text and no marker yet.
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

    /// Give a seeded inline comment the selection and marker the server has
    /// for it.
    pub fn set_comment_anchor(&self, id: &CommentId, text: &str, marker_ref: &str) {
        let mut state = self.state.lock().expect("mock poisoned");
        let comment = state
            .comments
            .iter_mut()
            .find(|c| c.id == *id)
            .expect("comment seeded");
        comment.anchor = Some(InlineAnchor {
            text: text.into(),
            marker_ref: Some(marker_ref.into()),
            ..Default::default()
        });
    }

    /// Edit a comment the way a colleague would in the browser: its text and
    /// its own version change, the page's version does not.
    pub fn edit_comment_directly(&self, id: &CommentId, body_storage: &str) {
        let mut state = self.state.lock().expect("mock poisoned");
        let comment = state
            .comments
            .iter_mut()
            .find(|c| c.id == *id)
            .expect("comment seeded");
        comment.body_storage = body_storage.to_string();
        state
            .comment_modified
            .insert(id.0.clone(), SystemTime::now());
    }

    /// Delete a comment, with its replies, the way a colleague would in the
    /// browser. Nothing is left for a search to find.
    pub fn delete_comment_directly(&self, id: &CommentId) {
        let mut state = self.state.lock().expect("mock poisoned");
        state
            .comments
            .retain(|c| c.id != *id && c.parent_comment_id.as_ref() != Some(id));
    }

    /// Let `minutes` pass for every comment: none of them was added or edited
    /// more recently than that.
    pub fn age_comments(&self, minutes: u64) {
        let mut state = self.state.lock().expect("mock poisoned");
        for at in state.comment_modified.values_mut() {
            *at -= Duration::from_secs(minutes * 60);
        }
    }

    /// Make the comment search fail, as an instance with search switched off
    /// or an index being rebuilt would.
    pub fn break_comment_search(&self, down: bool) {
        self.state
            .lock()
            .expect("mock poisoned")
            .comment_search_down = down;
    }

    /// Make the comment search answer that more changed than it will list.
    pub fn overflow_comment_search(&self, overflows: bool) {
        self.state
            .lock()
            .expect("mock poisoned")
            .comment_search_overflows = overflows;
    }

    /// Store every new page and then fail the create with a network error, or
    /// answer creates normally again.
    pub fn lose_create_answers(&self, lose: bool) {
        self.state
            .lock()
            .expect("mock poisoned")
            .lose_create_answers = lose;
    }

    /// Store new comments but answer with a gateway timeout, as when the
    /// answer to a post is lost on the way back.
    pub fn lose_comment_answers(&self, lose: bool) {
        self.state
            .lock()
            .expect("mock poisoned")
            .lose_comment_answers = lose;
    }

    /// Refuse every label added, or accept them again.
    pub fn refuse_labels(&self, refuse: bool) {
        self.state.lock().expect("mock poisoned").refuse_labels = refuse;
    }

    /// Fail every create with a network error without storing the page, or
    /// create normally again.
    pub fn drop_creates(&self, drop: bool) {
        self.state.lock().expect("mock poisoned").drop_creates = drop;
    }

    /// Make listing one page's comments fail, or work again.
    pub fn break_comment_listing(&self, page_id: &str, down: bool) {
        let mut state = self.state.lock().expect("mock poisoned");
        state.comment_listings_down.retain(|p| p != page_id);
        if down {
            state.comment_listings_down.push(page_id.to_string());
        }
    }

    /// Make fetching one page fail, or work again. The listing still names it.
    pub fn break_page_fetch(&self, page_id: &str, down: bool) {
        let mut state = self.state.lock().expect("mock poisoned");
        state.pages_down.retain(|p| p != page_id);
        if down {
            state.pages_down.push(page_id.to_string());
        }
    }

    /// Whether another live page of `space` has `title` (case-insensitive, as
    /// Confluence compares titles).
    fn title_taken(&self, space: &str, title: &str, except: Option<&str>) -> bool {
        let state = self.state.lock().expect("mock poisoned");
        state.pages.values().any(|p| {
            !p.deleted
                && p.summary.space_key == space
                && Some(p.summary.id.as_str()) != except
                && p.summary.title.eq_ignore_ascii_case(title)
        })
    }

    /// Refuse updates to `page_id` with a 500 while `down`.
    pub fn break_update(&self, page_id: &str, down: bool) {
        let mut state = self.state.lock().expect("mock poisoned");
        state.updates_down.retain(|p| p != page_id);
        if down {
            state.updates_down.push(page_id.to_string());
        }
    }

    /// Leave `page_id` out of the page listing while `skipped`, though it
    /// still exists: what a paginated listing that shifted between two
    /// requests returns.
    pub fn skip_in_listing(&self, page_id: &str, skipped: bool) {
        let mut state = self.state.lock().expect("mock poisoned");
        state.skipped_in_listing.retain(|p| p != page_id);
        if skipped {
            state.skipped_in_listing.push(page_id.to_string());
        }
    }

    /// Bring back a page deleted with [`Self::delete_page_directly`], as
    /// restoring it from the trash would: same version, same body.
    pub fn restore_page_directly(&self, id: &str) {
        let mut state = self.state.lock().expect("mock poisoned");
        if let Some(page) = state.pages.get_mut(id) {
            page.deleted = false;
            page.summary.status = PageStatus::Current;
        }
    }

    /// The page of every `list_comments` call so far, in order.
    pub fn comment_listings(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("mock poisoned")
            .comment_listings
            .clone()
    }

    /// Attach a file the way a colleague would in the browser — on the page,
    /// or by dropping it into a comment they are writing, which stores it on
    /// the page all the same. The page's version does not change. A file by a
    /// name the page already has becomes a new version of that attachment.
    pub fn attach_directly(&self, page_id: &str, filename: &str, bytes: &[u8]) -> AttachmentId {
        let fresh = self.fresh_id();
        let mut state = self.state.lock().expect("mock poisoned");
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

    /// Delete an attachment the way a colleague would in the browser. Nothing
    /// is left for a search to find.
    pub fn delete_attachment_directly(&self, id: &AttachmentId) {
        let mut state = self.state.lock().expect("mock poisoned");
        state.attachments.remove(id.as_str());
        state.attachment_modified.remove(id.as_str());
    }

    /// Let `minutes` pass for every attachment: none of them was added or
    /// replaced more recently than that.
    pub fn age_attachments(&self, minutes: u64) {
        let mut state = self.state.lock().expect("mock poisoned");
        for at in state.attachment_modified.values_mut() {
            *at -= Duration::from_secs(minutes * 60);
        }
    }

    /// Make the attachment search fail, or work again.
    pub fn break_attachment_search(&self, down: bool) {
        self.state
            .lock()
            .expect("mock poisoned")
            .attachment_search_down = down;
    }

    /// Make listing one page's attachments fail, or work again.
    pub fn break_attachment_listing(&self, page_id: &str, down: bool) {
        let mut state = self.state.lock().expect("mock poisoned");
        state.attachment_listings_down.retain(|p| p != page_id);
        if down {
            state.attachment_listings_down.push(page_id.to_string());
        }
    }

    /// Make downloading every attachment of this name fail, or work again.
    pub fn break_download(&self, filename: &str, down: bool) {
        let mut state = self.state.lock().expect("mock poisoned");
        state.downloads_down.retain(|f| f != filename);
        if down {
            state.downloads_down.push(filename.to_string());
        }
    }

    /// The page of every `list_attachments` call so far, in order.
    pub fn attachment_listings(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("mock poisoned")
            .attachment_listings
            .clone()
    }

    /// Resolve a comment the way a colleague would in the browser — on either
    /// flavor, since this is server state, not an API capability.
    pub fn resolve_seeded(&self, id: &CommentId) {
        let mut state = self.state.lock().expect("mock poisoned");
        if let Some(c) = state.comments.iter_mut().find(|c| c.id == *id) {
            c.resolved = true;
        }
    }

    pub fn page_body(&self, id: &str) -> Option<String> {
        self.state
            .lock()
            .expect("mock poisoned")
            .pages
            .get(id)
            .map(|p| p.body.clone())
    }

    pub fn page_version(&self, id: &str) -> Option<u32> {
        self.state
            .lock()
            .expect("mock poisoned")
            .pages
            .get(id)
            .map(|p| p.summary.version)
    }

    pub fn page_title(&self, id: &str) -> Option<String> {
        self.state
            .lock()
            .expect("mock poisoned")
            .pages
            .get(id)
            .map(|p| p.summary.title.clone())
    }

    /// Rename a page server-side without going through the API.
    pub fn rename_page(&self, id: &str, title: &str) -> u32 {
        let mut state = self.state.lock().expect("mock poisoned");
        let page = state.pages.get_mut(id).expect("page seeded");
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

    /// Delete a page server-side without going through the API, to simulate
    /// somebody else removing it.
    pub fn delete_page_directly(&self, id: &str) {
        let mut state = self.state.lock().expect("mock poisoned");
        if let Some(page) = state.pages.get_mut(id) {
            page.deleted = true;
            page.summary.status = PageStatus::Trashed;
        }
    }

    pub fn page_exists(&self, id: &str) -> bool {
        self.state
            .lock()
            .expect("mock poisoned")
            .pages
            .get(id)
            .is_some_and(|p| !p.deleted)
    }
}

/// What Cloud keeps of a body written to it, as far as confed relies on it.
/// Cloud stores ADF and renders storage from it: a page link written by id
/// (`<ri:page ri:content-id="…"/>`) loses the id and resolves to nothing,
/// while one by title (`ri:content-title`, `ri:space-key`) is kept.
/// Each macro's run of `ac:parameter` elements, reversed.
fn reverse_parameters(body: &str) -> String {
    const OPEN: &str = "<ac:parameter ";
    const CLOSE: &str = "</ac:parameter>";
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find(OPEN) {
        out.push_str(&rest[..at]);
        let mut run: Vec<&str> = Vec::new();
        let mut tail = &rest[at..];
        while tail.starts_with(OPEN) {
            let Some(end) = tail.find(CLOSE) else { break };
            run.push(&tail[..end + CLOSE.len()]);
            tail = &tail[end + CLOSE.len()..];
        }
        if run.is_empty() {
            out.push_str(OPEN);
            rest = &rest[at + OPEN.len()..];
            continue;
        }
        run.reverse();
        out.push_str(&run.concat());
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn cloud_stored(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find("<ri:page") {
        let end = rest[at..].find('>').map_or(rest.len(), |e| at + e);
        out.push_str(&rest[..at]);
        let tag = &rest[at..end];
        let mut kept = String::with_capacity(tag.len());
        let mut tail = tag;
        while let Some(attr) = tail.find(" ri:content-id=\"") {
            kept.push_str(&tail[..attr]);
            let value = &tail[attr + " ri:content-id=\"".len()..];
            tail = value.find('"').map_or("", |q| &value[q + 1..]);
        }
        kept.push_str(tail);
        out.push_str(&kept);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// What Confluence's link refactoring does to the pages around a move
/// between spaces, as far as confed relies on it: a link by title that
/// resolved in the old space keeps resolving. Each page it changes gets a new
/// version, attributed to nobody in particular.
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
            // Links without a key from pages left behind meant the old space.
            if !was_moved && own == old_space {
                body = body.replace(&bare, &in_new);
            }
            body = body.replace(&in_old, &in_new);
        }
        if was_moved {
            // Links without a key from a moved page to a page left behind.
            let others: Vec<String> = titles.to_vec();
            let mut rebuilt = String::new();
            let mut rest = body.as_str();
            while let Some(at) = rest.find(r#"<ri:page ri:content-title=""#) {
                rebuilt.push_str(&rest[..at]);
                let after = &rest[at + r#"<ri:page ri:content-title=""#.len()..];
                let title = after.split('"').next().unwrap_or_default();
                if others.iter().any(|t| t == title) {
                    rebuilt.push_str(r#"<ri:page ri:content-title=""#);
                } else {
                    rebuilt.push_str(&format!(
                        r#"<ri:page ri:space-key="{left_behind_in}" ri:content-title=""#
                    ));
                }
                rest = after;
            }
            rebuilt.push_str(rest);
            body = rebuilt;
        }
        if body != page.body && silently {
            page.body = body.clone();
            page.bodies.insert(page.summary.version, body);
        } else if body != page.body {
            page.summary.version += 1;
            page.body = body.clone();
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

/// A move between spaces, as the server makes it.
struct PendingMove {
    root: String,
    moved: Vec<String>,
    new_parent: Option<String>,
    old_space: String,
    new_space: String,
}

fn apply_move(state: &mut MockState, pending: PendingMove) {
    let titles: Vec<String> = pending
        .moved
        .iter()
        .map(|m| state.pages[m.as_str()].summary.title.clone())
        .collect();
    for page_id in &pending.moved {
        let page = state.pages.get_mut(page_id.as_str()).expect("listed above");
        page.summary.space_key = pending.new_space.clone();
    }
    state
        .pages
        .get_mut(pending.root.as_str())
        .expect("checked")
        .summary
        .parent_id = pending.new_parent.map(PageId::new);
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

/// One read more: a move still in the background may have finished.
fn tick(state: &mut MockState) {
    if let Some((_, reads)) = state.pending_move.as_mut() {
        *reads = reads.saturating_sub(1);
        if *reads == 0 {
            let (pending, _) = state.pending_move.take().expect("checked");
            apply_move(state, pending);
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
        self.state
            .lock()
            .expect("mock poisoned")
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
        self.state
            .lock()
            .expect("mock poisoned")
            .spaces
            .get(key)
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("space {key}")))
    }

    async fn list_spaces(&self, _limit: Option<usize>) -> ApiResult<Vec<Space>> {
        let state = self.state.lock().expect("mock poisoned");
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
        let state = self.state.lock().expect("mock poisoned");
        Ok(state
            .spaces
            .values()
            .filter(|s| s.status.as_deref() == Some("archived"))
            .cloned()
            .collect())
    }

    async fn list_pages(&self, space: &SpaceId) -> ApiResult<Vec<PageSummary>> {
        let state = self.state.lock().expect("mock poisoned");
        let mut pages: Vec<_> = state
            .pages
            .values()
            .filter(|p| !p.deleted && p.summary.space_key == space.key)
            // The listing is of current pages: an archived one is not in it.
            .filter(|p| p.summary.status != PageStatus::Archived)
            .filter(|p| !state.skipped_in_listing.contains(&p.summary.id.0))
            .map(|p| {
                let mut summary = p.summary.clone();
                // The Cloud page listing carries no labels, as the real one.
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
        let state = self.state.lock().expect("mock poisoned");
        Ok(state
            .folder_parents
            .get(id)
            .map(|page| ("page".to_string(), page.clone())))
    }

    async fn get_page(&self, id: &PageId, _body: BodyFormat) -> ApiResult<Page> {
        let mut state = self.state.lock().expect("mock poisoned");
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
        if self.state.lock().expect("mock poisoned").drop_creates {
            self.record(format!("create_page:{}", new.title));
            return Err(ApiError::network("POST rest/api/content: connection reset"));
        }
        self.record(format!("create_page:{}", new.title));
        // As both servers do: a title is unique within its space.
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
        let mut state = self.state.lock().expect("mock poisoned");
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
        let mut state = self.state.lock().expect("mock poisoned");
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
        page.summary.title = update.title.clone();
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
        let mut state = self.state.lock().expect("mock poisoned");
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
        let mut state = self.state.lock().expect("mock poisoned");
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
        let mut state = self.state.lock().expect("mock poisoned");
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
        let live = |state: &MockState, id: &str| state.pages.get(id).is_some_and(|p| !p.deleted);
        if !live(&state, id.as_str()) {
            return Err(ApiError::NotFound(format!("page {id}")));
        }
        if !live(&state, target.as_str()) {
            return Err(ApiError::NotFound(format!("page {target}")));
        }
        let parent_of = |state: &MockState, id: &str| {
            state
                .pages
                .get(id)
                .and_then(|p| p.summary.parent_id.as_ref().map(|p| p.0.clone()))
        };
        // A page cannot go under itself.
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
        let new_space = state.pages[target.as_str()].summary.space_key.clone();
        let old_space = state.pages[id.as_str()].summary.space_key.clone();

        // The page and everything under it.
        let mut moved = vec![id.0.clone()];
        let mut index = 0;
        while index < moved.len() {
            let parent = moved[index].clone();
            let children: Vec<String> = state
                .pages
                .values()
                .filter(|p| p.summary.parent_id.as_ref().map(|p| p.0.as_str()) == Some(&parent))
                .map(|p| p.summary.id.0.clone())
                .collect();
            moved.extend(children);
            index += 1;
        }
        state
            .calls
            .push(format!("move_page_to:{id}:{}:{target}", position.as_str()));
        // Beside a page in a folder is in that folder; under a page is not.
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
        let mut state = self.state.lock().expect("mock poisoned");
        tick(&mut state);
        Ok(state
            .pages
            .values()
            .find(|p| !p.deleted && p.summary.space_key == space_key && p.summary.title == title)
            .map(|p| p.summary.clone()))
    }

    async fn probe_move(&self, _page: &PageId) -> ApiResult<Probe> {
        let state = self.state.lock().expect("mock poisoned");
        Ok(if state.move_unsupported {
            Probe::Unavailable
        } else {
            Probe::Available
        })
    }

    async fn page_restrictions(&self, id: &PageId) -> ApiResult<Vec<String>> {
        let state = self.state.lock().expect("mock poisoned");
        Ok(state
            .restrictions
            .get(id.as_str())
            .cloned()
            .unwrap_or_default())
    }

    async fn page_operations(&self, id: &PageId) -> ApiResult<Option<Vec<String>>> {
        let state = self.state.lock().expect("mock poisoned");
        let denied = state.denied.get(id.as_str()).cloned().unwrap_or_default();
        Ok(Some(
            ["create", "delete", "read", "update"]
                .iter()
                .filter(|op| !denied.iter().any(|d| d == *op))
                .map(|op| op.to_string())
                .collect(),
        ))
    }

    async fn get_labels(&self, id: &PageId) -> ApiResult<Vec<String>> {
        let state = self.state.lock().expect("mock poisoned");
        Ok(state
            .pages
            .get(id.as_str())
            .and_then(|p| p.summary.labels.clone())
            .unwrap_or_default())
    }

    async fn add_label(&self, id: &PageId, label: &str) -> ApiResult<()> {
        self.record(format!("add_label:{id}:{label}"));
        let mut state = self.state.lock().expect("mock poisoned");
        if state.refuse_labels {
            return Err(ApiError::Forbidden(format!(
                "POST labels of {id}: HTTP 403"
            )));
        }
        // As the servers do: a label name is stored lowercase.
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
        let mut state = self.state.lock().expect("mock poisoned");
        if let Some(page) = state.pages.get_mut(id.as_str()) {
            if let Some(labels) = page.summary.labels.as_mut() {
                labels.retain(|l| l != label);
            }
        }
        Ok(())
    }

    async fn list_attachments(&self, id: &PageId) -> ApiResult<Vec<Attachment>> {
        self.fire(&format!("list_attachments:{id}"));
        let mut state = self.state.lock().expect("mock poisoned");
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
            let state = self.state.lock().expect("mock poisoned");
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
        let mut state = self.state.lock().expect("mock poisoned");
        let version = state
            .attachments
            .get(id.as_str())
            .map(|(a, _)| a.version + 1)
            .unwrap_or(1);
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
        let mut state = self.state.lock().expect("mock poisoned");
        state.attachments.remove(id.as_str());
        state.attachment_modified.remove(id.as_str());
        Ok(())
    }

    async fn recent_attachment_activity(
        &self,
        _space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<ContentActivity> {
        let state = self.state.lock().expect("mock poisoned");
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
        let mut state = self.state.lock().expect("mock poisoned");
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
        let state = self.state.lock().expect("mock poisoned");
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
        let mut state = self.state.lock().expect("mock poisoned");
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
        if self
            .state
            .lock()
            .expect("mock poisoned")
            .refuse_inline_comments
        {
            return Err(ApiError::Rejected(format!(
                "Confluence refused an inline comment on \"{}\" on page {page}",
                anchor.text
            )));
        }
        let id = CommentId::new(self.fresh_id());
        // Like Confluence, wrap the selected occurrence in a marker. Cloud does
        // it in place; Data Center saves a new page version.
        let marker = format!("marker-{}", id.0);
        let data_center = self.capabilities.flavor == Flavor::DataCenter;
        let bump = data_center && self.inline_bumps_version.load(Ordering::SeqCst);
        let mut state = self.state.lock().expect("mock poisoned");
        let mut anchor = anchor.clone();
        if let Some(p) = state.pages.get_mut(page.as_str()) {
            let wanted = anchor.match_index.unwrap_or(0);
            let count = p.body.matches(&anchor.text).count();
            // Data Center's SelectionValidator: the count must be the server's.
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
        // Cloud's answer carries the selected text and the marker ref, not
        // which occurrence was asked for or any surrounding text.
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
        let mut state = self.state.lock().expect("mock poisoned");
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
        let mut state = self.state.lock().expect("mock poisoned");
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
        let mut state = self.state.lock().expect("mock poisoned");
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
        let mut state = self.state.lock().expect("mock poisoned");
        let before = state.comments.len();
        // Like Confluence: the thread goes with its root. The page keeps its
        // marker, as Data Center leaves it.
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
        let state = self.state.lock().expect("mock poisoned");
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
        // Only a text query filters by title; a listing query (`space = … order by
        // lastmodified desc`) names no text at all and matches the whole space.
        let by_text = needle.contains('~');
        let state = self.state.lock().expect("mock poisoned");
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
        let state = self.state.lock().expect("mock poisoned");
        let page = state
            .pages
            .get(id.as_str())
            .ok_or_else(|| ApiError::NotFound(format!("page {id}")))?;
        Ok(page.history.iter().rev().take(limit).cloned().collect())
    }

    async fn get_page_at_version(&self, id: &PageId, version: u32) -> ApiResult<Page> {
        let state = self.state.lock().expect("mock poisoned");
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

    /// Cloud keeps a page link by title and loses one by id, on a page body
    /// and a comment alike; Data Center stores what it is sent.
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
        mock.remote_edit("1001", "<p>changed</p>"); // now at version 2

        let stale = PageUpdate {
            title: "Page".into(),
            body_storage: Some("<p>mine</p>".into()),
            version: 2, // based on version 1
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
