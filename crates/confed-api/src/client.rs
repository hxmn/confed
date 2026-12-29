//! The client contract that both flavors implement, and that the sync engine and the commands use.

use crate::admin::AdminClient;
use crate::error::{ApiError, ApiResult};
use crate::types::{
    Attachment, AttachmentId, BodyFormat, Capabilities, Comment, CommentActivity, CommentId,
    CommentKind, ContentActivity, Flavor, InlineAnchor, MovePosition, NewPage, NewSpace, Page,
    PageId, PageSummary, PageUpdate, PageVersion, Position, Probe, SearchResult, Space, SpaceId,
    User, UserReference,
};
use async_trait::async_trait;
use std::path::Path;

// Listings return a whole Vec, not a stream (ADR-0021#d25)
/// Everything confed asks of a Confluence server, the same on both flavors.
///
/// # Errors
///
/// Every method can fail with [`ApiError::Auth`], [`ApiError::Forbidden`], [`ApiError::Network`],
/// [`ApiError::RateLimited`], [`ApiError::Server`] or [`ApiError::Decode`], and with
/// [`ApiError::NotFound`] when what it names is not there. A method that a flavor has no API for
/// fails with [`ApiError::Unsupported`]. Other failures are named on the method.
#[async_trait]
pub trait ConfluenceClient: Send + Sync {
    /// What the connected server can do, known without asking it.
    fn capabilities(&self) -> &Capabilities;

    /// The flavor of the connected server.
    fn flavor(&self) -> Flavor {
        self.capabilities().flavor
    }

    /// The site's address as people open it, without a trailing slash.
    fn base_url(&self) -> &str;

    /// The address of a page for a browser, not for the API.
    fn page_url(&self, page: &PageId, space_key: &str) -> String;

    /// The account the credential belongs to.
    async fn whoami(&self) -> ApiResult<User>;

    /// The person a mention in page content refers to, whose name and profile the mention itself
    /// does not carry.
    async fn lookup_user(&self, reference: &UserReference) -> ApiResult<User>;

    /// The address of a person's profile page for a browser.
    fn user_profile_url(&self, user: &User) -> String;

    /// The space with this key.
    async fn get_space(&self, key: &str) -> ApiResult<Space>;

    /// The current spaces this account can see, at most `limit` of them.
    async fn list_spaces(&self, limit: Option<usize>) -> ApiResult<Vec<Space>>;

    /// The archived spaces, which [`Self::list_spaces`] leaves out.
    async fn list_archived_spaces(&self) -> ApiResult<Vec<Space>> {
        Ok(Vec::new())
    }

