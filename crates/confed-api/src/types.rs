//! Confluence's things as confed sees them, the same on both flavors.

use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! id_newtype {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            /// Wraps an id as the server gave it.
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }
            /// The id as the server gave it.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_string())
            }
        }
    };
}

id_newtype!(
    /// The content id of a page.
    PageId
);
id_newtype!(
    /// The content id of an attachment.
    AttachmentId
);
id_newtype!(
    /// The content id of a comment.
    CommentId
);

/// Which Confluence a site is. Cloud speaks REST v2, Data Center speaks REST v1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Flavor {
    /// Atlassian's hosted Confluence.
    Cloud,
    /// A self-hosted Data Center or Server installation.
    DataCenter,
}

impl Flavor {
    /// The name stored in a workspace and shown in JSON: `cloud` or `datacenter`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Flavor::Cloud => "cloud",
            Flavor::DataCenter => "datacenter",
        }
    }
}

impl fmt::Display for Flavor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Flavor {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "cloud" => Ok(Flavor::Cloud),
            "dc" | "datacenter" | "data-center" | "server" => Ok(Flavor::DataCenter),
            other => Err(format!(
                "unknown flavor `{other}` (expected `cloud` or `dc`)"
            )),
        }
    }
}

/// What the connected instance can do. Commands branch on capabilities, never on [`Flavor`], so
/// gaps are reported the same way everywhere (exit code 9).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Capabilities {
    /// The flavor these capabilities belong to.
    pub flavor: Flavor,
    /// Whether inline comments can be created through the API.
    pub inline_comment_create: bool,
    /// Whether comments can be resolved through the API; on Data Center, inline threads only.
    pub comment_resolve: bool,
    /// Whether bodies are available in Atlassian Document Format. Cloud only; confed syncs storage
    /// all the same.
    pub adf: bool,
    /// How many requests may be in flight at once, unless the user sets a limit.
    pub max_request_concurrency: usize,
}

impl Capabilities {
    /// What Confluence Cloud can do.
    #[must_use]
    pub fn cloud() -> Self {
        Self {
            flavor: Flavor::Cloud,
            inline_comment_create: true,
            comment_resolve: true,
            adf: true,
            max_request_concurrency: 4,
        }
    }

    /// What Confluence Data Center can do.
    #[must_use]
    pub fn data_center() -> Self {
        Self {
            flavor: Flavor::DataCenter,
            inline_comment_create: true,
            comment_resolve: true,
            adf: false,
            max_request_concurrency: 8,
        }
    }
}

/// The identity of a space. Cloud's v2 endpoints take the numeric id, Data Center's v1 the key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceId {
    /// The space key, such as `DOCS`; `~name` for a personal space.
    pub key: String,
    /// The server's numeric id, or `None` when it has not been looked up.
    pub numeric: Option<String>,
}

impl SpaceId {
    /// Identifies a space by its key alone.
    pub fn from_key(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            numeric: None,
        }
    }
}

/// A Confluence space.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Space {
    /// The key, and the numeric id when the server sent it.
    pub id: SpaceId,
    /// The display name; the key when the server sent no name.
    pub name: String,
    /// The type the server gives it, such as `global` or `personal`.
    pub kind: Option<String>,
    /// The page at the top of the space's tree, when it has one and the server says.
    pub homepage_id: Option<PageId>,
    /// `current` or `archived`, when the server says.
    #[serde(default)]
    pub status: Option<String>,
}

/// How a page's markup identifies a person. Which form appears depends on the flavor and on the age
/// of the content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UserReference {
    /// An Atlassian account id, the only identifier Cloud exposes.
    AccountId(String),
    /// Data Center's opaque key, as `ri:userkey` carries it.
    UserKey(String),
    /// A username, in older Data Center content.
    Username(String),
}

impl UserReference {
    /// The value as it appears in the markup, also the key of confed's cache of resolved people.
    #[must_use]
    pub fn value(&self) -> &str {
        match self {
            UserReference::AccountId(v)
            | UserReference::UserKey(v)
            | UserReference::Username(v) => v,
        }
    }

