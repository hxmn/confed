//! The REST v1 formats and calls that both flavors use: Data Center for everything, Cloud for what
//! v2 does not have, such as search, label writes and attachment uploads.

use super::{display_url_space, strip_highlight_markers, Id};
use crate::error::{ApiError, ApiResult};
use crate::http::Http;
use crate::paginate::{collect_offset, OffsetPage};
use crate::types::{
    AttachmentId, CommentId, CommentKind, ContentActivity, Flavor, InlineAnchor, MovePosition,
    PageId, PageStatus, PageSummary, PageVersion, Probe, SpaceId,
};
use serde::Deserialize;

/// The attachment in the answer to an upload, whichever of the two shapes it has. `page` is the
/// page it was uploaded to, for an answer that does not name it.
///
/// # Errors
///
/// [`ApiError::Decode`] when the answer holds no attachment.
// One shape for a new file, another for a new version of one (SPEC-0002#s8)
pub fn attachment_from_response(
    value: serde_json::Value,
    page: &PageId,
) -> ApiResult<crate::types::Attachment> {
    let object = match value {
        serde_json::Value::Object(mut map) => match map.remove("results") {
            Some(serde_json::Value::Array(mut items)) if !items.is_empty() => items.remove(0),
            Some(other) => {
                map.insert("results".to_string(), other);
                serde_json::Value::Object(map)
            }
            None => serde_json::Value::Object(map),
        },
        other => other,
    };
    let content: Content = serde_json::from_value(object).map_err(|e| ApiError::Decode {
        context: "attachment upload".to_string(),
        source: e,
    })?;
    Ok(content.into_attachment(page))
}

/// A person, as v1 describes one.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    /// The login name; Data Center only.
    #[serde(default)]
    pub username: Option<String>,
    /// The user key a mention carries; Data Center only.
    #[serde(default)]
    pub user_key: Option<String>,
    /// The Atlassian account id; Cloud only.
    #[serde(default)]
    pub account_id: Option<String>,
    /// The name to show, when it was sent.
    #[serde(default)]
    pub display_name: Option<String>,
    /// The name Cloud shows to people who may not see the display name.
    #[serde(default)]
    pub public_name: Option<String>,
    /// The email address, when the site shows it.
    #[serde(default)]
    pub email: Option<String>,
}

/// One hit of a search for people.
#[derive(Debug, Default, Deserialize)]
pub struct UserHit {
    /// The person found, or `None` for a hit of another kind.
    #[serde(default)]
    pub user: Option<User>,
}

/// The people whose full name matches `query`, at most `limit` of them.
///
/// # Errors
///
/// Any failure of the request, except that a server with neither search endpoint finds nobody.
pub async fn search_users(
    http: &Http,
    query: &str,
    limit: usize,
) -> ApiResult<Vec<crate::types::User>> {
    let q = query.replace('\\', "\\\\").replace('"', "\\\"");
    let attempts = [
        ("rest/api/search/user", format!("user.fullname ~ \"{q}\"")),
        (
            "rest/api/search",
            format!("type = user and user.fullname ~ \"{q}\""),
        ),
    ];
    for (endpoint, cql) in attempts {
        let found: ApiResult<serde_json::Value> = http
            .get_json(
                endpoint,
                &[("cql", cql), ("limit", limit.max(1).to_string())],
            )
            .await;
        match found {
            Ok(value) => {
                let hits: Vec<UserHit> =
                    serde_json::from_value(value["results"].clone()).unwrap_or_default();
                return Ok(hits
                    .into_iter()
                    .filter_map(|h| h.user)
                    .map(User::into_domain)
                    .collect());
            }
            // Older releases answer only the general search (SPEC-0003#s6)
            Err(ApiError::NotFound(_) | ApiError::Server { status: 400, .. }) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Vec::new())
}

impl User {
    /// The person with the best name the answer has for them.
    #[must_use]
    pub fn into_domain(self) -> crate::types::User {
        let display_name = self
            .display_name
            .or_else(|| self.public_name.clone())
            .or_else(|| self.username.clone())
            .or_else(|| self.account_id.clone())
            .unwrap_or_else(|| "unknown".to_string());
        crate::types::User {
            account_id: self.account_id,
            user_key: self.user_key.clone(),
            username: self.username.or(self.user_key),
            display_name,
            email: self.email,
        }
    }
}

/// A version of a page, comment or attachment.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    /// The version number, starting at 1.
    #[serde(default)]
    pub number: Option<u32>,
    /// Who saved it, when the server says.
    #[serde(default)]
    pub by: Option<User>,
    /// When it was saved (ISO 8601).
    #[serde(default)]
    pub when: Option<String>,
    /// The version comment; empty when none was given.
    #[serde(default)]
    pub message: Option<String>,
}

impl Version {
    /// The version as an entry of a page's history.
    #[must_use]
    pub fn into_domain(self) -> PageVersion {
        PageVersion {
            number: self.number.unwrap_or(1),
            author: self.by.and_then(|u| u.display_name.or(u.username)),
            when: self.when,
            message: self.message.filter(|m| !m.is_empty()),
        }
    }
}

