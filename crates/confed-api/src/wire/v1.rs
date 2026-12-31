//! Confluence REST v1 DTOs.
//!
//! Data Center speaks v1 for everything; Cloud still falls back to it for label
//! writes, attachment upload, CQL search and page-at-version. One set of structs
//! serves both.

use super::{display_url_space, strip_highlight_markers, Id};
use crate::error::{ApiError, ApiResult};
use crate::types::{
    AttachmentId, CommentId, CommentKind, ContentActivity, Flavor, InlineAnchor, MovePosition,
    PageId, PageStatus, PageSummary, PageVersion, Probe, SpaceId,
};
use serde::Deserialize;

/// Attachment uploads answer with `{ "results": [ … ] }` when creating and with a
/// bare attachment object when replacing the data of an existing one. Accept both.
///
/// # Errors
///
/// Returns an error when the answer names no attachment.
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

/// A user, as the v1 API sends one.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    /// The username, on Data Center.
    #[serde(default)]
    pub username: Option<String>,
    /// The user key, on Data Center.
    #[serde(default)]
    pub user_key: Option<String>,
    /// The account id, on Cloud.
    #[serde(default)]
    pub account_id: Option<String>,
    /// The name shown to people.
    #[serde(default)]
    pub display_name: Option<String>,
    /// The name shown to people outside the organisation.
    #[serde(default)]
    pub public_name: Option<String>,
    /// The email address, when the server shares it.
    #[serde(default)]
    pub email: Option<String>,
}

/// One hit of `rest/api/search/user` (or `rest/api/search` with `type = user`).
#[derive(Debug, Default, Deserialize)]
pub struct UserHit {
    /// The user that was found.
    #[serde(default)]
    pub user: Option<User>,
}

/// People whose full name or username matches `query`, through CQL. Tried as
/// the user search endpoint first, then as a general search for `type = user`,
/// which older Data Center releases answer instead.
///
/// # Errors
///
/// Returns an error when the server cannot be reached, refuses the request, or answers
/// with something unexpected.
pub async fn search_users(
    http: &crate::http::Http,
    query: &str,
    limit: usize,
) -> crate::error::ApiResult<Vec<crate::types::User>> {
    let q = query.replace('\\', "\\\\").replace('"', "\\\"");
    let attempts = [
        ("rest/api/search/user", format!("user.fullname ~ \"{q}\"")),
        (
            "rest/api/search",
            format!("type = user and user.fullname ~ \"{q}\""),
        ),
    ];
    for (endpoint, cql) in attempts {
        let found: crate::error::ApiResult<serde_json::Value> = http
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
            Err(
                crate::error::ApiError::NotFound(_)
                | crate::error::ApiError::Server { status: 400, .. },
            ) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Vec::new())
}

impl User {
    /// Convert to the type both flavors share.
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

/// A content version, as the v1 API sends one.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    /// The version number.
    #[serde(default)]
    pub number: Option<u32>,
    /// Who saved it.
    #[serde(default)]
    pub by: Option<User>,
    /// When it was saved.
    #[serde(default)]
    pub when: Option<String>,
    /// The version comment.
    #[serde(default)]
    pub message: Option<String>,
}