    /// The `ri:user` attribute this reference came from, without the prefix.
    #[must_use]
    pub fn attribute(&self) -> &'static str {
        match self {
            UserReference::AccountId(_) => "account-id",
            UserReference::UserKey(_) => "userkey",
            UserReference::Username(_) => "username",
        }
    }
}

/// A person with an account on the site.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct User {
    /// The Atlassian account id, on Cloud.
    pub account_id: Option<String>,
    /// Data Center's stable user key, as a mention in storage carries it.
    #[serde(default)]
    pub user_key: Option<String>,
    /// The login name, on Data Center; the user key when the server sent no name.
    pub username: Option<String>,
    /// The name to show. When the server sent none, the best identifier there is.
    pub display_name: String,
    /// The email address, or `None` when the person or the site hides it.
    pub email: Option<String>,
}

/// Where a page is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageStatus {
    /// Published and in the page tree.
    Current,
    /// Archived, and left out of the listing of current pages.
    Archived,
    /// An unpublished draft.
    Draft,
    /// In the space's trash, from where it can be restored.
    Trashed,
    /// Purged from the trash.
    Deleted,
}

impl PageStatus {
    /// The word both REST APIs use for the status.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            PageStatus::Current => "current",
            PageStatus::Archived => "archived",
            PageStatus::Draft => "draft",
            PageStatus::Trashed => "trashed",
            PageStatus::Deleted => "deleted",
        }
    }

    /// Reads the server's word for a status, in any case. An unknown word means
    /// [`PageStatus::Current`].
    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "archived" => PageStatus::Archived,
            "draft" => PageStatus::Draft,
            "trashed" => PageStatus::Trashed,
            "deleted" => PageStatus::Deleted,
            _ => PageStatus::Current,
        }
    }
}

/// Everything about a page except its body.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PageSummary {
    /// The server's content id, which never changes, not even in a move to another space.
    pub id: PageId,
    /// The title, unique within its space.
    pub title: String,
    /// The key of the space the page is in.
    pub space_key: String,
    /// The page above this one, or `None` at the top of the space and in a container.
    pub parent_id: Option<PageId>,
    /// The place among its siblings, when the server exposes it.
    pub position: Option<i64>,
    /// The current version, starting at 1.
    pub version: u32,
    /// Whether the page is current, archived, a draft or deleted.
    pub status: PageStatus,
    /// The labels, or `None` when the response carries none, as the Cloud page listing never does.
    /// That is not the same as a page without labels.
    pub labels: Option<Vec<String>>,
    /// The kind of the Cloud container the page sits in (`folder`, `whiteboard`, `database`), when
    /// it does not sit under a page. Such a page has no `parent_id` and is placed at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_parent: Option<String>,
    /// The id of that container, when the listing says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_id: Option<String>,
    /// Who saved the current version: an account id on Cloud, a display name on Data Center.
    pub author: Option<String>,
    /// When the page was created, as the server writes it (ISO 8601).
    pub created_at: Option<String>,
    /// When the current version was saved, as the server writes it (ISO 8601).
    pub updated_at: Option<String>,
}

/// A page with its body.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    /// Everything except the body.
    #[serde(flatten)]
    pub summary: PageSummary,
    /// The body in Confluence storage format (XHTML), which is the base of every merge.
    pub body_storage: String,
}

/// A page for [`crate::ConfluenceClient::create_page`].
#[derive(Clone, Debug, Default)]
pub struct NewPage {
    /// The space to create it in.
    pub space: SpaceId,
    /// The title, which no other page in the space may have.
    pub title: String,
    /// The page to create it under, or `None` for the top of the space.
    pub parent_id: Option<PageId>,
    /// The body in storage format.
    pub body_storage: String,
    /// The labels to give it.
    pub labels: Vec<String>,
}