/// A body in one representation.
#[derive(Debug, Deserialize)]
pub struct BodyValue {
    /// The markup.
    #[serde(default)]
    pub value: Option<String>,
}

/// The representations of a body that were expanded.
#[derive(Debug, Default, Deserialize)]
pub struct Body {
    /// The body in storage format, when `body.storage` was expanded.
    #[serde(default)]
    pub storage: Option<BodyValue>,
}

/// A label on a page.
#[derive(Debug, Deserialize)]
pub struct Label {
    /// The label's text.
    #[serde(default)]
    pub name: Option<String>,
    /// The label's namespace: `global` for an ordinary label.
    #[serde(default)]
    pub prefix: Option<String>,
}

/// The labels of a page, as an expansion gives them.
#[derive(Debug, Default, Deserialize)]
pub struct LabelPage {
    /// The labels.
    #[serde(default)]
    pub results: Vec<Label>,
}

/// The `metadata` expansion of a page.
#[derive(Debug, Default, Deserialize)]
pub struct Metadata {
    /// The labels, when `metadata.labels` was expanded.
    #[serde(default)]
    pub labels: Option<LabelPage>,
}

/// What an inline comment is attached to.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineProperties {
    /// The text that was selected.
    #[serde(default)]
    pub original_selection: Option<String>,
    /// The `ac:ref` of the comment's marker in the page storage.
    #[serde(default)]
    pub marker_ref: Option<String>,
    /// The selected text, by the name some releases give it.
    #[serde(default)]
    pub original_text: Option<String>,
}

/// Whether a comment thread is settled.
#[derive(Debug, Default, Deserialize)]
pub struct Resolution {
    /// `open`, `resolved` or `dangling`; dangling when the commented text is gone.
    #[serde(default)]
    pub status: Option<String>,
}

/// What only some kinds of content have.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Extensions {
    /// An attachment's media type.
    #[serde(default)]
    pub media_type: Option<String>,
    /// An attachment's size in bytes.
    #[serde(default)]
    pub file_size: Option<u64>,
    /// What a comment is attached to; only an inline comment has it.
    #[serde(default)]
    pub inline_properties: Option<InlineProperties>,
    /// Whether a comment's thread is settled.
    #[serde(default)]
    pub resolution: Option<Resolution>,
    /// Where a comment is: `inline` or `footer`.
    #[serde(default)]
    pub location: Option<String>,
}

/// How content came to be.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    /// Who created it.
    #[serde(default)]
    pub created_by: Option<User>,
    /// When it was created (ISO 8601).
    #[serde(default)]
    pub created_date: Option<String>,
}

/// The `_links` of a piece of content.
#[derive(Debug, Default, Deserialize)]
pub struct Links {
    /// Where to download an attachment.
    #[serde(default)]
    pub download: Option<String>,
    /// The address for a browser, relative to `base`.
    #[serde(default)]
    pub webui: Option<String>,
    /// The site address that the other links start from.
    #[serde(default)]
    pub base: Option<String>,
}

/// Content named inside other content: an ancestor or a container.
#[derive(Debug, Deserialize)]
pub struct Ref {
    /// The content id.
    #[serde(default)]
    pub id: Option<Id>,
    /// The content type, such as `page` or `comment`.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
}

/// A space, as v1 describes one.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Space {
    /// The numeric id.
    #[serde(default)]
    pub id: Option<Id>,
    /// The space key.
    #[serde(default)]
    pub key: Option<String>,
    /// The display name.
    #[serde(default)]
    pub name: Option<String>,
    /// The type, such as `global` or `personal`.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// The home page, when `homepage` was expanded.
    #[serde(default)]
    pub homepage: Option<Box<Content>>,
    /// `current` or `archived`, in upper or lower case.
    #[serde(default)]
    pub status: Option<String>,
}

impl Space {
    /// The space; its name falls back to the key.
    #[must_use]
    pub fn into_domain(self) -> crate::types::Space {
        let key = self.key.unwrap_or_default();
        crate::types::Space {
            id: SpaceId {
                key: key.clone(),
                numeric: self.id.map(|i| i.as_string()),
            },
            name: self.name.unwrap_or_else(|| key.clone()),
            kind: self.kind,
            homepage_id: self.homepage.map(|h| PageId::new(h.id.as_string())),
            status: self.status.map(|s| s.to_ascii_lowercase()),
        }
    }
}

