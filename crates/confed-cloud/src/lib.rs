//! Confluence Cloud client (REST API v2, with v1 fallbacks where v2 has no endpoint).
//!
//! `base_url` is the site root *including* the context path, e.g.
//! `https://acme.atlassian.net/wiki`. Every path below is relative to it.
//!
//! v2 covers pages, spaces, labels (read), attachments (read), comments, versions
//! and search-by-id. It has no endpoint for: the current user, label writes,
//! attachment uploads, CQL search, page moves, or fetching a historical body — those
//! fall back to `rest/api/*` (v1), which Cloud still serves.

/// Serde DTOs for the Cloud REST v2 wire format.
pub mod v2;

mod admin;
pub use admin::{organization_only_operation, ANONYMOUS_ROLE};
mod space;

use async_trait::async_trait;
use confed_api::admin::AdminClient;
use confed_api::client::ConfluenceClient;
use confed_api::error::{ApiError, ApiResult};
use confed_api::http::{Auth, Http};
use confed_api::paginate::{collect_cursor, collect_offset, CursorPage};
use confed_api::types::{
    Attachment, AttachmentId, BodyFormat, Capabilities, Comment, CommentActivity, CommentId,
    CommentKind, ContentActivity, Group, InlineAnchor, MovePosition, NewPage, NewSpace, NewUser,
    Page, PageId, PageStatus, PageSummary, PageUpdate, PageVersion, Position, Probe,
    RoleAssignment, RoleMode, SearchResult, Space, SpaceId, SpaceOperation, SpacePermission,
    SpaceRole, Subject, User, UserReference, UserUpdate,
};
use confed_api::wire::{resolve_under_base, v1};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

/// v2 caps `limit` at 250 for page and space collections.
const PAGE_SIZE: usize = 250;

/// v2 endpoints address spaces by numeric id, but users (and confed's config) speak
/// keys. Resolving a key costs a request, so remember both directions.
#[derive(Default)]
struct SpaceCache {
    by_key: HashMap<String, String>,
    by_numeric: HashMap<String, String>,
}

pub struct CloudClient {
    http: Http,
    base_url: String,
    capabilities: Capabilities,
    spaces: Mutex<SpaceCache>,
}

/// The spacing of requests to Cloud unless `--rate` says otherwise.
pub const DEFAULT_REQUEST_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

impl CloudClient {
    /// `base_url` is the site root, e.g. `https://acme.atlassian.net/wiki`.
    pub fn new(base_url: &str, auth: Auth, concurrency: usize) -> ApiResult<Self> {
        let mut caps = Capabilities::cloud();
        if concurrency > 0 {
            caps.max_request_concurrency = concurrency;
        }
        Ok(Self {
            // Cloud counts requests against a rate limit: kept to about five a
            // second, a long pull avoids 429s instead of only surviving them.
            http: Http::new(base_url, auth, caps.max_request_concurrency)?
                .with_pacing(DEFAULT_REQUEST_INTERVAL),
            base_url: base_url.trim_end_matches('/').to_string(),
            capabilities: caps,
            spaces: Mutex::new(SpaceCache::default()),
        })
    }

    pub fn http(&self) -> &Http {
        &self.http
    }

    pub fn with_http(mut self, http: Http) -> Self {
        self.http = http;
        self
    }

    fn remember_space(&self, key: &str, numeric: &str) {
        if key.is_empty() || numeric.is_empty() {
            return;
        }
        let mut cache = self.spaces.lock().expect("space cache poisoned");
        cache.by_key.insert(key.to_string(), numeric.to_string());
        cache
            .by_numeric
            .insert(numeric.to_string(), key.to_string());
    }

    fn cached_numeric(&self, key: &str) -> Option<String> {
        self.spaces
            .lock()
            .expect("space cache poisoned")
            .by_key
            .get(key)
            .cloned()
    }

    fn cached_key(&self, numeric: &str) -> Option<String> {
        self.spaces
            .lock()
            .expect("space cache poisoned")
            .by_numeric
            .get(numeric)
            .cloned()
    }

    async fn fetch_space(&self, key: &str) -> ApiResult<Space> {
        let page: CursorPage<v2::Space> = self
            .http
            .get_json(
                "api/v2/spaces",
                &[("keys", key.to_string()), ("limit", "1".to_string())],
            )
            .await?;
        let space = page
            .results
            .into_iter()
            .next()
            .ok_or_else(|| ApiError::NotFound(format!("space {key}")))?
            .into_domain();
        if let Some(numeric) = &space.id.numeric {
            self.remember_space(&space.id.key, numeric);
        }
        Ok(space)
    }