impl Version {
    /// Convert to the type both flavors share.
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

/// One representation of a body.
#[derive(Debug, Deserialize)]
pub struct BodyValue {
    /// The content itself.
    #[serde(default)]
    pub value: Option<String>,
}

/// The body of a piece of content.
#[derive(Debug, Default, Deserialize)]
pub struct Body {
    /// The storage format, when it was asked for.
    #[serde(default)]
    pub storage: Option<BodyValue>,
}

/// A label.
#[derive(Debug, Deserialize)]
pub struct Label {
    /// The name without its prefix.
    #[serde(default)]
    pub name: Option<String>,
    /// The namespace: `global`, `my` or `team`.
    #[serde(default)]
    pub prefix: Option<String>,
}

/// The labels of a piece of content.
#[derive(Debug, Default, Deserialize)]
pub struct LabelPage {
    /// The labels on this page of results.
    #[serde(default)]
    pub results: Vec<Label>,
}

/// The metadata of a piece of content.
#[derive(Debug, Default, Deserialize)]
pub struct Metadata {
    /// Its labels, when they were asked for.
    #[serde(default)]
    pub labels: Option<LabelPage>,
}

/// The properties of an inline comment.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineProperties {
    /// The highlighted text.
    #[serde(default)]
    pub original_selection: Option<String>,
    /// The marker that wraps the text in the page.
    #[serde(default)]
    pub marker_ref: Option<String>,
    /// The highlighted text, as some servers name it.
    #[serde(default)]
    pub original_text: Option<String>,
}

/// The resolution of a comment thread.
#[derive(Debug, Default, Deserialize)]
pub struct Resolution {
    /// `open`, `resolved` or another state.
    #[serde(default)]
    pub status: Option<String>,
}

/// The type-specific fields of a piece of content.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Extensions {
    /// The MIME type of an attachment.
    #[serde(default)]
    pub media_type: Option<String>,
    /// The size of an attachment in bytes.
    #[serde(default)]
    pub file_size: Option<u64>,
    /// Only present on inline comments — this is how DC identifies them.
    #[serde(default)]
    pub inline_properties: Option<InlineProperties>,
    /// The resolution of a comment.
    #[serde(default)]
    pub resolution: Option<Resolution>,
    /// `inline` or `footer`, for a comment.
    #[serde(default)]
    pub location: Option<String>,
}

/// How a piece of content came to be.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    /// Who created it.
    #[serde(default)]
    pub created_by: Option<User>,
    /// When it was created.
    #[serde(default)]
    pub created_date: Option<String>,
}

/// The links of a piece of content.
#[derive(Debug, Default, Deserialize)]
pub struct Links {
    /// Where an attachment's file is.
    #[serde(default)]
    pub download: Option<String>,
    /// Where a browser shows it.
    #[serde(default)]
    pub webui: Option<String>,
    /// The address the others are relative to.
    #[serde(default)]
    pub base: Option<String>,
}

/// A reference to another piece of content.
#[derive(Debug, Deserialize)]
pub struct Ref {
    /// Its id.
    #[serde(default)]
    pub id: Option<Id>,
    /// Its content type.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
}

/// A space, as the v1 API sends one.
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
    /// `global` or `personal`.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// The page the space opens on, when it was asked for.
    #[serde(default)]
    pub homepage: Option<Box<Content>>,
    /// `current` or `archived`.
    #[serde(default)]
    pub status: Option<String>,
}

impl Space {
    /// Convert to the type both flavors share.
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

/// Anything addressable through `/rest/api/content`: pages, comments, attachments.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Content {
    /// The content's id.
    pub id: Id,
    /// `page`, `comment`, `attachment` or `folder`.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// `current`, `trashed`, `archived` or `draft`.
    #[serde(default)]
    pub status: Option<String>,
    /// The title; for an attachment, the file name.
    #[serde(default)]
    pub title: Option<String>,
    /// The space it is in, when it was asked for.
    #[serde(default)]
    pub space: Option<Space>,
    /// The current version, when it was asked for.
    #[serde(default)]
    pub version: Option<Version>,
    /// The pages above it, from the top, when they were asked for.
    #[serde(default)]
    pub ancestors: Option<Vec<Ref>>,
    /// The content, when it was asked for.
    #[serde(default)]
    pub body: Option<Body>,
    /// Its labels, when they were asked for.
    #[serde(default)]
    pub metadata: Option<Metadata>,
    /// The fields only its type has.
    #[serde(default)]
    pub extensions: Option<Extensions>,
    /// Who created it and when.
    #[serde(default)]
    pub history: Option<History>,
    /// The page a comment or an attachment belongs to.
    #[serde(default)]
    pub container: Option<Ref>,
    /// Where it can be opened or downloaded.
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

