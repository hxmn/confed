//! Flavor-independent domain types. Both the Cloud (v2) and Data Center (v1)
//! clients map their wire formats onto these.

use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! id_newtype {
    ($name:ident) => {
        /// An identifier Confluence assigned.
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            /// Wrap an id as the server sent it.
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }
            /// The id as text.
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

id_newtype!(PageId);
id_newtype!(AttachmentId);
id_newtype!(CommentId);

/// Confluence flavor. Cloud speaks REST v2, Data Center speaks REST v1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Flavor {
    /// Confluence Cloud, hosted by Atlassian.
    Cloud,
    /// Confluence Data Center or Server, hosted by an organisation.
    DataCenter,
}

impl Flavor {
    /// The name used in configuration and JSON: `cloud` or `datacenter`.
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

/// What the connected instance can do. Commands branch on capabilities, never on
/// [`Flavor`] directly, so gaps are reported uniformly (exit code 9).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Capabilities {
    /// The kind of Confluence these belong to.
    pub flavor: Flavor,
    /// Creating inline comments through the API. On Data Center this is the
    /// private `rest/inlinecomments/1.0` plugin API, and creating one adds a
    /// page version.
    pub inline_comment_create: bool,
    /// Resolving comments through the API (on Data Center, inline threads only).
    pub comment_resolve: bool,
    /// Atlassian Document Format bodies available (Cloud only; confed still syncs storage).
    pub adf: bool,
    /// Default in-flight request ceiling for this flavor.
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

/// A space identity. v2 Cloud endpoints need the numeric id; v1 DC uses the key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceId {
    /// The space key, such as `DOCS`.
    pub key: String,
    /// The numeric id, which Cloud's v2 API needs.
    pub numeric: Option<String>,
}

impl SpaceId {
    /// An id with only the key known.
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
    /// Its key, and its numeric id when known.
    pub id: SpaceId,
    /// The display name.
    pub name: String,
    /// `global`, `personal` or another type the server names.
    pub kind: Option<String>,
    /// The page the space opens on.
    pub homepage_id: Option<PageId>,
    /// `current` or `archived`, when the server says.
    #[serde(default)]
    pub status: Option<String>,
}

/// How a page's markup identifies a person. Which one appears depends on the
/// flavor and on how old the content is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UserReference {
    /// Cloud, and the only identifier Cloud exposes.
    AccountId(String),
    /// Data Center's opaque key, what `ri:userkey` carries.
    UserKey(String),
    /// Older Data Center content.
    Username(String),
}

impl UserReference {
    /// The value as it appears in the markup, which is also how confed keys its
    /// cache of resolved people.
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

/// A Confluence user.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct User {
    /// The account id, on Cloud.
    pub account_id: Option<String>,
    /// Data Center's stable user key — what a mention in storage carries.
    #[serde(default)]
    pub user_key: Option<String>,
    /// The username, on Data Center.
    pub username: Option<String>,
    /// The name shown to people.
    pub display_name: String,
    /// The email address, when the server shares it.
    pub email: Option<String>,
}

/// The state of a page on the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageStatus {
    /// Published.
    Current,
    /// Archived: readable, but out of the page tree.
    Archived,
    /// A draft that was never published.
    Draft,
    /// In the trash.
    Trashed,
    /// Gone from the server.
    Deleted,
}

impl PageStatus {
    /// The name the REST API uses.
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

    /// Read the name the REST API uses; an unknown one counts as current.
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
    /// The page's id.
    pub id: PageId,
    /// The title, unique in its space.
    pub title: String,
    /// The key of the space it is in.
    pub space_key: String,
    /// The page above it, or `None` for a top-level page.
    pub parent_id: Option<PageId>,
    /// Sibling ordering when the server exposes it.
    pub position: Option<i64>,
    /// The current version number.
    pub version: u32,
    /// Its state on the server.
    pub status: PageStatus,
    /// `None` when the response does not carry labels — the Cloud page
    /// listing never does — which is not the same as a page with none.
    pub labels: Option<Vec<String>>,
    /// The kind of what the page sits under when it is not a page — a Cloud
    /// `folder`, `whiteboard` or `database`. confed syncs pages only, so such
    /// a page is placed as top-level, with `parent_id` empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_parent: Option<String>,
    /// That container's id, when the listing says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_id: Option<String>,
    /// Who wrote this version.
    pub author: Option<String>,
    /// When the page was created, in ISO 8601.
    pub created_at: Option<String>,
    /// When this version was saved, in ISO 8601.
    pub updated_at: Option<String>,
}