/// A new version of a page, for [`crate::ConfluenceClient::update_page`].
#[derive(Clone, Debug)]
pub struct PageUpdate {
    /// The title of the new version; both APIs require it even when it does not change.
    pub title: String,
    /// The new body in storage format, or `None` to leave the body alone.
    pub body_storage: Option<String>,
    /// The number of the new version. The server accepts it only when it is the current version
    /// plus one.
    pub version: u32,
    /// The page to move it under, or `None` to leave it where it is.
    pub parent_id: Option<PageId>,
    /// The new status, or `None` to leave it as it is.
    pub status: Option<PageStatus>,
    /// The comment shown beside the version in the page history.
    pub message: Option<String>,
}

/// Where [`crate::ConfluenceClient::move_page`] puts a page among its new siblings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    /// Last under the new parent.
    Append,
    /// Just before the sibling with this content id.
    Before(u64),
    /// Just after the sibling with this content id.
    After(u64),
}

/// Where [`crate::ConfluenceClient::move_page_to`] puts a page, relative to its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MovePosition {
    /// As the target's last child.
    Append,
    /// As the target's sibling, just before it.
    Before,
    /// As the target's sibling, just after it.
    After,
}

impl MovePosition {
    /// The path segment the move endpoint takes.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            MovePosition::Append => "append",
            MovePosition::Before => "before",
            MovePosition::After => "after",
        }
    }
}

/// What asking a server for a capability found out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Probe {
    /// The server has it.
    Available,
    /// Data Center without the REST move endpoint; the web UI's undocumented move action works
    /// instead.
    WebAction,
    /// Data Center without the REST move endpoint, and its web move action refuses scripted
    /// requests.
    WebActionRefused,
    /// The server does not have it.
    Unavailable,
    /// The answer said neither: a proxy, an outage, or an unfamiliar server.
    Unknown,
}

impl Probe {
    /// The name used in JSON output, such as `web_action`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Probe::Available => "available",
            Probe::WebAction => "web_action",
            Probe::WebActionRefused => "web_action_refused",
            Probe::Unavailable => "unavailable",
            Probe::Unknown => "unknown",
        }
    }
}

/// The representation a page body is asked for in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyFormat {
    /// Confluence storage format (XHTML), the only one confed syncs.
    Storage,
}

/// A file attached to a page.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Attachment {
    /// The content id, which stays the same across versions of the file.
    pub id: AttachmentId,
    /// The page it is attached to.
    pub page_id: PageId,
    /// The name it was uploaded under. It comes from the server, so check it before using it as a
    /// path.
    pub filename: String,
    /// The MIME type the server stores for it.
    pub media_type: Option<String>,
    /// The size in bytes, when the server says.
    pub file_size: Option<u64>,
    /// The file's own version, separate from the page's.
    pub version: u32,
    /// Where to download it: an absolute URL, or a path on the server.
    pub download_url: String,
}

/// Which kind of thread a comment belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommentKind {
    /// A comment on the page as a whole.
    Footer,
    /// A comment attached to a piece of the page's text.
    Inline,
}

/// Where an inline comment attaches in the page text.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InlineAnchor {
    /// The highlighted text.
    pub text: String,
    /// Text just before the highlight, used to find it again; empty when not known.
    #[serde(default)]
    pub context_before: String,
    /// Text just after the highlight, used to find it again; empty when not known.
    #[serde(default)]
    pub context_after: String,
    /// The `ac:ref` of the comment's marker in the page storage, when the API exposes it.
    #[serde(default)]
    pub marker_ref: Option<String>,
    /// Whether the highlighted text can no longer be found in the body.
    #[serde(default)]
    pub orphaned: bool,
    /// When creating: which occurrence of `text` is meant, counted from 0. `None` when the text is
    /// unique.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_index: Option<usize>,
    /// When creating: how often `text` occurs on the page. `None` when the text is unique.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_count: Option<usize>,
}