    /// The numeric id v2 needs, from whatever the caller happens to know.
    async fn numeric_space_id(&self, space: &SpaceId) -> ApiResult<String> {
        if let Some(numeric) = space.numeric.as_ref().filter(|n| !n.is_empty()) {
            self.remember_space(&space.key, numeric);
            return Ok(numeric.clone());
        }
        if let Some(numeric) = self.cached_numeric(&space.key) {
            return Ok(numeric);
        }
        if space.key.is_empty() {
            return Err(ApiError::NotFound(
                "space: neither key nor numeric id given".into(),
            ));
        }
        self.fetch_space(&space.key)
            .await?
            .id
            .numeric
            .ok_or_else(|| ApiError::NotFound(format!("space {} has no numeric id", space.key)))
    }

    /// v2 page payloads carry `spaceId`, never the key. Best-effort reverse lookup —
    /// a page is still usable without its space key, so failures degrade to `""`.
    async fn space_key_for(&self, numeric: Option<String>) -> String {
        let Some(numeric) = numeric.filter(|n| !n.is_empty()) else {
            return String::new();
        };
        if let Some(key) = self.cached_key(&numeric) {
            return key;
        }
        let fetched: Option<v2::Space> = self
            .http
            .get_json(&format!("api/v2/spaces/{numeric}"), &[])
            .await
            .ok();
        match fetched {
            Some(space) => {
                let space = space.into_domain();
                self.remember_space(&space.id.key, &numeric);
                space.id.key
            }
            None => String::new(),
        }
    }

    /// The space key a CQL search for `what` needs: v2 knows a space by its
    /// number, CQL by its key.
    async fn search_key(&self, space: &SpaceId, what: &str) -> ApiResult<String> {
        let key = if space.key.is_empty() {
            self.space_key_for(space.numeric.clone()).await
        } else {
            space.key.clone()
        };
        if key.is_empty() {
            return Err(ApiError::NotFound(format!(
                "space: no key to search {what} by"
            )));
        }
        Ok(key)
    }

    async fn fetch_page(&self, id: &PageId) -> ApiResult<v2::Page> {
        self.http
            .get_json(
                &format!("api/v2/pages/{id}"),
                &[
                    ("body-format", "storage".to_string()),
                    ("include-labels", "true".to_string()),
                    ("include-version", "true".to_string()),
                ],
            )
            .await
    }
}

impl CloudClient {
    /// Resolve a comment through the route of its kind.
    async fn resolve_in(&self, kind: CommentKind, id: &CommentId) -> ApiResult<()> {
        let path = format!("api/v2/{}/{id}", comment_collection(kind));
        match self
            .http
            .put_json::<_, serde_json::Value>(&path, &json!({ "resolved": true }))
            .await
        {
            Ok(_) => Ok(()),
            Err(e)
                if matches!(
                    e,
                    ApiError::Auth(_) | ApiError::Forbidden(_) | ApiError::NotFound(_)
                ) =>
            {
                Err(e)
            }
            Err(_) => {
                // Some tenants insist on the full update payload (version + body).
                let current: v2::Comment = self
                    .http
                    .get_json(&path, &[("body-format", "storage".to_string())])
                    .await?;
                let version = current.version.as_ref().and_then(|v| v.number).unwrap_or(1);
                let body = current
                    .body
                    .as_ref()
                    .map(v2::Body::storage_value)
                    .unwrap_or_default();
                let payload = json!({
                    "version": { "number": version + 1, "message": "resolved by confed" },
                    "body": storage_body(&body),
                    "resolved": true,
                });
                let _: serde_json::Value = self.http.put_json(&path, &payload).await?;
                Ok(())
            }
        }
    }
}

impl CloudClient {
    /// The direct replies to one comment, each naming it as its parent.
    async fn comment_children(
        &self,
        kind: CommentKind,
        id: &CommentId,
        page: &PageId,
    ) -> ApiResult<Vec<Comment>> {
        let query = [
            ("body-format", "storage".to_string()),
            ("limit", PAGE_SIZE.to_string()),
        ];
        let children: Vec<v2::Comment> = collect_cursor(
            &self.http,
            &format!("api/v2/{}/{id}/children", comment_collection(kind)),
            &query,
            None,
        )
        .await?;
        Ok(children
            .into_iter()
            .map(|c| {
                let mut reply = c.into_domain(kind, page);
                reply.parent_comment_id.get_or_insert_with(|| id.clone());
                // A reply has no selection of its own.
                reply.anchor = None;
                reply
            })
            .collect())
    }
}