/// A page with its content.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    /// Everything about the page but its content.
    #[serde(flatten)]
    pub summary: PageSummary,
    /// Confluence storage format (XHTML). The merge base of record.
    pub body_storage: String,
}

/// A page to create.
#[derive(Clone, Debug, Default)]
pub struct NewPage {
    /// The space to create it in.
    pub space: SpaceId,
    /// The title, which must be free in the space.
    pub title: String,
    /// The page to put it under, or `None` for the top level.
    pub parent_id: Option<PageId>,
    /// The content, in storage format.
    pub body_storage: String,
    /// The labels to put on it.
    pub labels: Vec<String>,
}

/// An optimistic-concurrency update: `version` is the *new* version number,
/// which the server accepts only if it is exactly `base + 1`.
#[derive(Clone, Debug)]
pub struct PageUpdate {
    /// The title it should have.
    pub title: String,
    /// The new content in storage format, or `None` to leave it as it is.
    pub body_storage: Option<String>,
    /// The new version number: the current one plus one.
    pub version: u32,
    /// The page to move it under, or `None` to leave it in place.
    pub parent_id: Option<PageId>,
    /// The state to put it in, or `None` to leave it as it is.
    pub status: Option<PageStatus>,
    /// The version comment.
    pub message: Option<String>,
}

/// Where a page goes among its siblings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    /// Last among the children of its parent.
    Append,
    /// Just before the page with this id.
    Before(u64),
    /// Just after the page with this id.
    After(u64),
}

/// Where [`crate::ConfluenceClient::move_page_to`] puts a page, relative to its
/// target: as the target's last child, or as its sibling before or after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MovePosition {
    /// Last among the children of the target page.
    Append,
    /// Just before the target page.
    Before,
    /// Just after the target page.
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

/// What a capability probe found out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Probe {
    /// The server answered the way a server with the API does.
    Available,
    /// Data Center without the REST move endpoint: confed falls back to the
    /// web UI's move action, which is not a documented API.
    WebAction,
    /// Data Center without the REST move endpoint, whose web move action
    /// refuses scripted requests: its XSRF check passes neither
    /// `X-Atlassian-Token: no-check` nor a session token.
    WebActionRefused,
    /// The server answered the way a server without the API does.
    Unavailable,
    /// The answer said neither: a proxy, an outage, or an unfamiliar server.
    Unknown,
}

impl Probe {
    /// The name used in the JSON output.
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

/// Which form of a page's content to ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyFormat {
    /// The storage format, Confluence's own XHTML.
    Storage,
}

/// A file attached to a page.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Attachment {
    /// The attachment's id.
    pub id: AttachmentId,
    /// The page it is attached to.
    pub page_id: PageId,
    /// The file name.
    pub filename: String,
    /// The MIME type.
    pub media_type: Option<String>,
    /// The size in bytes.
    pub file_size: Option<u64>,
    /// The current version number.
    pub version: u32,
    /// Server-relative or absolute download path.
    pub download_url: String,
}

/// Where on a page a comment belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommentKind {
    /// Under the page.
    Footer,
    /// On a piece of the page's text.
    Inline,
}

/// Where an inline comment attaches in the page text.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InlineAnchor {
    /// The highlighted text itself.
    pub text: String,
    /// The text just before the highlighted text.
    #[serde(default)]
    pub context_before: String,
    /// The text just after the highlighted text.
    #[serde(default)]
    pub context_after: String,
    /// Confluence's own marker reference, when the API exposes it.
    #[serde(default)]
    pub marker_ref: Option<String>,
    /// True when the anchor text can no longer be found in the body.
    #[serde(default)]
    pub orphaned: bool,
    /// When creating: which occurrence of `text` on the page is meant, and how
    /// many there are. `None` means the text is unique.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_index: Option<usize>,
    /// How often the highlighted text occurs in the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_count: Option<usize>,
}