/// Anything `rest/api/content` serves: a page, a comment or an attachment.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Content {
    /// The content id.
    pub id: Id,
    /// The content type: `page`, `comment` or `attachment`.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// `current`, `archived`, `draft` or `trashed`.
    #[serde(default)]
    pub status: Option<String>,
    /// A page's title, or an attachment's file name.
    #[serde(default)]
    pub title: Option<String>,
    /// The space it is in, when expanded.
    #[serde(default)]
    pub space: Option<Space>,
    /// The current version, when expanded.
    #[serde(default)]
    pub version: Option<Version>,
    /// What it sits under, topmost first, when expanded.
    #[serde(default)]
    pub ancestors: Option<Vec<Ref>>,
    /// The body, when expanded.
    #[serde(default)]
    pub body: Option<Body>,
    /// The labels, when expanded.
    #[serde(default)]
    pub metadata: Option<Metadata>,
    /// What only this type of content has.
    #[serde(default)]
    pub extensions: Option<Extensions>,
    /// Who created it and when, when expanded.
    #[serde(default)]
    pub history: Option<History>,
    /// What a comment or an attachment is on, when expanded.
    #[serde(default)]
    pub container: Option<Ref>,
    /// Its addresses.
    #[serde(rename = "_links", default)]
    pub links: Option<Links>,
}

impl Content {
    fn body_storage(&self) -> String {
        self.body
            .as_ref()
            .and_then(|b| b.storage.as_ref())
            .and_then(|s| s.value.clone())
            .unwrap_or_default()
    }

    fn labels(&self) -> Option<Vec<String>> {
        self.metadata
            .as_ref()
            .and_then(|m| m.labels.as_ref())
            .map(|l| l.results.iter().filter_map(|x| x.name.clone()).collect())
    }

    fn parent_id(&self) -> Option<PageId> {
        self.ancestors
            .as_ref()?
            .iter()
            .rfind(|a| a.kind.as_deref().is_none_or(|k| k != "comment"))?
            .id
            .as_ref()
            .map(|i| PageId::new(i.as_string()))
    }

    fn parent_comment_id(&self) -> Option<CommentId> {
        self.ancestors
            .as_ref()?
            .iter()
            .rfind(|a| a.kind.as_deref() != Some("page"))?
            .id
            .as_ref()
            .map(|i| CommentId::new(i.as_string()))
    }

    fn author(&self) -> Option<String> {
        self.version
            .as_ref()
            .and_then(|v| v.by.as_ref())
            .and_then(|u| u.display_name.clone().or_else(|| u.username.clone()))
            .or_else(|| {
                self.history
                    .as_ref()
                    .and_then(|h| h.created_by.as_ref())
                    .and_then(|u| u.display_name.clone().or_else(|| u.username.clone()))
            })
    }

    /// The key of the space it is in, when expanded.
    #[must_use]
    pub fn space_key(&self) -> Option<String> {
        self.space.as_ref().and_then(|s| s.key.clone())
    }

    /// The page without its body. `fallback_space` is the space asked about, for an answer that
    /// does not name one.
    pub fn summary(&self, fallback_space: &str) -> PageSummary {
        PageSummary {
            id: PageId::new(self.id.as_string()),
            title: self.title.clone().unwrap_or_default(),
            space_key: self
                .space_key()
                .unwrap_or_else(|| fallback_space.to_string()),
            parent_id: self.parent_id(),
            position: None,
            version: self.version.as_ref().and_then(|v| v.number).unwrap_or(1),
            status: self
                .status
                .as_deref()
                .map_or(PageStatus::Current, PageStatus::parse),
            labels: self.labels(),
            author: self.author(),
            created_at: self.history.as_ref().and_then(|h| h.created_date.clone()),
            updated_at: self.version.as_ref().and_then(|v| v.when.clone()),
            container_parent: None,
            container_id: None,
        }
    }

    /// The page with its body. `fallback_space` is the space asked about, for an answer that does
    /// not name one.
    #[must_use]
    pub fn into_page(self, fallback_space: &str) -> crate::types::Page {
        let summary = self.summary(fallback_space);
        crate::types::Page {
            summary,
            body_storage: self.body_storage(),
        }
    }

    /// The attachment. `fallback_page` is the page asked about, for an answer that does not name
    /// one.
    #[must_use]
    pub fn into_attachment(self, fallback_page: &PageId) -> crate::types::Attachment {
        let ext = self.extensions.unwrap_or_default();
        let page_id = self
            .container
            .and_then(|c| c.id)
            .map_or_else(|| fallback_page.clone(), |i| PageId::new(i.as_string()));
        crate::types::Attachment {
            id: AttachmentId::new(self.id.as_string()),
            page_id,
            filename: self.title.unwrap_or_default(),
            media_type: ext.media_type,
            file_size: ext.file_size,
            version: self.version.and_then(|v| v.number).unwrap_or(1),
            download_url: self.links.and_then(|l| l.download).unwrap_or_default(),
        }
    }