/// A comment on a page.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Comment {
    /// The server's content id.
    pub id: CommentId,
    /// The page it is on.
    pub page_id: PageId,
    /// The comment it answers, or `None` when it starts a thread.
    pub parent_comment_id: Option<CommentId>,
    /// Whether it is on the page or on a piece of its text.
    pub kind: CommentKind,
    /// Who wrote it: an account id on Cloud, a display name on Data Center.
    pub author: Option<String>,
    /// When it was written, as the server writes it (ISO 8601).
    pub created_at: Option<String>,
    /// The body in storage format.
    pub body_storage: String,
    /// Whether its thread is resolved.
    pub resolved: bool,
    /// The text an inline comment is attached to. `None` for a footer comment and for a reply.
    pub anchor: Option<InlineAnchor>,
}

/// Which pages had a comment or an attachment changed recently, as far as the server can say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentActivity {
    /// The pages with one added or edited in the window.
    Pages(Vec<PageId>),
    /// More changes than the server will list: any page may be among them.
    Unbounded,
}

/// [`ContentActivity`], by its earlier name.
pub type CommentActivity = ContentActivity;

/// One version in a page's history.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PageVersion {
    /// The version number, starting at 1.
    pub number: u32,
    /// Who saved it: an account id on Cloud, a name on Data Center.
    pub author: Option<String>,
    /// When it was saved, as the server writes it (ISO 8601).
    pub when: Option<String>,
    /// The version comment, or `None` when none was given.
    pub message: Option<String>,
}

/// A page found by [`crate::ConfluenceClient::search_cql`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchResult {
    /// The page's content id.
    pub page_id: PageId,
    /// The title, without the search's highlighting.
    pub title: String,
    /// The key of the space it is in, when the answer names it.
    pub space_key: Option<String>,
    /// The page's address for a browser.
    pub url: String,
    /// The text around the match, without the search's highlighting.
    pub excerpt: Option<String>,
    /// The current version, when the server was asked to expand it.
    pub version: Option<u32>,
    /// Who last changed the page, when the server was asked to expand it.
    pub author: Option<String>,
    /// When the page last changed, as the server writes it.
    pub when: Option<String>,
}

/// A space for [`crate::ConfluenceClient::create_space`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSpace {
    /// The key to give it; no other space may have it.
    pub key: String,
    /// The display name.
    pub name: String,
    /// The description as plain text, the only representation both flavors take.
    pub description: Option<String>,
    /// Whether only its creator can see it.
    pub private: bool,
}

/// Why a server refused to create a space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceRefusal {
    /// Another space, be it current, archived or personal, has the key.
    KeyTaken,
    /// The server does not accept the key as a space key.
    InvalidKey,
    /// The account may not create spaces.
    NoPermission,
}

impl SpaceRefusal {
    /// The name used in JSON output, such as `key_taken`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            SpaceRefusal::KeyTaken => "key_taken",
            SpaceRefusal::InvalidKey => "invalid_key",
            SpaceRefusal::NoPermission => "no_permission",
        }
    }
}

/// A user for [`crate::AdminClient::create_user`].
#[derive(Clone, Debug)]
pub struct NewUser {
    /// The login name.
    pub username: String,
    /// The display name.
    pub full_name: String,
    /// The address the server writes to.
    pub email: String,
    /// The first password, or `None` to have the person set one from a mailed link.
    pub password: Option<crate::secret::Secret>,
    /// Whether the server mails the person about the account.
    pub notify: bool,
}

/// The profile fields an administrator may change.
#[derive(Clone, Debug, Default)]
pub struct UserUpdate {
    /// The new display name, or `None` to leave it alone.
    pub full_name: Option<String>,
    /// The new email address, or `None` to leave it alone.
    pub email: Option<String>,
}

/// A group of users.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    /// The name, which identifies the group on Data Center.
    pub name: String,
    /// The id that Cloud's write endpoints take; `None` on Data Center.
    pub id: Option<String>,
}

/// Who a space permission or role is for, as the caller names them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    /// A user, by username on Data Center and by account id on Cloud.
    User(String),
    /// A group, by name.
    Group(String),
    /// Everybody who is not signed in.
    Anonymous,
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Subject::User(user) => write!(f, "user {user}"),
            Subject::Group(group) => write!(f, "group {group}"),
            Subject::Anonymous => f.write_str("anonymous users"),
        }
    }
}