    /// The space with this key, whatever its status, or `None` when there is none this account can
    /// see.
    async fn find_space(&self, key: &str) -> ApiResult<Option<Space>> {
        match self.get_space(key).await {
            Ok(space) => Ok(Some(space)),
            Err(ApiError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Creates a space with its home page, and returns it as the server now has it.
    ///
    /// # Errors
    ///
    /// [`ApiError::SpaceRefused`] when the server refuses for a reason confed can name.
    async fn create_space(&self, new: &NewSpace) -> ApiResult<Space> {
        let _ = new;
        Err(ApiError::unsupported(self.flavor(), "create a space"))
    }

    /// Whether this account may create spaces, asked without creating one.
    async fn probe_create_space(&self) -> ApiResult<Probe> {
        Ok(Probe::Unknown)
    }

    /// Every current page in the space, without bodies.
    async fn list_pages(&self, space: &SpaceId) -> ApiResult<Vec<PageSummary>>;

    /// A page with its current body.
    async fn get_page(&self, id: &PageId, body: BodyFormat) -> ApiResult<Page>;

    /// What a Cloud container (`folder`, `whiteboard`, `database`) sits under, as `(kind, id)`, or
    /// `None` at the top of the space. Always `None` on a server without containers.
    async fn container_parent(
        &self,
        _kind: &str,
        _id: &str,
    ) -> ApiResult<Option<(String, String)>> {
        Ok(None)
    }

    /// A page's place and version without its body, for polling a page.
    async fn get_page_summary(&self, id: &PageId) -> ApiResult<PageSummary> {
        Ok(self.get_page(id, BodyFormat::Storage).await?.summary)
    }

    /// Creates a page and returns it as the server stored it.
    async fn create_page(&self, new: &NewPage) -> ApiResult<Page>;

    /// Saves a new version of a page and returns it as the server stored it.
    ///
    /// # Errors
    ///
    /// [`ApiError::Conflict`] when `update.version` is not the current version plus one.
    async fn update_page(&self, id: &PageId, update: &PageUpdate) -> ApiResult<Page>;

    /// Moves a page to the space's trash.
    async fn delete_page(&self, id: &PageId) -> ApiResult<()>;

    /// Moves a page under another parent in the same space.
    async fn move_page(
        &self,
        id: &PageId,
        new_parent: &PageId,
        position: Position,
    ) -> ApiResult<()>;

    /// Moves a page, and every page under it, relative to `target`, which may be in another space.
    /// Ids, versions, history, comments, attachments and labels stay with the pages.
    async fn move_page_to(
        &self,
        id: &PageId,
        position: MovePosition,
        target: &PageId,
    ) -> ApiResult<()> {
        let _ = (id, position, target);
        Err(ApiError::unsupported(
            self.flavor(),
            "move a page to another space",
        ))
    }

    /// Whether the server can do [`Self::move_page_to`], asked without moving anything. `page` is a
    /// real page, which may be viewed but is never named in a write request.
    async fn probe_move(&self, page: &PageId) -> ApiResult<Probe> {
        let _ = page;
        Ok(Probe::Unknown)
    }

    /// The page titled exactly `title` in a space, if there is one.
    async fn find_page_by_title(
        &self,
        space_key: &str,
        title: &str,
    ) -> ApiResult<Option<PageSummary>> {
        let _ = (space_key, title);
        Err(ApiError::unsupported(
            self.flavor(),
            "look a page up by title",
        ))
    }

    /// The operations (`read`, `update`) that a page itself restricts to named people or groups.
    /// Empty when it restricts none.
    async fn page_restrictions(&self, id: &PageId) -> ApiResult<Vec<String>> {
        let _ = id;
        Ok(Vec::new())
    }

    /// What the signed-in user may do with a page (`read`, `update`, `delete`, `create`), or `None`
    /// when the server does not say.
    async fn page_operations(&self, id: &PageId) -> ApiResult<Option<Vec<String>>> {
        let _ = id;
        Ok(None)
    }

    /// The labels of a page.
    async fn get_labels(&self, id: &PageId) -> ApiResult<Vec<String>>;

    /// Adds a label to a page. The server stores it in lowercase.
    async fn add_label(&self, id: &PageId, label: &str) -> ApiResult<()>;

    /// Removes a label from a page.
    async fn remove_label(&self, id: &PageId, label: &str) -> ApiResult<()>;

    /// The files attached to a page, at their current versions.
    async fn list_attachments(&self, id: &PageId) -> ApiResult<Vec<Attachment>>;

    /// Downloads an attachment to `dest` and returns its size in bytes.
    ///
    /// # Errors
    ///
    /// [`ApiError::Io`] when `dest` cannot be written.
    async fn download_attachment(&self, attachment: &Attachment, dest: &Path) -> ApiResult<u64>;

    /// Attaches `file` to a page, or saves it as a new version of `existing`.
    ///
    /// # Errors
    ///
    /// [`ApiError::Io`] when `file` cannot be read.
    async fn upload_attachment(
        &self,
        page: &PageId,
        file: &Path,
        existing: Option<&AttachmentId>,
    ) -> ApiResult<Attachment>;

    /// Deletes an attachment with all its versions.
    async fn delete_attachment(&self, id: &AttachmentId) -> ApiResult<()>;

    /// The pages in `space` where an attachment was added or replaced in the last `minutes`
    /// minutes. Such a change leaves the page's own version alone. A deletion is not found this
    /// way.
    async fn recent_attachment_activity(
        &self,
        space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<ContentActivity> {
        let _ = (space, minutes);
        Err(ApiError::unsupported(
            self.flavor(),
            "find recently changed attachments",
        ))
    }

    /// Every comment on a page, replies included.
    async fn list_comments(&self, page: &PageId) -> ApiResult<Vec<Comment>>;

    /// The pages in `space` where a comment was added or edited in the last `minutes` minutes. Such
    /// a change leaves the page's own version alone. A deletion is not found this way.
    async fn recent_comment_activity(
        &self,
        space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<CommentActivity> {
        let _ = (space, minutes);
        Err(ApiError::unsupported(
            self.flavor(),
            "find recently changed comments",
        ))
    }

    /// Comments on a page as a whole, or answers the comment `reply_to`.
    async fn add_footer_comment(
        &self,
        page: &PageId,
        body_storage: &str,
        reply_to: Option<&CommentId>,
    ) -> ApiResult<Comment>;

    /// Comments on `anchor.text`, the `match_index`-th of `match_count` occurrences in the page's
    /// text as the server extracts it.
    ///
    /// # Errors
    ///
    /// [`ApiError::Rejected`] when the selection does not match the page.
    async fn add_inline_comment(
        &self,
        page: &PageId,
        anchor: &InlineAnchor,
        body_storage: &str,
    ) -> ApiResult<Comment>;

    /// Answers a comment in an inline thread, which Data Center keeps apart from other comments.
    async fn add_inline_reply(
        &self,
        page: &PageId,
        parent: &CommentId,
        body_storage: &str,
    ) -> ApiResult<Comment> {
        self.add_footer_comment(page, body_storage, Some(parent))
            .await
    }

    /// Marks the thread a comment starts as resolved.
    async fn resolve_comment(&self, id: &CommentId) -> ApiResult<()>;

    /// Replaces the body of a comment.
    async fn update_comment(
        &self,
        id: &CommentId,
        kind: CommentKind,
        body_storage: &str,
    ) -> ApiResult<()>;

    /// Deletes a comment and its replies.
    async fn delete_comment(&self, id: &CommentId, kind: CommentKind) -> ApiResult<()>;

    /// People whose name matches `query`, for writing mentions.
    async fn search_users(&self, query: &str, limit: usize) -> ApiResult<Vec<User>>;

    /// The server's product version (`9.5.4`), or `None` when it does not say.
    async fn server_version(&self) -> ApiResult<Option<String>> {
        Ok(None)
    }

    /// The pages a CQL query finds, at most `limit` of them.
    async fn search_cql(&self, cql: &str, limit: usize) -> ApiResult<Vec<SearchResult>>;

    /// The latest versions of a page, newest first, at most `limit` of them.
    async fn get_page_versions(&self, id: &PageId, limit: usize) -> ApiResult<Vec<PageVersion>>;

    /// A page as it was at one version.
    async fn get_page_at_version(&self, id: &PageId, version: u32) -> ApiResult<Page>;

    /// The administration half of the API, or `None` for a client without it.
    fn admin(&self) -> Option<&dyn AdminClient> {
        None
    }
}