    /// The comment. `fallback_page` is the page asked about, for an answer that does not name one.
    #[must_use]
    pub fn into_comment(self, fallback_page: &PageId) -> crate::types::Comment {
        let author = self.author();
        let created_at = self
            .history
            .as_ref()
            .and_then(|h| h.created_date.clone())
            .or_else(|| self.version.as_ref().and_then(|v| v.when.clone()));
        let body_storage = self.body_storage();
        let parent_comment_id = self.parent_comment_id();
        let page_id = self
            .container
            .as_ref()
            .and_then(|c| c.id.as_ref())
            .map_or_else(|| fallback_page.clone(), |i| PageId::new(i.as_string()));

        let ext = self.extensions.unwrap_or_default();
        let resolved = ext
            .resolution
            .as_ref()
            .and_then(|r| r.status.as_deref())
            .is_some_and(|s| s.eq_ignore_ascii_case("resolved"));
        let (kind, anchor) = match ext.inline_properties {
            // Only an inline comment has the properties, a reply's are empty (SPEC-0003#s7)
            Some(_) if parent_comment_id.is_some() => (CommentKind::Inline, None),
            Some(props) => {
                let text = props
                    .original_selection
                    .or(props.original_text)
                    .unwrap_or_default();
                let orphaned = text.is_empty()
                    || ext
                        .resolution
                        .as_ref()
                        .and_then(|r| r.status.as_deref())
                        .is_some_and(|s| s.eq_ignore_ascii_case("dangling"));
                (
                    CommentKind::Inline,
                    Some(InlineAnchor {
                        text,
                        context_before: String::new(),
                        context_after: String::new(),
                        marker_ref: props.marker_ref,
                        orphaned,
                        ..Default::default()
                    }),
                )
            }
            None => (CommentKind::Footer, None),
        };

        crate::types::Comment {
            id: CommentId::new(self.id.as_string()),
            page_id,
            parent_comment_id,
            kind,
            author,
            created_at,
            body_storage,
            resolved,
            anchor,
        }
    }
}

/// What a search hit is in.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchContainer {
    /// The container's title, such as the space's name.
    #[serde(default)]
    pub title: Option<String>,
    /// The container's address on the site, which carries the space key.
    #[serde(default)]
    pub display_url: Option<String>,
}

/// What a search must expand for a hit to carry its version, author and space.
pub const SEARCH_EXPAND: &str = "content.version,content.space";

/// One hit of a CQL search.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    /// The content found, or `None` for a hit of another kind, such as a person.
    #[serde(default)]
    pub content: Option<Content>,
    /// The title, with the matched terms marked.
    #[serde(default)]
    pub title: Option<String>,
    /// The text around the match, with the matched terms marked.
    #[serde(default)]
    pub excerpt: Option<String>,
    /// The address, relative to the site.
    #[serde(default)]
    pub url: Option<String>,
    /// When the content last changed; sent even when nothing is expanded.
    #[serde(default)]
    pub last_modified: Option<String>,
    /// The space the content is in.
    #[serde(default)]
    pub result_global_container: Option<SearchContainer>,
}

impl SearchResult {
    /// The page found, or `None` for a hit that is not content. `resolve_url` turns the hit's
    /// relative address into one a browser can open.
    pub fn into_domain(
        self,
        resolve_url: impl Fn(&str) -> String,
    ) -> Option<crate::types::SearchResult> {
        let content = self.content?;
        let space_key = content.space_key().or_else(|| {
            self.result_global_container
                .as_ref()
                .and_then(|c| c.display_url.as_deref())
                .and_then(display_url_space)
        });
        let title = content
            .title
            .clone()
            .filter(|t| !t.is_empty())
            .or_else(|| self.title.as_deref().map(strip_highlight_markers))
            .unwrap_or_default();
        Some(crate::types::SearchResult {
            page_id: PageId::new(content.id.as_string()),
            title,
            space_key,
            url: self.url.as_deref().map(&resolve_url).unwrap_or_default(),
            excerpt: self
                .excerpt
                .as_deref()
                .map(strip_highlight_markers)
                .filter(|e| !e.trim().is_empty()),
            version: content.version.as_ref().and_then(|v| v.number),
            author: content.author(),
            when: content
                .version
                .as_ref()
                .and_then(|v| v.when.clone())
                .or(self.last_modified),
        })
    }
}

/// What a search for comments or attachments must expand for a hit to name the page it is on.
pub const COMMENT_SEARCH_EXPAND: &str = "content.container";

const MAX_ACTIVITY_HITS: usize = 2_000;

fn recent_content_cql(space_key: &str, kind: &str, minutes: u64) -> String {
    let minutes = minutes.max(1);
    // The age is on the server's clock; a date would be in the caller's zone (SPEC-0002#s9)
    let age = match minutes {
        m if m <= 2 * 24 * 60 => format!("-{m}m"),
        m if m <= 60 * 24 * 60 => format!("-{}h", m.div_ceil(60)),
        m => format!("-{}d", m.div_ceil(24 * 60)),
    };
    let space = space_key.replace('\\', "\\\\").replace('"', "\\\"");
    format!("space = \"{space}\" and type = {kind} and lastmodified >= now(\"{age}\")")
}

/// The CQL query for the comments of a space added or edited in the last `minutes`.
#[must_use]
pub fn recent_comments_cql(space_key: &str, minutes: u64) -> String {
    recent_content_cql(space_key, "comment", minutes)
}