    /// The deepest ancestor is the direct parent; v1 lists them root-first.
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

    /// The key of its space, when the answer names one.
    #[must_use]
    pub fn space_key(&self) -> Option<String> {
        self.space.as_ref().and_then(|s| s.key.clone())
    }

    /// The page without its body; `fallback_space` is used when the answer names no
    /// space.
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

    /// The page with its body; `fallback_space` is used when the answer names no space.
    #[must_use]
    pub fn into_page(self, fallback_space: &str) -> crate::types::Page {
        let summary = self.summary(fallback_space);
        crate::types::Page {
            summary,
            body_storage: self.body_storage(),
        }
    }

    /// The attachment; `fallback_page` is used when the answer names no page.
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

    /// A v1 comment is *inline* exactly when `extensions.inlineProperties` is present;
    /// there is no other discriminator on Data Center.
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
            // A reply in an inline thread carries no anchor of its own (SPEC-0001#s12)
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

/// What a search hit is in: its space.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchContainer {
    /// The name of the space.
    #[serde(default)]
    pub title: Option<String>,
    /// The address of the space, relative to the server.
    #[serde(default)]
    pub display_url: Option<String>,
}

/// What `rest/api/search` must expand for a result to carry its version,
/// author and space — search returns a bare content stub otherwise.
pub const SEARCH_EXPAND: &str = "content.version,content.space";

/// A search hit, as the v1 API sends one.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    /// The content that was found.
    #[serde(default)]
    pub content: Option<Content>,
    /// Its title, with the match marked.
    #[serde(default)]
    pub title: Option<String>,
    /// The text around the match.
    #[serde(default)]
    pub excerpt: Option<String>,
    /// Its address, relative to the server.
    #[serde(default)]
    pub url: Option<String>,
    /// Reported by search itself, so recency survives even unexpanded content.
    #[serde(default)]
    pub last_modified: Option<String>,
    /// The space it is in.
    #[serde(default)]
    pub result_global_container: Option<SearchContainer>,
}