/// What kind of holder a permission or role has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrincipalKind {
    /// One user.
    User,
    /// A group of users.
    Group,
    /// Everybody who is not signed in.
    Anonymous,
    /// Anything else a server reports, such as Cloud's access classes.
    Other,
}

impl PrincipalKind {
    /// The name used in JSON output, such as `group`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            PrincipalKind::User => "user",
            PrincipalKind::Group => "group",
            PrincipalKind::Anonymous => "anonymous",
            PrincipalKind::Other => "other",
        }
    }
}

/// Who holds a permission or role, as the server reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    /// What kind of holder this is.
    pub kind: PrincipalKind,
    /// The user key, the account id or the Cloud group id; for a Data Center group, its name.
    pub id: Option<String>,
    /// A name to show, when one is known.
    pub name: Option<String>,
    /// The username of a Data Center user, which is how a [`Subject`] names them.
    #[serde(default)]
    pub username: Option<String>,
}

impl Principal {
    /// Everybody who is not signed in.
    #[must_use]
    pub fn anonymous() -> Self {
        Self {
            kind: PrincipalKind::Anonymous,
            id: None,
            name: None,
            username: None,
        }
    }

    /// The name when known, else the id, else the kind.
    #[must_use]
    pub fn label(&self) -> String {
        match (&self.name, &self.id) {
            (Some(name), _) => name.clone(),
            (None, Some(id)) => id.clone(),
            (None, None) => self.kind.as_str().to_string(),
        }
    }
}

/// One thing a space permission allows, written `target:key` (`space:read`, `page:create`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SpaceOperation {
    /// What it applies to, such as `space`, `page` or `comment`.
    pub target: String,
    /// What it allows there, such as `read` or `create`.
    pub key: String,
}

/// The operations Data Center's space permission API takes (9.1 and later), as `(target, key)`.
pub const DC_SPACE_OPERATIONS: &[(&str, &str)] = &[
    ("space", "read"),
    ("space", "administer"),
    ("space", "export"),
    ("space", "restrict"),
    ("space", "delete_own"),
    ("space", "delete_mail"),
    ("page", "create"),
    ("page", "delete"),
    ("blogpost", "create"),
    ("blogpost", "delete"),
    ("comment", "create"),
    ("comment", "delete"),
    ("attachment", "create"),
    ("attachment", "delete"),
];

/// The operations Cloud's v1 space permission API takes, as `(target, key)`. `space:delete` is
/// "delete own", `space:restrict_content` is "add/delete restrictions".
pub const CLOUD_SPACE_OPERATIONS: &[(&str, &str)] = &[
    ("space", "read"),
    ("space", "administer"),
    ("space", "export"),
    ("space", "restrict_content"),
    ("space", "delete"),
    ("page", "create"),
    ("page", "delete"),
    ("page", "archive"),
    ("blogpost", "create"),
    ("blogpost", "delete"),
    ("comment", "create"),
    ("comment", "delete"),
    ("attachment", "create"),
    ("attachment", "delete"),
];

/// The text given to [`SpaceOperation::parse`], which is not `target:key`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not an operation: write it as target:key, e.g. space:read")]
pub struct InvalidOperation(pub String);

impl SpaceOperation {
    /// An operation from its two parts, which are not checked.
    pub fn new(target: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            target: target.into(),
            key: key.into(),
        }
    }

    /// Reads `target:key`, as the command line writes it, in any case.
    ///
    /// # Errors
    ///
    /// [`InvalidOperation`] when the text is not two non-empty parts joined by a colon.
    pub fn parse(text: &str) -> Result<Self, InvalidOperation> {
        match text.trim().split_once(':') {
            Some((target, key)) if !target.trim().is_empty() && !key.trim().is_empty() => {
                Ok(Self::new(
                    target.trim().to_ascii_lowercase(),
                    key.trim().to_ascii_lowercase(),
                ))
            }
            _ => Err(InvalidOperation(text.to_string())),
        }
    }

    /// The operations that `flavor`'s space permission API accepts, as `(target, key)`.
    #[must_use]
    pub fn valid_for(flavor: Flavor) -> &'static [(&'static str, &'static str)] {
        match flavor {
            Flavor::Cloud => CLOUD_SPACE_OPERATIONS,
            Flavor::DataCenter => DC_SPACE_OPERATIONS,
        }
    }

    /// Whether `flavor`'s space permission API accepts this operation.
    #[must_use]
    pub fn is_valid_for(&self, flavor: Flavor) -> bool {
        Self::valid_for(flavor)
            .iter()
            .any(|(t, k)| *t == self.target && *k == self.key)
    }
}