/// The CQL query for the attachments of a space added or replaced in the last `minutes`.
#[must_use]
pub fn recent_attachments_cql(space_key: &str, minutes: u64) -> String {
    recent_content_cql(space_key, "attachment", minutes)
}

/// The pages of a space with a comment added or edited in the last `minutes`.
/// [`ContentActivity::Unbounded`] when there are too many to list, or one cannot be placed on a
/// page.
///
/// # Errors
///
/// Any failure of the search, or of looking up what a hit is on.
pub async fn recent_comment_activity(
    http: &Http,
    space_key: &str,
    minutes: u64,
) -> ApiResult<ContentActivity> {
    recent_activity(http, space_key, "comment", minutes).await
}

/// The pages of a space with an attachment added or replaced in the last `minutes`, a file uploaded
/// with a comment included. [`ContentActivity::Unbounded`] when there are too many to list, or one
/// cannot be placed on a page.
///
/// # Errors
///
/// Any failure of the search, or of looking up what a hit is on.
pub async fn recent_attachment_activity(
    http: &Http,
    space_key: &str,
    minutes: u64,
) -> ApiResult<ContentActivity> {
    recent_activity(http, space_key, "attachment", minutes).await
}

async fn look_up_container(http: &Http, id: &Id) -> ApiResult<Option<Ref>> {
    let content: Content = http
        .get_json(
            &format!("rest/api/content/{id}"),
            &[("expand", "container".to_string())],
        )
        .await?;
    Ok(content.container)
}

async fn recent_activity(
    http: &Http,
    space_key: &str,
    kind: &str,
    minutes: u64,
) -> ApiResult<ContentActivity> {
    let hits: Vec<SearchResult> = collect_offset(
        http,
        "rest/api/search",
        &[
            ("cql", recent_content_cql(space_key, kind, minutes)),
            ("expand", COMMENT_SEARCH_EXPAND.to_string()),
        ],
        100,
        Some(MAX_ACTIVITY_HITS + 1),
    )
    .await?;
    if hits.len() > MAX_ACTIVITY_HITS {
        return Ok(ContentActivity::Unbounded);
    }

    let mut pages: Vec<PageId> = Vec::new();
    for content in hits.into_iter().filter_map(|hit| hit.content) {
        if content.kind.as_deref().is_some_and(|k| k != kind) {
            continue;
        }
        let container = match content.container {
            Some(container) => container,
            None => match look_up_container(http, &content.id).await {
                Ok(Some(container)) => container,
                // A change that cannot be placed may be on any page (ADR-0021#d39)
                Ok(None) => return Ok(ContentActivity::Unbounded),
                Err(ApiError::NotFound(_)) => continue,
                Err(e) => return Err(e),
            },
        };
        let on_page = container.kind.as_deref().is_none_or(|k| k == "page");
        let Some(id) = container.id.filter(|_| on_page) else {
            continue;
        };
        let page = PageId::new(id.as_string());
        if !pages.contains(&page) {
            pages.push(page);
        }
    }
    Ok(ContentActivity::Pages(pages))
}

/// Moves a page and everything under it relative to `target`, into its space.
///
/// # Errors
///
/// [`ApiError::Unsupported`] on a server without the endpoint, [`ApiError::NotFound`] when either
/// page is gone, and any other failure of the request.
pub async fn move_page_to(
    http: &Http,
    flavor: Flavor,
    id: &PageId,
    position: MovePosition,
    target: &PageId,
) -> ApiResult<()> {
    let path = format!("rest/api/content/{id}/move/{}/{target}", position.as_str());
    let answer = http
        .put_json::<_, serde_json::Value>(&path, &serde_json::json!({}))
        .await;
    let missing = match &answer {
        Err(ApiError::Server { status: 405, .. }) => true,
        Err(ApiError::NotFound(body)) => is_route_miss(body),
        _ => false,
    };
    if missing {
        return Err(ApiError::unsupported(
            flavor,
            "move a page through rest/api/content/{id}/move",
        ));
    }
    answer.map(|_| ())
}

/// A content id that nothing has.
pub const PROBE_TARGET: &str = "0";

/// Whether the server has the endpoint of [`move_page_to`], asked without naming a real page.
///
/// # Errors
///
/// None: a failure means [`Probe::Unknown`].
pub async fn probe_move(http: &Http) -> ApiResult<Probe> {
    let path = format!("rest/api/content/{PROBE_TARGET}/move/append/{PROBE_TARGET}");
    let answer = http
        .put_json::<_, serde_json::Value>(&path, &serde_json::json!({}))
        .await;
    Ok(classify_move_probe(answer))
}

/// The page with exactly this title in a space. It reads the database, not the search index, so it
/// finds a page where it is now even just after a move.
///
/// # Errors
///
/// Any failure of the request.
pub async fn find_page_by_title(
    http: &Http,
    space_key: &str,
    title: &str,
) -> ApiResult<Option<PageSummary>> {
    let page: OffsetPage<Content> = http
        .get_json(
            "rest/api/content",
            &[
                ("spaceKey", space_key.to_string()),
                ("title", title.to_string()),
                ("type", "page".to_string()),
                ("expand", "version,ancestors,space".to_string()),
                ("limit", "1".to_string()),
            ],
        )
        .await?;
    Ok(page.results.first().map(|c| c.summary(space_key)))
}

