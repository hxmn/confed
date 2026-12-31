//! The flavor-independent client contract.
//!
//! Deviation from the design doc: list operations return `Vec<T>` with pagination
//! handled internally rather than `BoxStream`. Page summaries for even a 10k-page
//! space are a few MB, and the concrete type keeps mocking and error handling
//! simple. Bodies and attachments — the actually large payloads — are still
//! fetched one page at a time by the worker pool, and downloads stream to disk.

use crate::admin::AdminClient;
use crate::error::ApiResult;
use crate::types::{
    Attachment, AttachmentId, BodyFormat, Capabilities, Comment, CommentActivity, CommentId,
    CommentKind, ContentActivity, Flavor, InlineAnchor, MovePosition, NewPage, NewSpace, Page,
    PageId, PageSummary, PageUpdate, PageVersion, Position, Probe, SearchResult, Space, SpaceId,
    User, UserReference,
};
use async_trait::async_trait;
use std::path::Path;

/// A connection to one Confluence server, the same for Cloud and Data Center.
#[async_trait]
pub trait ConfluenceClient: Send + Sync {
    /// What this server can do.
    fn capabilities(&self) -> &Capabilities;

    /// Which kind of Confluence this is.
    fn flavor(&self) -> Flavor {
        self.capabilities().flavor
    }

    /// Public base URL of the site, used to build browser links.
    fn base_url(&self) -> &str;

    /// Browser URL for a page (not an API URL).
    fn page_url(&self, page: &PageId, space_key: &str) -> String;

    /// The user the credential belongs to.
    async fn whoami(&self) -> ApiResult<User>;

    /// Resolve somebody mentioned in page content.
    ///
    /// Confluence writes mentions as an opaque id, so this is what turns one
    /// into a name and a profile link.
    async fn lookup_user(&self, reference: &UserReference) -> ApiResult<User>;

    /// Browser URL for a person's profile page, in whatever form this site uses.
    fn user_profile_url(&self, user: &User) -> String;

    /// The space with this key.
    async fn get_space(&self, key: &str) -> ApiResult<Space>;
    /// The spaces the credential can see, at most `limit` of them.
    async fn list_spaces(&self, limit: Option<usize>) -> ApiResult<Vec<Space>>;

    /// The archived spaces, which [`Self::list_spaces`] leaves out.
    async fn list_archived_spaces(&self) -> ApiResult<Vec<Space>> {
        Ok(Vec::new())
    }