/// A comment on a page, or a reply to one.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Comment {
    /// The comment's id.
    pub id: CommentId,
    /// The page it is on.
    pub page_id: PageId,
    /// The comment it replies to, or `None` when it starts a thread.
    pub parent_comment_id: Option<CommentId>,
    /// Where on the page it belongs.
    pub kind: CommentKind,
    /// Who wrote it.
    pub author: Option<String>,
    /// When it was written, in ISO 8601.
    pub created_at: Option<String>,
    /// The text, in storage format.
    pub body_storage: String,
    /// Whether its thread is resolved.
    pub resolved: bool,
    /// Present for [`CommentKind::Inline`].
    pub anchor: Option<InlineAnchor>,
}

/// Where something a page carries beside its body — its comments, or its
/// attachments — changed recently, as far as the server can say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentActivity {
    /// The pages with one added or edited in the window.
    Pages(Vec<PageId>),
    /// More changes than the server will list: any page may be among them.
    Unbounded,
}

/// [`ContentActivity`], by the name it had while comments were all it described.
pub type CommentActivity = ContentActivity;

/// One version in the history of a page.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PageVersion {
    /// The version number, from 1.
    pub number: u32,
    /// Who saved it.
    pub author: Option<String>,
    /// When it was saved, in ISO 8601.
    pub when: Option<String>,
    /// The version comment.
    pub message: Option<String>,
}

/// One hit of a search.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchResult {
    /// The page that was found.
    pub page_id: PageId,
    /// Its title.
    pub title: String,
    /// The key of the space it is in.
    pub space_key: Option<String>,
    /// Its address on the server.
    pub url: String,
    /// The text around the match.
    pub excerpt: Option<String>,
    /// The current version, when the server was asked to expand it.
    pub version: Option<u32>,
    /// Who last changed the page, when the server was asked to expand it.
    pub author: Option<String>,
    /// When it last changed. Search reports this even without an expansion.
    pub when: Option<String>,
}

/// A space for [`crate::ConfluenceClient::create_space`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSpace {
    /// The key of the new space.
    pub key: String,
    /// The display name.
    pub name: String,
    /// Plain text: the only representation both flavors take.
    pub description: Option<String>,
    /// Visible to its creator only.
    pub private: bool,
}

/// Why a server refused to create a space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceRefusal {
    /// A space has the key already — current, archived or personal.
    KeyTaken,
    /// The server does not take the key as a space key.
    InvalidKey,
    /// The account may not create spaces.
    NoPermission,
}

impl SpaceRefusal {
    /// The name used in the JSON output, such as `key_taken`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            SpaceRefusal::KeyTaken => "key_taken",
            SpaceRefusal::InvalidKey => "invalid_key",
            SpaceRefusal::NoPermission => "no_permission",
        }
    }
}

/// A user for [`crate::ConfluenceClient::create_user`]. Without a password
/// the server mails the person a link to set one, which `notify` asks for.
#[derive(Clone, Debug)]
pub struct NewUser {
    /// The name to sign in with.
    pub username: String,
    /// The name shown to people.
    pub full_name: String,
    /// The email address.
    pub email: String,
    /// The first password, or `None` when the user sets one themselves.
    pub password: Option<crate::secret::Secret>,
    /// Email the user a link to set a password.
    pub notify: bool,
}

/// The profile fields an administrator may change; `None` leaves one alone.
#[derive(Clone, Debug, Default)]
pub struct UserUpdate {
    /// The new full name, or `None` to keep it.
    pub full_name: Option<String>,
    /// The new email address, or `None` to keep it.
    pub email: Option<String>,
}

/// A user group. Data Center knows a group by its name; Cloud also gives it an
/// id, which its write endpoints take.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    /// The group's name.
    pub name: String,
    /// The group's id, on Cloud.
    pub id: Option<String>,
}