/// What the answer to [`probe_move`]'s request says about the endpoint.
#[must_use]
pub fn classify_move_probe(answer: ApiResult<serde_json::Value>) -> Probe {
    match answer {
        Ok(_) | Err(ApiError::Conflict(_)) => Probe::Available,
        Err(ApiError::Server { status: 405, .. }) => Probe::Unavailable,
        Err(ApiError::NotFound(body) | ApiError::Server { status: 400, body }) => {
            if is_route_miss(&body) {
                Probe::Unavailable
            } else {
                Probe::Available
            }
        }
        Err(_) => Probe::Unknown,
    }
}

/// Whether the body of a 404 means "no such endpoint" rather than "no such content".
// Confluence and its router word a 404 differently (SPEC-0003#s8)
#[must_use]
pub fn is_route_miss(body: &str) -> bool {
    body.contains("null for uri") || !body.contains("statusCode")
}

/// The operations that a page restricts to at least one person or group.
///
/// # Errors
///
/// Any failure of the request.
pub async fn page_restrictions(http: &Http, id: &PageId) -> ApiResult<Vec<String>> {
    let raw: serde_json::Value = http
        .get_json(
            &format!("rest/api/content/{id}/restriction/byOperation"),
            &[],
        )
        .await?;
    Ok(restricted_operations(&raw))
}

/// The operations that restrict anyone, from the answer to a `restriction/byOperation` request.
#[must_use]
pub fn restricted_operations(raw: &serde_json::Value) -> Vec<String> {
    let Some(map) = raw.as_object() else {
        return Vec::new();
    };
    let mut out: Vec<String> = map
        .iter()
        .filter(|(_, entry)| {
            let restrictions = &entry["restrictions"];
            ["user", "group"].iter().any(|kind| {
                let who = &restrictions[*kind];
                who["results"].as_array().is_some_and(|r| !r.is_empty())
                    || who["size"].as_u64().is_some_and(|n| n > 0)
            })
        })
        .map(|(operation, _)| operation.clone())
        .collect();
    out.sort();
    out
}

/// What the signed-in user may do with a page, or `None` when the server ignores the question.
///
/// # Errors
///
/// Any failure of the request.
pub async fn page_operations(http: &Http, id: &PageId) -> ApiResult<Option<Vec<String>>> {
    let raw: serde_json::Value = http
        .get_json(
            &format!("rest/api/content/{id}"),
            &[("expand", "operations".to_string())],
        )
        .await?;
    Ok(operations_of(&raw))
}