impl SearchResult {
    /// `resolve_url` turns the server-relative `url` into something a browser can open.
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

/// What a comment or attachment search must expand for a hit to name the page
/// it is on.
pub const COMMENT_SEARCH_EXPAND: &str = "content.container";

/// Hits a search for recent changes is followed for. Past this many, the answer
/// is "changed all over the space" rather than a list.
const MAX_ACTIVITY_HITS: usize = 2_000;

/// CQL for the content of one type in a space added or edited in the last
/// `minutes`.
///
/// The age is relative to the server's own clock (`now("-90m")`). A date
/// literal would be read in the time zone of whoever is searching, which the
/// client has no way to know.
fn recent_content_cql(space_key: &str, kind: &str, minutes: u64) -> String {
    let minutes = minutes.max(1);
    let age = match minutes {
        m if m <= 2 * 24 * 60 => format!("-{m}m"),
        m if m <= 60 * 24 * 60 => format!("-{}h", m.div_ceil(60)),
        m => format!("-{}d", m.div_ceil(24 * 60)),
    };
    let space = space_key.replace('\\', "\\\\").replace('"', "\\\"");
    format!("space = \"{space}\" and type = {kind} and lastmodified >= now(\"{age}\")")
}

/// CQL for the comments of a space added or edited in the last `minutes`.
#[must_use]
pub fn recent_comments_cql(space_key: &str, minutes: u64) -> String {
    recent_content_cql(space_key, "comment", minutes)
}

/// CQL for the attachments of a space added, or given a new version, in the
/// last `minutes`.
#[must_use]
pub fn recent_attachments_cql(space_key: &str, minutes: u64) -> String {
    recent_content_cql(space_key, "attachment", minutes)
}

/// The pages of a space with a comment added or edited in the last `minutes`,
/// through CQL — the one place both flavors report a comment's own changes
/// without being asked page by page.
///
/// A hit that does not name its container is looked up through the content
/// endpoint, and one that cannot be placed at all makes the answer "anywhere":
/// an unattributed comment must not read as "nothing changed".
///
/// # Errors
///
/// Returns an error when the server cannot be reached, refuses the request, or answers
/// with something unexpected.
pub async fn recent_comment_activity(
    http: &crate::http::Http,
    space_key: &str,
    minutes: u64,
) -> ApiResult<ContentActivity> {
    recent_activity(http, space_key, "comment", minutes).await
}

/// The pages of a space with an attachment added, or given a new version, in
/// the last `minutes` — found the way [`recent_comment_activity`] finds
/// comments, and with the same care for a hit that does not say where it is.
///
/// A file uploaded while writing a comment is an attachment of the page the
/// comment is on, so it is found here too.
///
/// # Errors
///
/// Returns an error when the server cannot be reached, refuses the request, or answers
/// with something unexpected.
pub async fn recent_attachment_activity(
    http: &crate::http::Http,
    space_key: &str,
    minutes: u64,
) -> ApiResult<ContentActivity> {
    recent_activity(http, space_key, "attachment", minutes).await
}

async fn recent_activity(
    http: &crate::http::Http,
    space_key: &str,
    kind: &str,
    minutes: u64,
) -> ApiResult<ContentActivity> {
    let hits: Vec<SearchResult> = crate::paginate::collect_offset(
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
        // A server that ignores the `type` clause is not believed (ADR-0013#d24)
        if content.kind.as_deref().is_some_and(|k| k != kind) {
            continue;
        }
        let container = if let Some(container) = content.container {
            container
        } else {
            let id = content.id.as_string();
            let looked_up: ApiResult<Content> = http
                .get_json(
                    &format!("rest/api/content/{id}"),
                    &[("expand", "container".to_string())],
                )
                .await;
            match looked_up {
                Ok(Content {
                    container: Some(container),
                    ..
                }) => container,
                Ok(_) => return Ok(ContentActivity::Unbounded),
                Err(ApiError::NotFound(_)) => continue,
                Err(e) => return Err(e),
            }
        };
        if container.kind.as_deref().is_some_and(|k| k != "page") {
            continue;
        }
        let Some(page) = container.id.map(|i| PageId::new(i.as_string())) else {
            continue;
        };
        if !pages.contains(&page) {
            pages.push(page);
        }
    }
    Ok(ContentActivity::Pages(pages))
}

/// `PUT rest/api/content/{id}/move/{position}/{target}`: the move endpoint
/// both flavors serve under REST v1. The target's space becomes the page's,
/// and the page's descendants go with it.
///
/// A 405 is a server without the endpoint, which is exit 9 rather than a
/// server error; a 404 is left as it is, since it may just as well be a page
/// that is gone, and the caller is the one who can tell the two apart.
///
/// # Errors
///
/// Returns an error when the server cannot be reached, refuses the move, or has no such
/// endpoint.
pub async fn move_page_to(
    http: &crate::http::Http,
    flavor: Flavor,
    id: &PageId,
    position: MovePosition,
    target: &PageId,
) -> ApiResult<()> {
    let path = format!("rest/api/content/{id}/move/{}/{target}", position.as_str());
    match http
        .put_json::<_, serde_json::Value>(&path, &serde_json::json!({}))
        .await
    {
        Ok(_) => Ok(()),
        Err(ApiError::Server { status: 405, .. }) => Err(ApiError::unsupported(
            flavor,
            "move a page through rest/api/content/{id}/move",
        )),
        Err(ApiError::NotFound(body)) if is_route_miss(&body) => Err(ApiError::unsupported(
            flavor,
            "move a page through rest/api/content/{id}/move",
        )),
        Err(e) => Err(e),
    }
}

/// A target id no content has.
pub const PROBE_TARGET: &str = "0";

/// Ask the move endpoint to move page 0 under page 0. Nothing has id 0, so
/// nothing can move, and no real page is named in a write request.
///
/// "No such page" and "no such route" are both a 404, so the status alone
/// says nothing; the body does. A server with the endpoint routes the request
/// to its resource, which answers in its JSON error format that it found no
/// content; one without it never gets that far, and Jersey answers `null for
/// uri` (or the request is a 405). An answer that is neither is `unknown`.
pub async fn probe_move(http: &crate::http::Http) -> Probe {
    let path = format!("rest/api/content/{PROBE_TARGET}/move/append/{PROBE_TARGET}");
    let answer = http
        .put_json::<_, serde_json::Value>(&path, &serde_json::json!({}))
        .await;
    classify_move_probe(answer)
}

/// `GET rest/api/content?spaceKey=…&title=…`: the page with exactly this
/// title in this space, from the database rather than the search index — a
/// page moved a moment ago is found where it is now.
///
/// # Errors
///
/// Returns an error when the server cannot be reached, refuses the request, or answers
/// with something unexpected.
pub async fn find_page_by_title(
    http: &crate::http::Http,
    space_key: &str,
    title: &str,
) -> ApiResult<Option<PageSummary>> {
    let page: crate::paginate::OffsetPage<Content> = http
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

/// Read the answer to a request that asks whether the server can move pages.
#[must_use]
pub fn classify_move_probe(answer: ApiResult<serde_json::Value>) -> Probe {
    match answer {
        Ok(_) | Err(ApiError::Conflict(_)) => Probe::Available,
        Err(ApiError::Server { status: 405, .. }) => Probe::Unavailable,
        Err(ApiError::NotFound(body) | ApiError::Server { status: 400, body }) => {
            if is_route_miss(&body) {
                Probe::Unavailable
            } else if body.contains("statusCode") {
                Probe::Available
            } else {
                Probe::Unknown
            }
        }
        Err(_) => Probe::Unknown,
    }
}

/// Whether a 404 is "no such route" rather than "no such content".
#[must_use]
pub fn is_route_miss(body: &str) -> bool {
    body.contains("null for uri") || !body.contains("statusCode")
}

/// `GET rest/api/content/{id}/restriction/byOperation`: the operations whose
/// restriction names at least one person or group.
///
/// # Errors
///
/// Returns an error when the server cannot be reached, refuses the request, or answers
/// with something unexpected.
pub async fn page_restrictions(http: &crate::http::Http, id: &PageId) -> ApiResult<Vec<String>> {
    let raw: serde_json::Value = http
        .get_json(
            &format!("rest/api/content/{id}/restriction/byOperation"),
            &[],
        )
        .await?;
    Ok(restricted_operations(&raw))
}

/// The operations of a `restriction/byOperation` answer that restrict anyone.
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

/// `GET rest/api/content/{id}?expand=operations`: what the signed-in user may
/// do. `None` when the server ignores the expansion.
///
/// # Errors
///
/// Returns an error when the server cannot be reached, refuses the request, or answers
/// with something unexpected.
pub async fn page_operations(
    http: &crate::http::Http,
    id: &PageId,
) -> ApiResult<Option<Vec<String>>> {
    let raw: serde_json::Value = http
        .get_json(
            &format!("rest/api/content/{id}"),
            &[("expand", "operations".to_string())],
        )
        .await?;
    Ok(operations_of(&raw))
}

/// The `operation` names of an `operations` expansion, or `None` without one.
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
        assert!(
            restricted_operations(&serde_json::json!({})).is_empty(),
            "{:?}",
            restricted_operations(&serde_json::json!({}))
        );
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
        assert!(r.into_domain(ToString::to_string).is_none());
    }
}