fn comment_collection(kind: CommentKind) -> &'static str {
    match kind {
        CommentKind::Footer => "footer-comments",
        CommentKind::Inline => "inline-comments",
    }
}

fn encode(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

fn storage_body(value: &str) -> serde_json::Value {
    json!({ "representation": "storage", "value": value })
}

#[async_trait]
impl ConfluenceClient for CloudClient {
    fn admin(&self) -> Option<&dyn AdminClient> {
        Some(self)
    }

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn page_url(&self, page: &PageId, space_key: &str) -> String {
        format!("{}/spaces/{}/pages/{}", self.base_url, space_key, page)
    }

    async fn whoami(&self) -> ApiResult<User> {
        // v2 has no current-user endpoint; v1 is the only way to identify ourselves.
        let user: v2::CurrentUser = self.http.get_json("rest/api/user/current", &[]).await?;
        Ok(user.into_domain())
    }

    async fn lookup_user(&self, reference: &UserReference) -> ApiResult<User> {
        // Cloud identifies everybody by account id; the other forms only appear
        // in content migrated from Server, which Cloud resolves the same way.
        let query = match reference {
            UserReference::AccountId(id) => ("accountId", id.clone()),
            UserReference::UserKey(key) => ("key", key.clone()),
            UserReference::Username(name) => ("username", name.clone()),
        };
        let user: v2::CurrentUser = self
            .http
            .get_json("rest/api/user", &[(query.0, query.1)])
            .await?;
        Ok(user.into_domain())
    }

    fn user_profile_url(&self, user: &User) -> String {
        match &user.account_id {
            Some(id) => format!("{}/people/{}", self.base_url, encode(id)),
            None => format!("{}/people", self.base_url),
        }
    }

    async fn get_space(&self, key: &str) -> ApiResult<Space> {
        self.fetch_space(key).await
    }

    async fn list_spaces(&self, limit: Option<usize>) -> ApiResult<Vec<Space>> {
        let per_page = limit.unwrap_or(PAGE_SIZE).clamp(1, PAGE_SIZE);
        let raw: Vec<v2::Space> = collect_cursor(
            &self.http,
            "api/v2/spaces",
            &[("limit", per_page.to_string())],
            limit,
        )
        .await?;
        let spaces: Vec<Space> = raw.into_iter().map(v2::Space::into_domain).collect();
        for space in &spaces {
            if let Some(numeric) = &space.id.numeric {
                self.remember_space(&space.id.key, numeric);
            }
        }
        Ok(spaces)
    }

    async fn list_archived_spaces(&self) -> ApiResult<Vec<Space>> {
        let raw: Vec<v2::Space> = collect_cursor(
            &self.http,
            "api/v2/spaces",
            &[
                ("limit", PAGE_SIZE.to_string()),
                ("status", "archived".to_string()),
            ],
            None,
        )
        .await?;
        let mut spaces: Vec<Space> = raw.into_iter().map(v2::Space::into_domain).collect();
        for space in &mut spaces {
            space.status.get_or_insert_with(|| "archived".to_string());
        }
        Ok(spaces)
    }

    async fn find_space(&self, key: &str) -> ApiResult<Option<Space>> {
        self.cloud_find_space(key).await
    }

    async fn create_space(&self, new: &NewSpace) -> ApiResult<Space> {
        self.cloud_create_space(new).await
    }

    async fn probe_create_space(&self) -> ApiResult<Probe> {
        self.cloud_probe_create_space().await
    }

    async fn list_pages(&self, space: &SpaceId) -> ApiResult<Vec<PageSummary>> {
        let numeric = self.numeric_space_id(space).await?;
        let key = if space.key.is_empty() {
            self.space_key_for(Some(numeric.clone())).await
        } else {
            space.key.clone()
        };
        let raw: Vec<v2::Page> = match collect_cursor(
            &self.http,
            &format!("api/v2/spaces/{numeric}/pages"),
            &[
                ("limit", PAGE_SIZE.to_string()),
                ("status", "current".to_string()),
            ],
            None,
        )
        .await
        {
            Ok(raw) => raw,
            // A v2 route answers a wrong or revoked token with 404, as if the
            // space were not there: ask who we are, and say so if nobody.
            Err(ApiError::NotFound(missing)) => {
                return Err(match self.whoami().await {
                    Err(auth @ ApiError::Auth(_)) => auth,
                    _ => ApiError::NotFound(missing),
                })
            }
            Err(e) => return Err(e),
        };
        Ok(raw.iter().map(|p| p.summary(&key)).collect())
    }

    async fn get_page(&self, id: &PageId, _body: BodyFormat) -> ApiResult<Page> {
        let page = self.fetch_page(id).await?;
        let key = self.space_key_for(page.space_numeric()).await;
        Ok(page.into_domain(&key))
    }

    async fn container_parent(&self, kind: &str, id: &str) -> ApiResult<Option<(String, String)>> {
        let collection = match kind {
            "folder" => "folders",
            "whiteboard" => "whiteboards",
            "database" => "databases",
            "embed" => "embeds",
            _ => return Ok(None),
        };
        let container: serde_json::Value = self
            .http
            .get_json(&format!("api/v2/{collection}/{id}"), &[])
            .await?;
        let parent = match &container["parentId"] {
            serde_json::Value::String(s) if !s.is_empty() => s.clone(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => return Ok(None),
        };
        let parent_kind = container["parentType"]
            .as_str()
            .unwrap_or("page")
            .to_string();
        Ok(Some((parent_kind, parent)))
    }

    async fn get_page_summary(&self, id: &PageId) -> ApiResult<PageSummary> {
        let page: v2::Page = self
            .http
            .get_json(
                &format!("api/v2/pages/{id}"),
                &[("include-version", "true".to_string())],
            )
            .await?;
        let key = self.space_key_for(page.space_numeric()).await;
        Ok(page.into_domain(&key).summary)
    }

    async fn create_page(&self, new: &NewPage) -> ApiResult<Page> {
        let numeric = self.numeric_space_id(&new.space).await?;
        let mut payload = json!({
            "spaceId": numeric,
            "status": "current",
            "title": new.title,
            "body": storage_body(&new.body_storage),
        });
        // A page with no parent goes at the top of the space, where its file
        // is: without `root-level`, Cloud puts it under the space's home page.
        let route = match &new.parent_id {
            Some(parent) => {
                payload["parentId"] = json!(parent.as_str());
                "api/v2/pages"
            }
            None => "api/v2/pages?root-level=true",
        };
        let created: v2::Page = self.http.post_json(route, &payload).await?;

        let key = if new.space.key.is_empty() {
            self.space_key_for(created.space_numeric()).await
        } else {
            new.space.key.clone()
        };
        let mut page = created.into_domain(&key);
        if page.body_storage.is_empty() {
            page.body_storage = new.body_storage.clone();
        }
        // The page exists from here on: a label the server refuses must not
        // turn its creation into an error, or the caller would never learn
        // the page's id and create it again. The page comes back with the
        // labels it has, and the next push adds the rest.
        let mut added = Vec::new();
        for label in &new.labels {
            match self.add_label(&page.summary.id, label).await {
                Ok(()) => added.push(label.clone()),
                Err(e) => {
                    tracing::warn!(
                        target: "confed::http",
                        page = %page.summary.id, %label, error = %e,
                        "page created, but a label could not be added"
                    );
                    break;
                }
            }
        }
        if page.summary.labels.as_ref().is_none_or(Vec::is_empty) || added.len() < new.labels.len()
        {
            page.summary.labels = Some(added);
        }
        Ok(page)
    }

    async fn update_page(&self, id: &PageId, update: &PageUpdate) -> ApiResult<Page> {
        let status = update.status.unwrap_or(PageStatus::Current);
        let mut payload = json!({
            "id": id.as_str(),
            "status": status.as_str(),
            "title": update.title,
            "version": {
                "number": update.version,
                "message": update.message.clone().unwrap_or_default(),
            },
        });
        if let Some(body) = &update.body_storage {
            payload["body"] = storage_body(body);
        }
        if let Some(parent) = &update.parent_id {
            payload["parentId"] = json!(parent.as_str());
        }
        let updated: v2::Page = self
            .http
            .put_json(&format!("api/v2/pages/{id}"), &payload)
            .await?;

        let key = self.space_key_for(updated.space_numeric()).await;
        let mut page = updated.into_domain(&key);
        if page.body_storage.is_empty() {
            if let Some(body) = &update.body_storage {
                page.body_storage = body.clone();
            }
        }
        Ok(page)
    }

    async fn delete_page(&self, id: &PageId) -> ApiResult<()> {
        self.http.delete(&format!("api/v2/pages/{id}")).await
    }

    async fn move_page(&self, id: &PageId, parent: &PageId, pos: Position) -> ApiResult<()> {
        // v2 has no reorder/move endpoint; the v1 move API is still served on Cloud.
        let (position, target) = match pos {
            Position::Append => ("append", parent.to_string()),
            Position::Before(sibling) => ("before", sibling.to_string()),
            Position::After(sibling) => ("after", sibling.to_string()),
        };
        let _: serde_json::Value = self
            .http
            .put_json(
                &format!("rest/api/content/{id}/move/{position}/{target}"),
                &json!({}),
            )
            .await?;
        Ok(())
    }

    async fn move_page_to(
        &self,
        id: &PageId,
        position: MovePosition,
        target: &PageId,
    ) -> ApiResult<()> {
        v1::move_page_to(&self.http, self.flavor(), id, position, target).await
    }

    async fn probe_move(&self, _page: &PageId) -> ApiResult<Probe> {
        v1::probe_move(&self.http).await
    }

    async fn find_page_by_title(
        &self,
        space_key: &str,
        title: &str,
    ) -> ApiResult<Option<PageSummary>> {
        v1::find_page_by_title(&self.http, space_key, title).await
    }

    async fn page_restrictions(&self, id: &PageId) -> ApiResult<Vec<String>> {
        v1::page_restrictions(&self.http, id).await
    }

    async fn page_operations(&self, id: &PageId) -> ApiResult<Option<Vec<String>>> {
        v1::page_operations(&self.http, id).await
    }

    async fn get_labels(&self, id: &PageId) -> ApiResult<Vec<String>> {
        let raw: Vec<v2::Label> = collect_cursor(
            &self.http,
            &format!("api/v2/pages/{id}/labels"),
            &[("limit", PAGE_SIZE.to_string())],
            None,
        )
        .await?;
        Ok(raw.into_iter().map(|l| l.name).collect())
    }

    async fn add_label(&self, id: &PageId, label: &str) -> ApiResult<()> {
        // v2 exposes no label write API.
        let _: serde_json::Value = self
            .http
            .post_json(
                &format!("rest/api/content/{id}/label"),
                &json!([{ "name": label }]),
            )
            .await?;
        Ok(())
    }

    async fn remove_label(&self, id: &PageId, label: &str) -> ApiResult<()> {
        self.http
            .delete(&format!(
                "rest/api/content/{id}/label?name={}",
                encode(label)
            ))
            .await
    }

    async fn list_attachments(&self, id: &PageId) -> ApiResult<Vec<Attachment>> {
        let raw: Vec<v2::Attachment> = collect_cursor(
            &self.http,
            &format!("api/v2/pages/{id}/attachments"),
            &[("limit", PAGE_SIZE.to_string())],
            None,
        )
        .await?;
        Ok(raw.into_iter().map(|a| a.into_domain(id)).collect())
    }

    async fn download_attachment(&self, a: &Attachment, dest: &Path) -> ApiResult<u64> {
        if a.download_url.is_empty() {
            return Err(ApiError::NotFound(format!(
                "attachment {} has no download link",
                a.id
            )));
        }
        let url = resolve_under_base(self.http.base_url(), &a.download_url)?;
        self.http.download_to(url.as_str(), dest).await
    }

    async fn upload_attachment(
        &self,
        page: &PageId,
        file: &Path,
        existing: Option<&AttachmentId>,
    ) -> ApiResult<Attachment> {
        // v1 multipart: v2 is read-only for attachments.
        let path = match existing {
            Some(id) => format!("rest/api/content/{page}/child/attachment/{id}/data"),
            None => format!("rest/api/content/{page}/child/attachment"),
        };
        let response: serde_json::Value = self
            .http
            .upload_multipart(&path, file, "file", &[("minorEdit", "true".to_string())])
            .await?;
        v1::attachment_from_response(response, page)
    }

    async fn delete_attachment(&self, id: &AttachmentId) -> ApiResult<()> {
        self.http.delete(&format!("api/v2/attachments/{id}")).await
    }

    async fn recent_attachment_activity(
        &self,
        space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<ContentActivity> {
        // As for comments: v2 lists attachments page by page only.
        let key = self.search_key(space, "attachments").await?;
        v1::recent_attachment_activity(&self.http, &key, minutes).await
    }

    async fn list_comments(&self, page: &PageId) -> ApiResult<Vec<Comment>> {
        let query = [
            ("body-format", "storage".to_string()),
            ("limit", PAGE_SIZE.to_string()),
        ];
        let footer: Vec<v2::Comment> = collect_cursor(
            &self.http,
            &format!("api/v2/pages/{page}/footer-comments"),
            &query,
            None,
        )
        .await?;
        let inline: Vec<v2::Comment> = collect_cursor(
            &self.http,
            &format!("api/v2/pages/{page}/inline-comments"),
            &query,
            None,
        )
        .await?;

        // Cloud lists only the top of each thread under the page: replies are
        // each comment's `children`, footer replies to any depth, inline ones
        // one level deep.
        let mut out: Vec<Comment> = Vec::new();
        for (kind, roots) in [(CommentKind::Footer, footer), (CommentKind::Inline, inline)] {
            let mut pending: Vec<Comment> = roots
                .into_iter()
                .map(|c| c.into_domain(kind, page))
                .collect();
            pending.reverse();
            while let Some(comment) = pending.pop() {
                let deeper = kind == CommentKind::Footer || comment.parent_comment_id.is_none();
                if deeper {
                    let mut replies = self.comment_children(kind, &comment.id, page).await?;
                    replies.reverse();
                    pending.extend(replies);
                }
                out.push(comment);
            }
        }
        Ok(out)
    }

    async fn recent_comment_activity(
        &self,
        space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<CommentActivity> {
        // v2 lists comments page by page only; CQL, still served by v1, is the
        // one query that spans the space.
        let key = self.search_key(space, "comments").await?;
        v1::recent_comment_activity(&self.http, &key, minutes).await
    }

    async fn add_footer_comment(
        &self,
        page: &PageId,
        body: &str,
        reply_to: Option<&CommentId>,
    ) -> ApiResult<Comment> {
        // A reply names its parent and nothing else: Cloud refuses `pageId`
        // beside `parentCommentId` (400 "Must specify one and only one").
        let payload = match reply_to {
            Some(parent) => {
                json!({ "parentCommentId": parent.as_str(), "body": storage_body(body) })
            }
            None => json!({ "pageId": page.as_str(), "body": storage_body(body) }),
        };
        let created: v2::Comment = self
            .http
            .post_json("api/v2/footer-comments", &payload)
            .await?;
        let mut comment = created.into_domain(CommentKind::Footer, page);
        if comment.body_storage.is_empty() {
            comment.body_storage = body.to_string();
        }
        if comment.parent_comment_id.is_none() {
            comment.parent_comment_id = reply_to.cloned();
        }
        Ok(comment)
    }

    async fn add_inline_comment(
        &self,
        page: &PageId,
        anchor: &InlineAnchor,
        body: &str,
    ) -> ApiResult<Comment> {
        // Cloud matches the selection against text with plain spaces where
        // the page has non-breaking ones, and refuses one holding U+00A0.
        let selection = anchor.text.replace('\u{a0}', " ");
        let payload = json!({
            "pageId": page.as_str(),
            "body": storage_body(body),
            "inlineCommentProperties": {
                "textSelection": selection,
                "textSelectionMatchCount": anchor.match_count.unwrap_or(1),
                "textSelectionMatchIndex": anchor.match_index.unwrap_or(0),
            },
        });
        let created: v2::Comment = match self
            .http
            .post_json("api/v2/inline-comments", &payload)
            .await
        {
            Ok(created) => created,
            // A bare 400 that names nothing: say what was refused.
            Err(ApiError::Server { status: 400, body })
                if body.contains("Can not create inline comment") =>
            {
                return Err(ApiError::Rejected(format!(
                    "Confluence refused an inline comment on \"{selection}\" (occurrence {} \
                         of {}) on page {page}: the text was not found as given in the page; \
                         check that the page on the server has it ({body})",
                    anchor.match_index.unwrap_or(0) + 1,
                    anchor.match_count.unwrap_or(1)
                )));
            }
            Err(e) => return Err(e),
        };
        let mut comment = created.into_domain(CommentKind::Inline, page);
        if comment.body_storage.is_empty() {
            comment.body_storage = body.to_string();
        }
        if comment.anchor.as_ref().is_none_or(|a| a.text.is_empty()) {
            comment.anchor = Some(anchor.clone());
        }
        Ok(comment)
    }

    async fn add_inline_reply(
        &self,
        page: &PageId,
        parent: &CommentId,
        body: &str,
    ) -> ApiResult<Comment> {
        // An inline thread's replies live in the inline API, and name only
        // their parent.
        let payload = json!({ "parentCommentId": parent.as_str(), "body": storage_body(body) });
        let created: v2::Comment = self
            .http
            .post_json("api/v2/inline-comments", &payload)
            .await?;
        let mut comment = created.into_domain(CommentKind::Inline, page);
        if comment.body_storage.is_empty() {
            comment.body_storage = body.to_string();
        }
        comment.parent_comment_id = Some(parent.clone());
        comment.anchor = None;
        Ok(comment)
    }

    async fn resolve_comment(&self, id: &CommentId) -> ApiResult<()> {
        // The id does not say which kind the comment is: an inline thread, or
        // a footer comment, which Cloud resolves too, through its own route.
        match self.resolve_in(CommentKind::Inline, id).await {
            Err(ApiError::NotFound(_) | ApiError::Server { status: 400, .. }) => {
                self.resolve_in(CommentKind::Footer, id).await
            }
            done => done,
        }
    }

    async fn update_comment(&self, id: &CommentId, kind: CommentKind, body: &str) -> ApiResult<()> {
        let path = format!("api/v2/{}/{id}", comment_collection(kind));
        let current: v2::Comment = self.http.get_json(&path, &[]).await?;
        let version = current.version.as_ref().and_then(|v| v.number).unwrap_or(1);
        let payload = json!({
            "version": { "number": version + 1, "message": "edited with confed" },
            "body": storage_body(body),
        });
        let _: serde_json::Value = self.http.put_json(&path, &payload).await?;
        Ok(())
    }

    async fn delete_comment(&self, id: &CommentId, kind: CommentKind) -> ApiResult<()> {
        // Deleting a comment leaves its replies on Cloud: they go first,
        // deepest first. A reply nobody can list is still not a reason to
        // keep the comment asked to go.
        let page = PageId::new("");
        let mut thread: Vec<CommentId> = Vec::new();
        let mut pending = vec![id.clone()];
        while let Some(parent) = pending.pop() {
            let replies = self
                .comment_children(kind, &parent, &page)
                .await
                .unwrap_or_default();
            for reply in replies {
                thread.push(reply.id.clone());
                if kind == CommentKind::Footer {
                    pending.push(reply.id);
                }
            }
        }
        for reply in thread.iter().rev() {
            match self
                .http
                .delete(&format!("api/v2/{}/{reply}", comment_collection(kind)))
                .await
            {
                Ok(()) | Err(ApiError::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        self.http
            .delete(&format!("api/v2/{}/{id}", comment_collection(kind)))
            .await
    }

    async fn search_users(&self, query: &str, limit: usize) -> ApiResult<Vec<User>> {
        v1::search_users(&self.http, query, limit).await
    }

    async fn search_cql(&self, cql: &str, limit: usize) -> ApiResult<Vec<SearchResult>> {
        // CQL search never made it to v2.
        let limit = limit.max(1);
        let raw: Vec<v1::SearchResult> = collect_offset(
            &self.http,
            "rest/api/search",
            &[
                ("cql", cql.to_string()),
                ("expand", v1::SEARCH_EXPAND.to_string()),
            ],
            limit.min(100),
            Some(limit),
        )
        .await?;
        let base = self.http.base_url().clone();
        Ok(raw
            .into_iter()
            .filter_map(|r| {
                r.into_domain(|u| {
                    resolve_under_base(&base, u).map_or_else(|_| u.to_string(), String::from)
                })
            })
            .collect())
    }

    async fn get_page_versions(&self, id: &PageId, limit: usize) -> ApiResult<Vec<PageVersion>> {
        let limit = limit.max(1);
        let raw: Vec<v2::PageVersion> = collect_cursor(
            &self.http,
            &format!("api/v2/pages/{id}/versions"),
            &[("limit", limit.min(PAGE_SIZE).to_string())],
            Some(limit),
        )
        .await?;
        Ok(raw.into_iter().map(v2::PageVersion::into_domain).collect())
    }

    async fn get_page_at_version(&self, id: &PageId, version: u32) -> ApiResult<Page> {
        // v2 can list versions but cannot return a historical body.
        let content: v1::Content = self
            .http
            .get_json(
                &format!("rest/api/content/{id}"),
                &[
                    ("version", version.to_string()),
                    ("expand", "body.storage,version,space,ancestors".to_string()),
                ],
            )
            .await?;
        let mut page = content.into_page("");
        page.summary.version = version;
        Ok(page)
    }
}

#[async_trait]
impl AdminClient for CloudClient {
    async fn create_user(&self, _user: &NewUser) -> ApiResult<User> {
        Err(admin::organization_only(self.flavor(), "create a user"))
    }

    async fn update_user(&self, _username: &str, _update: &UserUpdate) -> ApiResult<()> {
        Err(admin::organization_only(
            self.flavor(),
            "change a user's profile",
        ))
    }

    async fn set_user_enabled(&self, _username: &str, _enabled: bool) -> ApiResult<()> {
        Err(admin::organization_only(
            self.flavor(),
            "disable or enable a user",
        ))
    }

    async fn delete_user(&self, _username: &str) -> ApiResult<()> {
        Err(admin::organization_only(self.flavor(), "delete a user"))
    }

    async fn user_groups(&self, user: &str) -> ApiResult<Vec<Group>> {
        self.admin_user_groups(user).await
    }

    async fn list_groups(&self, limit: Option<usize>) -> ApiResult<Vec<Group>> {
        self.admin_list_groups(limit).await
    }

    async fn create_group(&self, name: &str) -> ApiResult<Group> {
        self.admin_create_group(name).await
    }

    async fn delete_group(&self, name: &str) -> ApiResult<()> {
        self.admin_delete_group(name).await
    }

    async fn group_members(&self, group: &str, limit: Option<usize>) -> ApiResult<Vec<User>> {
        self.admin_group_members(group, limit).await
    }

    async fn add_group_member(&self, group: &str, user: &str) -> ApiResult<()> {
        self.admin_membership(group, user, true).await
    }

    async fn remove_group_member(&self, group: &str, user: &str) -> ApiResult<()> {
        self.admin_membership(group, user, false).await
    }

    async fn space_role_mode(&self) -> ApiResult<RoleMode> {
        self.admin_role_mode().await
    }

    async fn space_permissions(&self, space_key: &str) -> ApiResult<Vec<SpacePermission>> {
        self.admin_space_permissions(space_key).await
    }

    async fn grant_space_permissions(
        &self,
        space_key: &str,
        subject: &Subject,
        operations: &[SpaceOperation],
    ) -> ApiResult<()> {
        self.admin_grant(space_key, subject, operations).await
    }

    async fn revoke_space_permissions(
        &self,
        space_key: &str,
        subject: &Subject,
        operations: &[SpaceOperation],
    ) -> ApiResult<()> {
        self.admin_revoke(space_key, subject, operations).await
    }

    async fn space_roles(&self, space_key: &str) -> ApiResult<Vec<SpaceRole>> {
        self.admin_space_roles(space_key).await
    }

    async fn space_role_assignments(&self, space_key: &str) -> ApiResult<Vec<RoleAssignment>> {
        self.admin_role_assignments(space_key).await
    }

    async fn set_space_role(
        &self,
        space_key: &str,
        subject: &Subject,
        role_id: Option<&str>,
    ) -> ApiResult<()> {
        self.admin_set_role(space_key, subject, role_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> CloudClient {
        CloudClient::new("https://acme.atlassian.net/wiki", Auth::None, 2).unwrap()
    }

    #[test]
    fn browser_urls_use_the_v2_space_path() {
        let c = client();
        assert_eq!(
            c.page_url(&PageId::new("1001"), "DOCS"),
            "https://acme.atlassian.net/wiki/spaces/DOCS/pages/1001"
        );
        assert_eq!(c.base_url(), "https://acme.atlassian.net/wiki");
    }

    #[test]
    fn the_space_cache_answers_in_both_directions() {
        let c = client();
        assert!(c.cached_numeric("DOCS").is_none());
        c.remember_space("DOCS", "500");
        assert_eq!(c.cached_numeric("DOCS").as_deref(), Some("500"));
        assert_eq!(c.cached_key("500").as_deref(), Some("DOCS"));
        // Empty halves are never cached.
        c.remember_space("", "600");
        assert!(c.cached_key("600").is_none());
    }

    #[tokio::test]
    async fn a_numeric_id_on_the_space_needs_no_request() {
        let c = client();
        let id = SpaceId {
            key: "DOCS".into(),
            numeric: Some("500".into()),
        };
        assert_eq!(c.numeric_space_id(&id).await.unwrap(), "500");
        // …and it seeded the cache for the key-only form.
        assert_eq!(
            c.numeric_space_id(&SpaceId::from_key("DOCS"))
                .await
                .unwrap(),
            "500"
        );
    }

    #[test]
    fn label_names_are_percent_encoded_for_the_delete_query() {
        assert_eq!(encode("needs review/urgent"), "needs%20review%2Furgent");
    }
}