/// The operation names in an `operations` expansion, sorted, or `None` without one.
#[must_use]
pub fn operations_of(raw: &serde_json::Value) -> Option<Vec<String>> {
    let list = raw["operations"].as_array()?;
    let mut out: Vec<String> = list
        .iter()
        .filter_map(|op| op["operation"].as_str().map(str::to_string))
        .collect();
    out.sort();
    out.dedup();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_move_probe_tells_a_missing_route_from_a_missing_target() {
        let json404 = |m: &str| {
            Err(ApiError::NotFound(format!(
                r#"PUT …: {{"statusCode":404,"message":"{m}"}}"#
            )))
        };
        assert_eq!(
            classify_move_probe(json404("No content found with id: ContentId{id=0}")),
            Probe::Available
        );
        assert_eq!(
            classify_move_probe(json404(
                "null for uri: https://wiki.example.test/rest/api/content/1001/move/append/0"
            )),
            Probe::Unavailable
        );
        assert_eq!(
            classify_move_probe(Err(ApiError::NotFound(
                "PUT …: <html>Not Found</html>".into()
            ))),
            Probe::Unavailable
        );
        assert_eq!(
            classify_move_probe(Err(ApiError::Server {
                status: 405,
                body: String::new()
            })),
            Probe::Unavailable
        );
        assert_eq!(
            classify_move_probe(Err(ApiError::network("down"))),
            Probe::Unknown
        );
    }

    #[test]
    fn restrictions_name_only_the_operations_that_restrict_someone() {
        let raw = serde_json::json!({
            "read": { "operation": "read", "restrictions": {
                "user": { "results": [], "size": 0 }, "group": { "results": [], "size": 0 } } },
            "update": { "operation": "update", "restrictions": {
                "user": { "results": [{ "type": "known" }], "size": 1 },
                "group": { "results": [], "size": 0 } } }
        });
        assert_eq!(restricted_operations(&raw), ["update"]);
        assert_eq!(restricted_operations(&serde_json::json!({})), [""; 0]);
    }

    #[test]
    fn operations_are_read_from_the_expansion_or_reported_unknown() {
        let raw = serde_json::json!({ "id": "1", "operations": [
            { "operation": "read", "targetType": "page" },
            { "operation": "update", "targetType": "page" },
            { "operation": "create", "targetType": "page" },
            { "operation": "create", "targetType": "blogpost" }
        ] });
        assert_eq!(operations_of(&raw).unwrap(), ["create", "read", "update"]);
        assert_eq!(operations_of(&serde_json::json!({ "id": "1" })), None);
    }

    #[test]
    fn the_comment_search_asks_by_age_on_the_servers_clock() {
        assert_eq!(
            recent_comments_cql("DOCS", 90),
            r#"space = "DOCS" and type = comment and lastmodified >= now("-90m")"#
        );
        assert!(recent_comments_cql("DOCS", 3 * 24 * 60 + 1).ends_with(r#"now("-73h")"#));
        assert!(recent_comments_cql("DOCS", 90 * 24 * 60 + 1).ends_with(r#"now("-91d")"#));
        assert!(recent_comments_cql("DOCS", 0).ends_with(r#"now("-1m")"#));
        assert!(recent_comments_cql("~alice.ng", 5).starts_with(r#"space = "~alice.ng" and"#));
    }

    #[test]
    fn the_attachment_search_asks_the_same_way_for_another_type() {
        assert_eq!(
            recent_attachments_cql("DOCS", 90),
            r#"space = "DOCS" and type = attachment and lastmodified >= now("-90m")"#
        );
        assert!(recent_attachments_cql("DOCS", 3 * 24 * 60 + 1).ends_with(r#"now("-73h")"#));
    }

    fn page_json() -> serde_json::Value {
        serde_json::json!({
            "id": "1001",
            "type": "page",
            "status": "current",
            "title": "Onboarding",
            "space": { "id": 500, "key": "DOCS", "name": "Documentation" },
            "version": { "number": 4, "when": "2026-02-02T00:00:00Z", "by": { "displayName": "Alice Ng" } },
            "ancestors": [ { "id": "1", "type": "page" }, { "id": "900", "type": "page" } ],
            "body": { "storage": { "value": "<p>hi</p>", "representation": "storage" } },
            "metadata": { "labels": { "results": [ { "name": "guide", "prefix": "global" } ] } },
            "history": { "createdDate": "2026-01-01T00:00:00Z", "createdBy": { "displayName": "Bob" } }
        })
    }

    #[test]
    fn a_reply_to_a_reply_names_its_nearest_parent() {
        let c: Content = serde_json::from_value(serde_json::json!({
            "id": "263", "type": "comment",
            "container": { "id": "1001", "type": "page" },
            "ancestors": [
                { "id": "1001", "type": "page" },
                { "id": "261", "type": "comment" },
                { "id": "262", "type": "comment" }
            ]
        }))
        .unwrap();
        let comment = c.into_comment(&PageId::new("0"));
        assert_eq!(
            comment.parent_comment_id,
            Some(crate::types::CommentId::new("262"))
        );
    }

    #[test]
    fn a_reply_in_an_inline_thread_has_no_anchor_of_its_own() {
        let c: Content = serde_json::from_value(serde_json::json!({
            "id": "9", "type": "comment",
            "container": { "id": "1001", "type": "page" },
            "ancestors": [{ "id": "8", "type": "comment" }],
            "extensions": { "location": "inline", "inlineProperties": {} }
        }))
        .unwrap();
        let comment = c.into_comment(&PageId::new("0"));
        assert_eq!(comment.kind, CommentKind::Inline);
        assert_eq!(
            comment.parent_comment_id,
            Some(crate::types::CommentId::new("8"))
        );
        assert!(comment.anchor.is_none());
    }

    #[test]
    fn the_deepest_ancestor_becomes_the_parent() {
        let c: Content = serde_json::from_value(page_json()).unwrap();
        let page = c.into_page("");
        assert_eq!(page.summary.parent_id, Some(PageId::new("900")));
        assert_eq!(page.summary.space_key, "DOCS");
        assert_eq!(page.summary.version, 4);
        assert_eq!(page.summary.author.as_deref(), Some("Alice Ng"));
        assert_eq!(page.summary.labels, Some(vec!["guide".to_string()]));
        assert_eq!(page.body_storage, "<p>hi</p>");
        assert_eq!(
            page.summary.created_at.as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
    }

    #[test]
    fn a_page_with_no_ancestors_has_no_parent() {
        let mut json = page_json();
        json["ancestors"] = serde_json::json!([]);
        let c: Content = serde_json::from_value(json).unwrap();
        assert!(c.into_page("").summary.parent_id.is_none());
    }

    #[test]
    fn the_space_key_falls_back_when_the_expansion_is_missing() {
        let mut json = page_json();
        json.as_object_mut().unwrap().remove("space");
        let c: Content = serde_json::from_value(json).unwrap();
        assert_eq!(c.into_page("OPS").summary.space_key, "OPS");
    }

    #[test]
    fn inline_properties_identify_an_inline_comment() {
        let c: Content = serde_json::from_value(serde_json::json!({
            "id": "77",
            "type": "comment",
            "container": { "id": "1001", "type": "page" },
            "body": { "storage": { "value": "<p>note</p>" } },
            "extensions": {
                "inlineProperties": { "originalSelection": "first week checklist", "markerRef": "m-1" },
                "resolution": { "status": "open" }
            },
            "history": { "createdDate": "2026-07-30T10:02:00Z", "createdBy": { "displayName": "Alice Ng" } }
        }))
        .unwrap();
        let comment = c.into_comment(&PageId::new("0"));
        assert_eq!(comment.kind, CommentKind::Inline);
        assert_eq!(comment.page_id, PageId::new("1001"));
        assert!(!comment.resolved);
        let anchor = comment.anchor.unwrap();
        assert_eq!(anchor.text, "first week checklist");
        assert_eq!(anchor.marker_ref.as_deref(), Some("m-1"));
        assert!(!anchor.orphaned);
    }

    #[test]
    fn a_comment_without_inline_properties_is_a_footer_comment_and_keeps_its_parent() {
        let c: Content = serde_json::from_value(serde_json::json!({
            "id": "78",
            "type": "comment",
            "container": { "id": "1001", "type": "page" },
            "ancestors": [ { "id": "1001", "type": "page" }, { "id": "77", "type": "comment" } ],
            "body": { "storage": { "value": "<p>reply</p>" } },
            "extensions": { "resolution": { "status": "resolved" } }
        }))
        .unwrap();
        let comment = c.into_comment(&PageId::new("0"));
        assert_eq!(comment.kind, CommentKind::Footer);
        assert_eq!(comment.parent_comment_id, Some(CommentId::new("77")));
        assert!(comment.resolved);
    }

    #[test]
    fn attachments_read_size_type_and_download_link() {
        let c: Content = serde_json::from_value(serde_json::json!({
            "id": "att123",
            "type": "attachment",
            "title": "diagram.png",
            "container": { "id": "1001", "type": "page" },
            "version": { "number": 3 },
            "extensions": { "mediaType": "image/png", "fileSize": 2048 },
            "_links": { "download": "/download/attachments/1001/diagram.png?version=3" }
        }))
        .unwrap();
        let a = c.into_attachment(&PageId::new("0"));
        assert_eq!(a.filename, "diagram.png");
        assert_eq!(a.media_type.as_deref(), Some("image/png"));
        assert_eq!(a.file_size, Some(2048));
        assert_eq!(a.version, 3);
        assert_eq!(a.page_id, PageId::new("1001"));
        assert!(a.download_url.starts_with("/download/attachments/"));
    }

    #[test]
    fn upload_responses_parse_whether_or_not_they_are_wrapped_in_results() {
        let one = serde_json::json!({
            "id": "att1", "title": "a.txt", "version": { "number": 2 },
            "extensions": { "fileSize": 3 }
        });
        let wrapped = serde_json::json!({ "results": [one], "size": 1 });

        let page = PageId::new("1001");
        let a = attachment_from_response(wrapped, &page).unwrap();
        assert_eq!(a.id, AttachmentId::new("att1"));
        assert_eq!(a.page_id, page);
        assert_eq!(a.version, 2);

        let b = attachment_from_response(one, &page).unwrap();
        assert_eq!(b.id, AttachmentId::new("att1"));
        assert_eq!(b.filename, "a.txt");
    }

    #[test]
    fn an_unparseable_upload_response_is_a_decode_error() {
        let err = attachment_from_response(serde_json::json!({ "results": [] }), &PageId::new("1"))
            .unwrap_err();
        assert!(matches!(err, ApiError::Decode { .. }), "got {err:?}");
    }

    #[test]
    fn search_results_strip_highlights_and_recover_the_space_key() {
        let r: SearchResult = serde_json::from_value(serde_json::json!({
            "content": { "id": "1001", "type": "page", "title": "Onboarding" },
            "title": "@@@hl@@@Onboarding@@@endhl@@@",
            "excerpt": "your @@@hl@@@first week@@@endhl@@@ checklist",
            "url": "/spaces/DOCS/pages/1001/Onboarding",
            "resultGlobalContainer": { "title": "Documentation", "displayUrl": "/spaces/DOCS" }
        }))
        .unwrap();
        let d = r
            .into_domain(|u| format!("https://acme.atlassian.net/wiki{u}"))
            .unwrap();
        assert_eq!(d.title, "Onboarding");
        assert_eq!(d.space_key.as_deref(), Some("DOCS"));
        assert_eq!(d.excerpt.as_deref(), Some("your first week checklist"));
        assert_eq!(
            d.url,
            "https://acme.atlassian.net/wiki/spaces/DOCS/pages/1001/Onboarding"
        );
    }

    #[test]
    fn search_results_without_content_are_dropped() {
        let r: SearchResult = serde_json::from_value(serde_json::json!({
            "title": "a user", "url": "/people/1"
        }))
        .unwrap();
        assert!(r.into_domain(str::to_string).is_none());
    }
}