/// Who a space permission or role is for, as the caller names them: a user by
/// username on Data Center and by account id on Cloud, a group by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    /// A user: the username on Data Center, the account id on Cloud.
    User(String),
    /// A group, by name.
    Group(String),
    /// Anyone, signed in or not.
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

/// The kind of subject a permission belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrincipalKind {
    /// A person.
    User,
    /// A group of people.
    Group,
    /// Anyone, signed in or not.
    Anonymous,
    /// Anything else a server reports (Cloud's access classes).
    Other,
}

impl PrincipalKind {
    /// The name used in the JSON output.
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

/// Who a permission or role is for, as the server reports it: an id (the
/// userkey or account id, or a Cloud group id; a Data Center group's name), a
/// name to show when one is known, and for a Data Center user the username,
/// which is how a [`Subject`] names them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    /// Whether it is a user, a group or anyone.
    pub kind: PrincipalKind,
    /// The account or group id, on Cloud.
    pub id: Option<String>,
    /// The name shown to people.
    pub name: Option<String>,
    /// The username, on Data Center.
    #[serde(default)]
    pub username: Option<String>,
}

impl Principal {
    /// The principal that stands for anyone.
    #[must_use]
    pub fn anonymous() -> Self {
        Self {
            kind: PrincipalKind::Anonymous,
            id: None,
            name: None,
            username: None,
        }
    }

    /// The name when known, else the id.
    #[must_use]
    pub fn label(&self) -> String {
        match (&self.name, &self.id) {
            (Some(name), _) => name.clone(),
            (None, Some(id)) => id.clone(),
            (None, None) => self.kind.as_str().to_string(),
        }
    }
}

/// One thing a space permission allows: an operation on a kind of content,
/// written `target:key` (`space:read`, `page:create`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SpaceOperation {
    /// What is acted on, such as `space`, `page` or `comment`.
    pub target: String,
    /// What is done to it, such as `read` or `create`.
    pub key: String,
}

/// The operations Data Center's space permission API takes (9.1+).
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

/// The operations Cloud's v1 space permission API takes. `space:delete` is
/// "delete own", `space:restrict_content` "add/delete restrictions".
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

/// Text that is not `target:key`, as [`SpaceOperation::parse`] takes it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not an operation: write it as target:key, e.g. space:read")]
pub struct InvalidOperation(pub String);

impl SpaceOperation {
    /// The operation `key` on `target`.
    pub fn new(target: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            target: target.into(),
            key: key.into(),
        }
    }

    /// `target:key`, as the command line writes it.
    ///
    /// # Errors
    ///
    /// Returns an error when `s` is not a pair such as `space:read`.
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

    /// The operations `flavor`'s space permission API accepts.
    #[must_use]
    pub fn valid_for(flavor: Flavor) -> &'static [(&'static str, &'static str)] {
        match flavor {
            Flavor::Cloud => CLOUD_SPACE_OPERATIONS,
            Flavor::DataCenter => DC_SPACE_OPERATIONS,
        }
    }

    /// Whether this flavor knows the operation.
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

/// One permission granted in a space. `id` is Cloud's, which revoking it takes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpacePermission {
    /// The permission's id, on Cloud.
    pub id: Option<String>,
    /// Who has it.
    pub principal: Principal,
    /// What it allows.
    pub operation: SpaceOperation,
}

/// How a site grants space access. Data Center, and Cloud before roles, grant
/// permissions one by one; a Cloud site on roles assigns a role instead, and
/// one in transition takes both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoleMode {
    /// Permissions are granted one by one.
    Permissions,
    /// Both work while the site moves to roles.
    Transition,
    /// Permissions come only from roles.
    Roles,
}

impl RoleMode {
    /// The name used in the JSON output.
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
    /// The role's id.
    pub id: String,
    /// The role's name.
    pub name: String,
    /// `system` or `custom`.
    pub kind: Option<String>,
    /// What the role is for.
    pub description: Option<String>,
}

/// A role given to someone in a space.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoleAssignment {
    /// Who has the role.
    pub principal: Principal,
    /// The id of the role.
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