impl fmt::Display for SpaceOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.target, self.key)
    }
}

/// One permission granted in a space.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpacePermission {
    /// The id that revoking it takes on Cloud; `None` on Data Center.
    pub id: Option<String>,
    /// Who holds it.
    pub principal: Principal,
    /// What it allows.
    pub operation: SpaceOperation,
}

/// How a site grants access to spaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoleMode {
    /// Permission by permission: Data Center, and Cloud before roles.
    Permissions,
    /// Both permissions and roles, on a Cloud site that is moving to roles.
    Transition,
    /// Roles only.
    Roles,
}

impl RoleMode {
    /// The name used in JSON output, such as `transition`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            RoleMode::Permissions => "permissions",
            RoleMode::Transition => "transition",
            RoleMode::Roles => "roles",
        }
    }

    /// Whether single permissions can be granted.
    #[must_use]
    pub fn grants_permissions(self) -> bool {
        matches!(self, RoleMode::Permissions | RoleMode::Transition)
    }

    /// Whether roles can be assigned.
    #[must_use]
    pub fn assigns_roles(self) -> bool {
        matches!(self, RoleMode::Roles | RoleMode::Transition)
    }
}

/// A role a Cloud space can assign: a named set of permissions.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpaceRole {
    /// The id that assigning it takes.
    pub id: String,
    /// The display name.
    pub name: String,
    /// `system` or `custom`.
    pub kind: Option<String>,
    /// What the role is for, when the site says.
    pub description: Option<String>,
}

/// A role held by somebody in a space.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoleAssignment {
    /// Who holds it.
    pub principal: Principal,
    /// The id of the [`SpaceRole`] they hold.
    pub role_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flavor_parsing_accepts_common_spellings() {
        for s in ["cloud", "CLOUD"] {
            assert_eq!(s.parse::<Flavor>().unwrap(), Flavor::Cloud);
        }
        for s in ["dc", "datacenter", "data-center", "server"] {
            assert_eq!(s.parse::<Flavor>().unwrap(), Flavor::DataCenter);
        }
        assert!("sharepoint".parse::<Flavor>().is_err());
    }

    #[test]
    fn capability_gaps_match_the_design() {
        let dc = Capabilities::data_center();
        assert!(
            dc.inline_comment_create,
            "through DC's inline-comment plugin API"
        );
        assert!(dc.comment_resolve, "inline threads, through the same API");
        assert!(!dc.adf);
        assert!(Capabilities::cloud().inline_comment_create);
    }

    #[test]
    fn operations_are_written_target_colon_key() {
        let op = SpaceOperation::parse(" Page:Create ").unwrap();
        assert_eq!(op, SpaceOperation::new("page", "create"));
        assert_eq!(op.to_string(), "page:create");
        assert!(SpaceOperation::parse("read").is_err());
        assert!(SpaceOperation::parse("space:").is_err());
    }

    #[test]
    fn each_flavor_accepts_its_own_operations() {
        let restrict = SpaceOperation::new("space", "restrict");
        assert!(restrict.is_valid_for(Flavor::DataCenter));
        assert!(!restrict.is_valid_for(Flavor::Cloud));
        let archive = SpaceOperation::new("page", "archive");
        assert!(archive.is_valid_for(Flavor::Cloud));
        assert!(!archive.is_valid_for(Flavor::DataCenter));
    }
}