    /// The space with this key, whatever its status — current, archived or
    /// personal — or `None` when there is none this account can see.
    async fn find_space(&self, key: &str) -> ApiResult<Option<Space>> {
        match self.get_space(key).await {
            Ok(space) => Ok(Some(space)),
            Err(crate::error::ApiError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Create a space, with its home page, and return it as the server now
    /// has it. A refusal confed can name is
    /// [`crate::error::ApiError::SpaceRefused`].
    async fn create_space(&self, new: &NewSpace) -> ApiResult<Space> {
        let _ = new;
        Err(crate::error::ApiError::unsupported(
            self.flavor(),
            "create a space",
        ))
    }

    /// Whether this account may create spaces, asked without creating one:
    /// [`Probe::Available`] yes, [`Probe::Unavailable`] no, [`Probe::Unknown`]
    /// when the server would not say.
    async fn probe_create_space(&self) -> ApiResult<Probe> {
        Ok(Probe::Unknown)
    }

    /// Every page in the space, bodies excluded.
    async fn list_pages(&self, space: &SpaceId) -> ApiResult<Vec<PageSummary>>;

    /// One page, with its body unless `body` says otherwise.
    async fn get_page(&self, id: &PageId, body: BodyFormat) -> ApiResult<Page>;

    /// A page's place and version without its body: for what polls a page,
    /// such as waiting for a move to finish.
    /// What a container — a Cloud `folder`, `whiteboard`, `database` — sits
    /// under: `(kind, id)` of a page or another container, or `None` at the
    /// top of the space. Servers without containers have none to ask about.
    async fn container_parent(
        &self,
        _kind: &str,
        _id: &str,
    ) -> ApiResult<Option<(String, String)>> {
        Ok(None)
    }

    /// Everything about a page but its content.
    async fn get_page_summary(&self, id: &PageId) -> ApiResult<PageSummary> {
        Ok(self.get_page(id, BodyFormat::Storage).await?.summary)
    }
    /// Create a page, as its first version.
    async fn create_page(&self, new: &NewPage) -> ApiResult<Page>;
    /// `update.version` must be `base + 1`; a stale value must surface as
    /// [`crate::error::ApiError::Conflict`].
    async fn update_page(&self, id: &PageId, update: &PageUpdate) -> ApiResult<Page>;
    /// Move a page to the trash.
    async fn delete_page(&self, id: &PageId) -> ApiResult<()>;
    /// Place a page under `new_parent`, at `position` among its children.
    async fn move_page(
        &self,
        id: &PageId,
        new_parent: &PageId,
        position: Position,
    ) -> ApiResult<()>;

    /// Move a page, and with it every page under it, relative to `target`,
    /// which may be in another space: the page then belongs to the target's
    /// space. Ids, versions, history, comments, attachments and labels stay
    /// with the pages. This is the dedicated move endpoint
    /// (`PUT rest/api/content/{id}/move/{position}/{target}`), never a copy.
    async fn move_page_to(
        &self,
        id: &PageId,
        position: MovePosition,
        target: &PageId,
    ) -> ApiResult<()> {
        let _ = (id, position, target);
        Err(crate::error::ApiError::unsupported(
            self.flavor(),
            "move a page to another space",
        ))
    }

    /// Whether the server can do [`Self::move_page_to`], asked without moving
    /// anything and without naming a real page in a write request. `page` is
    /// a real page that may be *viewed*, which is how a Data Center web
    /// session is opened.
    async fn probe_move(&self, page: &PageId) -> ApiResult<Probe> {
        let _ = page;
        Ok(Probe::Unknown)
    }

    /// The page titled exactly `title` in `space_key`, if there is one.
    async fn find_page_by_title(
        &self,
        space_key: &str,
        title: &str,
    ) -> ApiResult<Option<PageSummary>> {
        let _ = (space_key, title);
        Err(crate::error::ApiError::unsupported(
            self.flavor(),
            "look a page up by title",
        ))
    }

    /// The operations (`read`, `update`) a page restricts to named people or
    /// groups. Empty when it has no restrictions of its own.
    async fn page_restrictions(&self, id: &PageId) -> ApiResult<Vec<String>> {
        let _ = id;
        Ok(Vec::new())
    }

    /// What the signed-in user may do with a page (`read`, `update`, `delete`,
    /// `create`…), or `None` when the server does not say.
    async fn page_operations(&self, id: &PageId) -> ApiResult<Option<Vec<String>>> {
        let _ = id;
        Ok(None)
    }

    /// The labels on a page, by name.
    async fn get_labels(&self, id: &PageId) -> ApiResult<Vec<String>>;
    /// Put a label on a page.
    async fn add_label(&self, id: &PageId, label: &str) -> ApiResult<()>;
    /// Take a label off a page.
    async fn remove_label(&self, id: &PageId, label: &str) -> ApiResult<()>;

    /// The files attached to a page.
    async fn list_attachments(&self, id: &PageId) -> ApiResult<Vec<Attachment>>;
    /// Write an attachment's content to `dest`; returns how many bytes that was.
    async fn download_attachment(&self, attachment: &Attachment, dest: &Path) -> ApiResult<u64>;
    /// Attach a file to a page, as a new version of `existing` when that is given.
    async fn upload_attachment(
        &self,
        page: &PageId,
        file: &Path,
        existing: Option<&AttachmentId>,
    ) -> ApiResult<Attachment>;
    /// Delete an attachment, with all its versions.
    async fn delete_attachment(&self, id: &AttachmentId) -> ApiResult<()>;
    /// Where in `space` an attachment was added, or given a new version, in
    /// the last `minutes` minutes.
    ///
    /// An attachment has a version of its own, like a comment: attaching a
    /// file to a page — or uploading one while writing a comment on it —
    /// leaves the page's version alone. This is how `fetch` finds the
    /// unchanged pages whose attachments it has to list again. A deleted
    /// attachment is in no search result, so a deletion is not found this way.
    async fn recent_attachment_activity(
        &self,
        space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<ContentActivity> {
        let _ = (space, minutes);
        Err(crate::error::ApiError::unsupported(
            self.flavor(),
            "find recently changed attachments",
        ))
    }

    /// Every comment on a page: footer and inline, open and resolved.
    async fn list_comments(&self, page: &PageId) -> ApiResult<Vec<Comment>>;
    /// Where in `space` a comment was added or edited in the last `minutes`
    /// minutes.
    ///
    /// A comment has a version of its own: adding or editing one leaves its
    /// page's version alone, so a page listing cannot show it. This is how
    /// `fetch` finds the unchanged pages whose comments it has to read again.
    /// A deleted comment is in no search result, so a deletion is not found
    /// this way.
    async fn recent_comment_activity(
        &self,
        space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<CommentActivity> {
        let _ = (space, minutes);
        Err(crate::error::ApiError::unsupported(
            self.flavor(),
            "find recently changed comments",
        ))
    }
    /// Post a page comment, or a reply when `reply_to` names a comment.
    async fn add_footer_comment(
        &self,
        page: &PageId,
        body_storage: &str,
        reply_to: Option<&CommentId>,
    ) -> ApiResult<Comment>;
    /// Anchor a comment to `anchor.text`, the `match_index`-th of `match_count`
    /// occurrences in the page's text as the server extracts it.
    async fn add_inline_comment(
        &self,
        page: &PageId,
        anchor: &InlineAnchor,
        body_storage: &str,
    ) -> ApiResult<Comment>;
    /// Reply to an inline thread. Data Center keeps inline replies in its
    /// inline-comment API; elsewhere a reply is a reply.
    async fn add_inline_reply(
        &self,
        page: &PageId,
        parent: &CommentId,
        body_storage: &str,
    ) -> ApiResult<Comment> {
        self.add_footer_comment(page, body_storage, Some(parent))
            .await
    }
    /// Mark a comment thread as resolved.
    async fn resolve_comment(&self, id: &CommentId) -> ApiResult<()>;
    /// Replace a comment's body.
    async fn update_comment(
        &self,
        id: &CommentId,
        kind: CommentKind,
        body_storage: &str,
    ) -> ApiResult<()>;
    /// Delete a comment (and, as Confluence does it, its replies).
    async fn delete_comment(&self, id: &CommentId, kind: CommentKind) -> ApiResult<()>;

    /// People whose name matches `query`, for writing mentions.
    async fn search_users(&self, query: &str, limit: usize) -> ApiResult<Vec<User>>;

    /// The server's product version (`9.5.4`), when it says. Used to warn before
    /// relying on an undocumented API on a release confed was not tested with.
    async fn server_version(&self) -> ApiResult<Option<String>> {
        Ok(None)
    }

    /// Run a CQL query and return at most `limit` hits.
    async fn search_cql(&self, cql: &str, limit: usize) -> ApiResult<Vec<SearchResult>>;

    /// The history of a page, newest first, at most `limit` versions.
    async fn get_page_versions(&self, id: &PageId, limit: usize) -> ApiResult<Vec<PageVersion>>;
    /// A page as it was at `version`.
    async fn get_page_at_version(&self, id: &PageId, version: u32) -> ApiResult<Page>;

    /// The administration half of the API, where this client has one: users,
    /// groups and space permissions. `None` for a client without it.
    fn admin(&self) -> Option<&dyn AdminClient> {
        None
    }
}
