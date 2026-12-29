//! Confluence Data Center client (REST API v1).
//!
//! `base_url` is the Confluence context root, e.g. `https://wiki.corp/confluence`.
//! Everything lives under `rest/api/*`, spaces are addressed by key, and collections
//! page with `start`/`limit`.
//!
//! Inline comments are the exception: REST v1 cannot create, reply to or resolve
//! them, so those go through the undocumented API of the page view itself,
//! `rest/inlinecomments/1.0`. A server outside [`TESTED_MAJORS`] gets a warning
//! in the log before the first such call.

mod admin;
mod inline;
mod space;

use async_trait::async_trait;
use confed_api::admin::AdminClient;
use confed_api::client::ConfluenceClient;
use confed_api::error::{ApiError, ApiResult};
use confed_api::http::{Auth, Http};
use confed_api::paginate::{collect_offset, OffsetPage};
use confed_api::types::{
    Attachment, AttachmentId, BodyFormat, Capabilities, Comment, CommentActivity, CommentId,
    CommentKind, ContentActivity, Flavor, Group, InlineAnchor, MovePosition, NewPage, NewSpace,
    NewUser, Page, PageId, PageSummary, PageUpdate, PageVersion, Position, Probe, SearchResult,
    Space, SpaceId, SpaceOperation, SpacePermission, Subject, User, UserReference, UserUpdate,
};
use confed_api::wire::{resolve_under_base, v1, Id};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::json;
use std::path::Path;

// older instances time out from 200 up (SPEC-0003#s10)
pub(crate) const PAGE_SIZE: usize = 100;

const PAGE_EXPAND: &str = "version,ancestors,metadata.labels,space";
const FULL_PAGE_EXPAND: &str = "body.storage,version,ancestors,metadata.labels,space";
const COMMENT_EXPAND: &str =
    "body.storage,extensions.inlineProperties,extensions.resolution,ancestors,history,container";

// private API of the page view (SPEC-0003#s11)
const INLINE_API: &str = "rest/inlinecomments/1.0/comments";

/// Data Center majors the inline-comment API was captured on.
pub const TESTED_MAJORS: &[u32] = &[9];

// DOM positions only a browser has; an empty list is accepted (SPEC-0003#s11)
const SERIALIZED_HIGHLIGHTS: &str = "[]";

/// A client for one Confluence Data Center instance, on behalf of one credential.
///
/// Its operations are the [`ConfluenceClient`] and [`AdminClient`] traits.
pub struct DcClient {
    http: Http,
    base_url: String,
    capabilities: Capabilities,
    server_version: tokio::sync::OnceCell<Option<String>>,
}

impl DcClient {
    /// Creates a client for the instance at `base_url`, the Confluence context root,
    /// e.g. `https://wiki.corp/confluence`. No request is sent.
    ///
    /// `concurrency` caps the requests in flight; 0 keeps the default for Data Center.
    ///
    /// # Errors
    ///
    /// [`ApiError::Url`] when `base_url` is not a URL the client can use, and
    /// [`ApiError::Network`] when the HTTP client cannot be set up.
    pub fn new(base_url: &str, auth: Auth, concurrency: usize) -> ApiResult<Self> {
        let mut caps = Capabilities::data_center();
        if concurrency > 0 {
            caps.max_request_concurrency = concurrency;
        }
        Ok(Self {
            http: Http::new(base_url, auth, caps.max_request_concurrency)?,
            base_url: base_url.trim_end_matches('/').to_string(),
            capabilities: caps,
            server_version: tokio::sync::OnceCell::new(),
        })
    }

    /// The HTTP layer, for sending a request this client has no operation for.
    #[must_use]
    pub fn http(&self) -> &Http {
        &self.http
    }

    /// Sends requests through `http` instead: one with its own credential, retry
    /// policy or shared request limit.
    #[must_use]
    pub fn with_http(mut self, http: Http) -> Self {
        self.http = http;
        self
    }

    async fn move_by_web_action(
        &self,
        id: &PageId,
        position: MovePosition,
        target: &PageId,
    ) -> ApiResult<()> {
        let target_page = self
            .fetch_content(target.as_str(), &[("expand", "space".to_string())])
            .await?;
        // the form a browser sends, new parent by title (SPEC-0003#s13)
        let mut form = vec![
            ("pageId", id.0.clone()),
            ("spaceKey", target_page.space_key().unwrap_or_default()),
            ("targetTitle", target_page.title.clone().unwrap_or_default()),
            (
                "position",
                match position {
                    MovePosition::Append => "append",
                    // a guess; the caller reads the page back (SPEC-0003#s13)
                    MovePosition::Before => "above",
                    MovePosition::After => "below",
                }
                .to_string(),
            ),
            ("mode", "ASYNC".to_string()),
        ];
        let session = self.open_web_session(id).await?;
        if let Some(session) = &session {
            form.push(("atl_token", session.token.clone()));
        }
        let cookie = session.as_ref().map(|s| s.cookie.as_str());
        let answer = self.http.post_form(MOVE_ACTION, &form, cookie).await?;
        if answer.is_xsrf_refusal() {
            return Err(xsrf_refused(
                self.flavor(),
                match session {
                    Some(_) => "with the session's atl_token",
                    None => "no session token could be had from a page view",
                },
            ));
        }
        judge_web_move(&answer, self.flavor())?;
        // answered before anything has moved (SPEC-0003#s15)
        match long_task_id(&answer.body) {
            Some(task) => self.follow_long_task(&task, "move").await,
            None => Ok(()),
        }
    }

    async fn follow_long_task(&self, task: &str, purpose: &str) -> ApiResult<()> {
        let started = std::time::Instant::now();
        let mut polls = 0u32;
        loop {
            let status: serde_json::Value = self
                .http
                .get_json(&format!("rest/api/longtask/{task}"), &[])
                .await?;
            tracing::debug!(
                target: "confed::http",
                task,
                percent = status["percentageComplete"].as_u64(),
                successful = status["successful"].as_bool(),
                elapsed_ms = status["elapsedTime"].as_u64(),
                "{purpose} task"
            );
            match long_task_state(&status) {
                LongTask::Running => {}
                LongTask::Succeeded => return Ok(()),
                LongTask::Failed(messages) => {
                    return Err(ApiError::Server {
                        status: 500,
                        body: format!(
                            "the {purpose} task {task} finished unsuccessfully: {}",
                            if messages.is_empty() {
                                "no reason given".into()
                            } else {
                                messages
                            }
                        ),
                    })
                }
            }
            // out of patience is not a failure (ADR-0021#d44)
            if started.elapsed() >= LONG_TASK_WAIT {
                return Ok(());
            }
            polls += 1;
            let pause = if polls <= QUICK_POLLS { 100 } else { 500 };
            tokio::time::sleep(std::time::Duration::from_millis(pause)).await;
        }
    }

    // a page view opens the session its forms need (SPEC-0003#s14)
    async fn open_web_session(&self, page: &PageId) -> ApiResult<Option<WebSession>> {
        let answer = self
            .http
            .get_web("pages/viewpage.action", &[("pageId", page.0.clone())], None)
            .await?;
        if answer.status != 200 || answer.is_login_page() || answer.cookies.is_empty() {
            return Ok(None);
        }
        Ok(page_token(&answer.body).map(|token| WebSession {
            cookie: answer.cookies.join("; "),
            token,
        }))
    }

    // page 0 does not exist, so nothing can move (SPEC-0003#s16)
    async fn probe_web_action(&self, viewable: &PageId) -> ApiResult<Probe> {
        let form = vec![
            ("pageId", "0".to_string()),
            ("targetId", "0".to_string()),
            ("position", "append".to_string()),
        ];
        let answer = self.http.post_form(MOVE_ACTION, &form, None).await?;
        let answer = if answer.is_xsrf_refusal() {
            let Some(session) = self.open_web_session(viewable).await? else {
                return Ok(Probe::WebActionRefused);
            };
            let mut form = form;
            form.push(("atl_token", session.token));
            self.http
                .post_form(MOVE_ACTION, &form, Some(&session.cookie))
                .await?
        } else {
            answer
        };
        Ok(match answer.status {
            _ if answer.is_xsrf_refusal() || answer.is_login_page() => Probe::WebActionRefused,
            200..=399 => Probe::WebAction,
            405 => Probe::Unavailable,
            404 if is_unmapped_action(&answer.body) => Probe::Unavailable,
            _ => Probe::Unknown,
        })
    }

    async fn fetch_content(&self, id: &str, query: &[(&str, String)]) -> ApiResult<v1::Content> {
        self.http
            .get_json(&format!("rest/api/content/{id}"), query)
            .await
    }

    // the comment exists by now, so a failure only warns (SPEC-0003#s12)
    async fn put_links_back(&self, comment: &mut Comment, body: &str, posted: &str) {
        if let Err(e) = self
            .update_comment(&comment.id, CommentKind::Inline, body)
            .await
        {
            tracing::warn!(
                target: "confed::api",
                comment = %comment.id, error = %e.full_message(),
                "comment {} was created without its mentions and links, which could not be \
                 added: `confed comment edit {}` adds them",
                comment.id, comment.id
            );
            comment.body_storage = posted.to_string();
        }
    }

    async fn walk_versions(&self, id: &PageId, limit: usize) -> ApiResult<Vec<PageVersion>> {
        let current = self
            .fetch_content(id.as_str(), &[("expand", "version".to_string())])
            .await?;
        let latest = current.version.map(v1::Version::into_domain);
        let Some(latest) = latest else {
            return Ok(Vec::new());
        };
        let mut versions = vec![latest.clone()];
        let mut number = latest.number;
        while versions.len() < limit && number > 1 {
            number -= 1;
            let old = self
                .fetch_content(
                    id.as_str(),
                    &[
                        ("status", "historical".to_string()),
                        ("version", number.to_string()),
                        ("expand", "version".to_string()),
                    ],
                )
                .await;
            match old {
                Ok(content) => {
                    if let Some(v) = content.version.map(v1::Version::into_domain) {
                        versions.push(PageVersion { number, ..v });
                    }
                }
                Err(ApiError::NotFound(_)) => break,
                Err(e) => return Err(e),
            }
        }
        Ok(versions)
    }

    async fn load_version(&self) -> Option<String> {
        self.server_version
            .get_or_init(|| async {
                let manifest = self
                    .http
                    .get_text("rest/applinks/1.0/manifest", &[])
                    .await
                    .ok()?;
                parse_manifest_version(&manifest)
            })
            .await
            .clone()
    }

    async fn warn_if_untested(&self) {
        static WARNED: std::sync::Once = std::sync::Once::new();
        let version = self.load_version().await;
        let major = version
            .as_deref()
            .and_then(|v| v.split('.').next()?.parse::<u32>().ok());
        if major.is_none_or(|m| !TESTED_MAJORS.contains(&m)) {
            WARNED.call_once(|| {
                tracing::warn!(
                    "Confluence Data Center {} has not been tested with confed's inline \
                     comments, which use an undocumented API (tested: {}.x)",
                    version.as_deref().unwrap_or("of unknown version"),
                    TESTED_MAJORS
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(".x, ")
                );
            });
        }
    }

    async fn explain_inline_error(&self, step: &str, err: ApiError) -> ApiError {
        let on = match self.load_version().await {
            Some(v) => format!("Data Center {v}"),
            None => "this Data Center".to_string(),
        };
        match err {
            ApiError::NotFound(body) | ApiError::Server { status: 405, body } => {
                ApiError::Unsupported {
                    flavor: Flavor::DataCenter.as_str(),
                    operation: format!(
                        "{step} ({on} does not answer `{INLINE_API}`: {body}; \
                         add the comment in the browser)"
                    ),
                }
            }
            ApiError::Server { status, body }
                if status == 412 || body.to_ascii_lowercase().contains("selection") =>
            {
                ApiError::Rejected(format!("{step}: {on} refused it (HTTP {status}): {body}"))
            }
            ApiError::Server { status, body } => ApiError::Server {
                status,
                body: format!("{step}: {body}"),
            },
            other => other,
        }
    }
}

fn is_unmapped_action(body: &str) -> bool {
    body.to_ascii_lowercase().contains("action mapped")
}

fn parse_manifest_version(manifest: &str) -> Option<String> {
    let value = if let Some((_, rest)) = manifest.split_once("<version>") {
        rest.split_once('<')?.0.to_string()
    } else {
        let json: serde_json::Value = serde_json::from_str(manifest).ok()?;
        json.get("version")?.as_str()?.to_string()
    };
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn replace_links(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some((before, tail)) = rest
        .find("<ac:link")
        .and_then(|start| rest.split_at_checked(start))
    {
        out.push_str(before);
        let (link, after) = split_link(tail);
        out.push_str(&link_text(link));
        rest = after;
    }
    out.push_str(rest);
    out
}

fn split_link(text: &str) -> (&str, &str) {
    let open_tag = text.split_inclusive('>').next().unwrap_or(text);
    let end = if open_tag.ends_with("/>") {
        open_tag.len()
    } else {
        text.find("</ac:link>")
            .map_or(text.len(), |i| i + "</ac:link>".len())
    };
    text.split_at_checked(end).unwrap_or((text, ""))
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(open)?;
    Some(rest.split_once(close)?.0)
}

fn strip_tags(markup: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for c in markup.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    text
}

fn link_text(link: &str) -> String {
    let attr = |name: &str| between(link, &format!("{name}=\""), "\"").map(str::to_string);
    let label = between(link, "<![CDATA[", "]]>")
        .map(str::to_string)
        .or_else(|| between(link, "<ac:link-body>", "</ac:link-body>").map(strip_tags));
    if let Some(label) = label.filter(|l| !l.trim().is_empty()) {
        return label;
    }
    if link.contains("<ri:user") {
        let who = attr("ri:username")
            .or_else(|| attr("ri:userkey"))
            .unwrap_or_default();
        return format!("@{who}");
    }
    attr("ri:content-title")
        .or_else(|| attr("ri:filename"))
        .unwrap_or_default()
}

fn to_numeric(id: &CommentId) -> serde_json::Value {
    id.as_str()
        .parse::<u64>()
        .map_or_else(|_| id.as_str().into(), Into::into)
}

fn now_millis() -> String {
    chrono::Utc::now().timestamp_millis().to_string()
}

pub(crate) fn encode_path(value: &str) -> String {
    utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC)
        .to_string()
        .replace("%2E", ".")
        .replace("%2D", "-")
        .replace("%5F", "_")
}

fn encode(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

fn storage_body(value: &str) -> serde_json::Value {
    json!({ "storage": { "value": value, "representation": "storage" } })
}

fn ancestors(parent: Option<&PageId>) -> serde_json::Value {
    match parent {
        Some(id) => json!([{ "id": id.as_str() }]),
        None => json!([]),
    }
}

// the only move between spaces there is (SPEC-0003#s13)
const MOVE_ACTION: &str = "pages/movepage.action";

const LONG_TASK_WAIT: std::time::Duration = std::time::Duration::from_secs(120);
const QUICK_POLLS: u32 = 5;

fn long_task_id(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    ["longTaskId", "taskId", "longtaskId"]
        .iter()
        .find_map(|key| match &value[*key] {
            serde_json::Value::String(id) if !id.is_empty() => Some(id.clone()),
            serde_json::Value::Number(id) => Some(id.to_string()),
            _ => None,
        })
}

#[derive(Debug, PartialEq, Eq)]
enum LongTask {
    Running,
    Succeeded,
    Failed(String),
}

// the two fields the server's own dialog reads, no others (SPEC-0003#s15)
fn long_task_state(status: &serde_json::Value) -> LongTask {
    if status["successful"].as_bool() == Some(false) {
        let reason = status["messages"]
            .as_array()
            .and_then(|m| m.last())
            .and_then(|m| m["translation"].as_str().or(m.as_str()))
            .unwrap_or_default()
            .to_string();
        return LongTask::Failed(reason);
    }
    if status["percentageComplete"]
        .as_u64()
        .is_some_and(|p| p >= 100)
    {
        return LongTask::Succeeded;
    }
    LongTask::Running
}

struct WebSession {
    cookie: String,
    token: String,
}

fn enclosing_tag(html: &str, at: usize) -> Option<&str> {
    let start = html.get(..at)?.rfind('<').unwrap_or(at);
    let end = html.get(at..)?.find('>').map_or(html.len(), |i| at + i);
    html.get(start..end)
}

fn page_token(html: &str) -> Option<String> {
    for name in [
        r#"name="ajs-atl-token""#,
        r#"name="atlassian-token""#,
        r#"id="atlassian-token""#,
    ] {
        let Some(tag) = html.find(name).and_then(|at| enclosing_tag(html, at)) else {
            continue;
        };
        if let Some(value) = tag
            .split(r#"content=""#)
            .nth(1)
            .and_then(|v| v.split('"').next())
        {
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn xsrf_refused(flavor: Flavor, detail: &str) -> ApiError {
    ApiError::unsupported(
        flavor,
        format!(
            "move a page: Data Center's web move action (pages/movepage.action) refused the \
             request as a forged form — HTTP 403, missing XSRF security token — with \
             X-Atlassian-Token: no-check, and {detail}"
        ),
    )
}

fn judge_web_move(answer: &confed_api::WebAnswer, flavor: Flavor) -> ApiResult<()> {
    if answer.is_login_page() {
        return Err(ApiError::Auth(format!(
            "pages/movepage.action sent this credential to the login page: the server does not \
             accept it for web actions ({})",
            answer.final_url
        )));
    }
    match answer.status {
        200..=399 => Ok(()),
        404 | 405 => Err(ApiError::unsupported(
            flavor,
            "move a page (neither rest/api/content/{id}/move nor pages/movepage.action answers)",
        )),
        403 => Err(ApiError::Forbidden(
            "pages/movepage.action: HTTP 403: you may not move this page there".into(),
        )),
        status => Err(ApiError::Server {
            status,
            body: "pages/movepage.action".into(),
        }),
    }
}

#[async_trait]
impl ConfluenceClient for DcClient {
    fn admin(&self) -> Option<&dyn AdminClient> {
        Some(self)
    }

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn page_url(&self, page: &PageId, _space_key: &str) -> String {
        format!("{}/pages/viewpage.action?pageId={}", self.base_url, page)
    }

    async fn whoami(&self) -> ApiResult<User> {
        let user: v1::User = self.http.get_json("rest/api/user/current", &[]).await?;
        Ok(user.into_domain())
    }

    async fn lookup_user(&self, reference: &UserReference) -> ApiResult<User> {
        // exactly one of the three is accepted (SPEC-0003#s17)
        let query = match reference {
            UserReference::UserKey(key) => ("key", key.clone()),
            UserReference::Username(name) => ("username", name.clone()),
            UserReference::AccountId(id) => ("accountId", id.clone()),
        };
        let user: v1::User = self
            .http
            .get_json("rest/api/user", &[(query.0, query.1)])
            .await?;
        Ok(user.into_domain())
    }

    fn user_profile_url(&self, user: &User) -> String {
        // profiles are addressed by username, never by userkey (SPEC-0003#s17)
        match &user.username {
            Some(username) => format!("{}/display/~{}", self.base_url, encode_path(username)),
            None => format!("{}/display", self.base_url),
        }
    }

    async fn get_space(&self, key: &str) -> ApiResult<Space> {
        let page: OffsetPage<v1::Space> = self
            .http
            .get_json(
                "rest/api/space",
                &[
                    ("spaceKey", key.to_string()),
                    ("expand", "homepage".to_string()),
                    ("limit", "1".to_string()),
                ],
            )
            .await?;
        page.results
            .into_iter()
            .next()
            .map(v1::Space::into_domain)
            .ok_or_else(|| ApiError::NotFound(format!("space {key}")))
    }

    async fn list_spaces(&self, limit: Option<usize>) -> ApiResult<Vec<Space>> {
        let raw: Vec<v1::Space> = collect_offset(
            &self.http,
            "rest/api/space",
            &[("expand", "homepage".to_string())],
            limit.unwrap_or(PAGE_SIZE).clamp(1, PAGE_SIZE),
            limit,
        )
        .await?;
        Ok(raw.into_iter().map(v1::Space::into_domain).collect())
    }

    async fn list_archived_spaces(&self) -> ApiResult<Vec<Space>> {
        let raw: Vec<v1::Space> = collect_offset(
            &self.http,
            "rest/api/space",
            &[
                ("expand", "homepage".to_string()),
                ("status", "archived".to_string()),
            ],
            PAGE_SIZE,
            None,
        )
        .await?;
        let mut spaces: Vec<Space> = raw.into_iter().map(v1::Space::into_domain).collect();
        for space in &mut spaces {
            space.status.get_or_insert_with(|| "archived".to_string());
        }
        Ok(spaces)
    }

    async fn find_space(&self, key: &str) -> ApiResult<Option<Space>> {
        self.dc_find_space(key).await
    }

    async fn create_space(&self, new: &NewSpace) -> ApiResult<Space> {
        self.dc_create_space(new).await
    }

    async fn probe_create_space(&self) -> ApiResult<Probe> {
        self.dc_probe_create_space().await
    }

    async fn list_pages(&self, space: &SpaceId) -> ApiResult<Vec<PageSummary>> {
        let raw: Vec<v1::Content> = collect_offset(
            &self.http,
            "rest/api/content",
            &[
                ("spaceKey", space.key.clone()),
                ("type", "page".to_string()),
                ("expand", PAGE_EXPAND.to_string()),
            ],
            PAGE_SIZE,
            None,
        )
        .await?;
        Ok(raw.iter().map(|c| c.summary(&space.key)).collect())
    }

    async fn get_page(&self, id: &PageId, _body: BodyFormat) -> ApiResult<Page> {
        let content = self
            .fetch_content(id.as_str(), &[("expand", FULL_PAGE_EXPAND.to_string())])
            .await?;
        Ok(content.into_page(""))
    }

    async fn get_page_summary(&self, id: &PageId) -> ApiResult<PageSummary> {
        let content = self
            .fetch_content(id.as_str(), &[("expand", PAGE_EXPAND.to_string())])
            .await?;
        Ok(content.into_page("").summary)
    }

    async fn create_page(&self, new: &NewPage) -> ApiResult<Page> {
        let payload = json!({
            "type": "page",
            "title": new.title,
            "space": { "key": new.space.key },
            "ancestors": ancestors(new.parent_id.as_ref()),
            "body": storage_body(&new.body_storage),
        });
        let created: v1::Content = self.http.post_json("rest/api/content", &payload).await?;
        let mut page = created.into_page(&new.space.key);
        if page.body_storage.is_empty() {
            page.body_storage = new.body_storage.clone();
        }
        if page.summary.parent_id.is_none() {
            page.summary.parent_id = new.parent_id.clone();
        }
        // the page exists, so a refused label is not an error (ADR-0021#d41)
        let mut added = Vec::new();
        for label in &new.labels {
            match self.add_label(&page.summary.id, label).await {
                Ok(()) => added.push(label.clone()),
                Err(e) => {
                    tracing::warn!(
                        target: "confed::http",
                        page = %page.summary.id, %label, error = %e.full_message(),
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
        let mut payload = json!({
            "id": id.as_str(),
            "type": "page",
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
            payload["ancestors"] = ancestors(Some(parent));
        }
        if let Some(status) = update.status {
            payload["status"] = json!(status.as_str());
        }
        let updated: v1::Content = self
            .http
            .put_json(&format!("rest/api/content/{id}"), &payload)
            .await?;

        let mut page = updated.into_page("");
        if page.body_storage.is_empty() {
            if let Some(body) = &update.body_storage {
                page.body_storage.clone_from(body);
            }
        }
        Ok(page)
    }

    async fn delete_page(&self, id: &PageId) -> ApiResult<()> {
        self.http.delete(&format!("rest/api/content/{id}")).await
    }

    async fn move_page(&self, id: &PageId, parent: &PageId, pos: Position) -> ApiResult<()> {
        match pos {
            Position::Append => {
                let current = self
                    .fetch_content(id.as_str(), &[("expand", "version".to_string())])
                    .await?;
                let next_version = current.version.as_ref().and_then(|v| v.number).unwrap_or(1) + 1;
                let payload = json!({
                    "id": id.as_str(),
                    "type": "page",
                    "title": current.title.clone().unwrap_or_default(),
                    "ancestors": ancestors(Some(parent)),
                    "version": { "number": next_version, "message": "moved by confed" },
                });
                let _: serde_json::Value = self
                    .http
                    .put_json(&format!("rest/api/content/{id}"), &payload)
                    .await?;
                Ok(())
            }
            Position::Before(sibling) | Position::After(sibling) => {
                let position = match pos {
                    Position::Before(_) => MovePosition::Before,
                    _ => MovePosition::After,
                };
                self.move_page_to(id, position, &PageId::new(sibling.to_string()))
                    .await
            }
        }
    }

    async fn move_page_to(
        &self,
        id: &PageId,
        position: MovePosition,
        target: &PageId,
    ) -> ApiResult<()> {
        match v1::move_page_to(&self.http, self.flavor(), id, position, target).await {
            Err(ApiError::Unsupported { .. }) => {
                self.move_by_web_action(id, position, target).await
            }
            other => other,
        }
    }

    async fn probe_move(&self, page: &PageId) -> ApiResult<Probe> {
        match v1::probe_move(&self.http).await? {
            Probe::Unavailable => self.probe_web_action(page).await,
            other => Ok(other),
        }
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
        let raw: Vec<v1::Label> = collect_offset(
            &self.http,
            &format!("rest/api/content/{id}/label"),
            &[],
            PAGE_SIZE,
            None,
        )
        .await?;
        Ok(raw.into_iter().filter_map(|l| l.name).collect())
    }

    async fn add_label(&self, id: &PageId, label: &str) -> ApiResult<()> {
        let _: serde_json::Value = self
            .http
            .post_json(
                &format!("rest/api/content/{id}/label"),
                &json!([{ "prefix": "global", "name": label }]),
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
        let raw: Vec<v1::Content> = collect_offset(
            &self.http,
            &format!("rest/api/content/{id}/child/attachment"),
            &[("expand", "version,container".to_string())],
            PAGE_SIZE,
            None,
        )
        .await?;
        Ok(raw.into_iter().map(|c| c.into_attachment(id)).collect())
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
        // attachments are content (SPEC-0003#s24)
        self.http.delete(&format!("rest/api/content/{id}")).await
    }

    async fn recent_attachment_activity(
        &self,
        space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<ContentActivity> {
        v1::recent_attachment_activity(&self.http, &space.key, minutes).await
    }

    async fn list_comments(&self, page: &PageId) -> ApiResult<Vec<Comment>> {
        let raw: Vec<v1::Content> = collect_offset(
            &self.http,
            &format!("rest/api/content/{page}/child/comment"),
            &[
                ("expand", COMMENT_EXPAND.to_string()),
                ("depth", "all".to_string()),
            ],
            PAGE_SIZE,
            None,
        )
        .await?;
        Ok(raw.into_iter().map(|c| c.into_comment(page)).collect())
    }

    async fn recent_comment_activity(
        &self,
        space: &SpaceId,
        minutes: u64,
    ) -> ApiResult<CommentActivity> {
        v1::recent_comment_activity(&self.http, &space.key, minutes).await
    }

    async fn add_footer_comment(
        &self,
        page: &PageId,
        body: &str,
        reply_to: Option<&CommentId>,
    ) -> ApiResult<Comment> {
        let mut payload = json!({
            "type": "comment",
            "container": { "id": page.as_str(), "type": "page" },
            "body": storage_body(body),
        });
        if let Some(parent) = reply_to {
            payload["ancestors"] = json!([{ "id": parent.as_str() }]);
        }
        let created: v1::Content = self.http.post_json("rest/api/content", &payload).await?;
        let mut comment = created.into_comment(page);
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
        self.warn_if_untested().await;
        let version = self
            .fetch_content(page.as_str(), &[("expand", "version".to_string())])
            .await?
            .summary("")
            .version;
        // a link in the body is answered with a 500 (SPEC-0003#s12)
        let has_links = body.contains("<ac:link");
        let posted_body = replace_links(body);
        // the page view's request, less its author fields (SPEC-0003#s11)
        let payload = json!({
            "originalSelection": anchor.text,
            "body": posted_body,
            "matchIndex": anchor.match_index.unwrap_or(0),
            "numMatches": anchor.match_count.unwrap_or(1),
            "serializedHighlights": SERIALIZED_HIGHLIGHTS,
            "containerId": page.as_str(),
            "containerVersion": version.to_string(),
            "parentCommentId": "0",
            "lastFetchTime": now_millis(),
            "hasDeletePermission": true,
            "hasEditPermission": true,
            "hasResolvePermission": true,
            "resolveProperties": { "resolved": false, "resolvedTime": 0 },
            "deleted": false,
        });
        let created: inline::InlineComment = match self.http.post_json(INLINE_API, &payload).await {
            Ok(c) => c,
            Err(e) => return Err(self.explain_inline_error("create inline comment", e).await),
        };
        let mut comment = created.into_comment(page);
        comment.body_storage = body.to_string();
        if has_links {
            self.put_links_back(&mut comment, body, &posted_body).await;
        }
        if let Some(a) = comment.anchor.as_mut() {
            if a.text.is_empty() {
                a.text.clone_from(&anchor.text);
            }
            a.match_index = anchor.match_index;
            a.match_count = anchor.match_count;
        }
        Ok(comment)
    }

    async fn add_inline_reply(
        &self,
        page: &PageId,
        parent: &CommentId,
        body: &str,
    ) -> ApiResult<Comment> {
        self.warn_if_untested().await;
        // a link in the body is answered with a 500 (SPEC-0003#s12)
        let has_links = body.contains("<ac:link");
        let posted_body = replace_links(body);
        let payload = json!({ "body": posted_body, "commentId": to_numeric(parent) });
        let path = format!(
            "{INLINE_API}/{}/replies?containerId={}",
            encode(parent.as_str()),
            encode(page.as_str())
        );
        let created: inline::InlineComment = match self.http.post_json(&path, &payload).await {
            Ok(c) => c,
            Err(e) => {
                return Err(self
                    .explain_inline_error("reply to inline comment", e)
                    .await)
            }
        };
        let mut comment = created.into_comment(page);
        comment.body_storage = body.to_string();
        if has_links {
            self.put_links_back(&mut comment, body, &posted_body).await;
        }
        if comment.parent_comment_id.is_none() {
            comment.parent_comment_id = Some(parent.clone());
        }
        comment.anchor = None;
        Ok(comment)
    }

    async fn resolve_comment(&self, id: &CommentId) -> ApiResult<()> {
        // the resolve call wants the whole comment back (SPEC-0003#s11)
        let content = self
            .fetch_content(id.as_str(), &[("expand", COMMENT_EXPAND.to_string())])
            .await?;
        let comment = content.into_comment(&PageId::new(""));
        let Some(anchor) = comment
            .anchor
            .filter(|_| comment.kind == CommentKind::Inline)
        else {
            return Err(ApiError::unsupported(
                Flavor::DataCenter,
                "resolve a page (footer) comment — Data Center only resolves inline threads",
            ));
        };
        self.warn_if_untested().await;
        let payload = json!({
            "id": to_numeric(id),
            "originalSelection": anchor.text,
            "body": comment.body_storage,
            "matchIndex": 0,
            "numMatches": 1,
            "serializedHighlights": SERIALIZED_HIGHLIGHTS,
            "containerId": comment.page_id.as_str(),
            "parentCommentId": "0",
            "markerRef": anchor.marker_ref,
            "lastFetchTime": now_millis(),
            "hasDeletePermission": true,
            "hasEditPermission": true,
            "hasResolvePermission": true,
            "resolveProperties": { "resolved": false, "resolvedTime": 0, "resolvedByDangling": false },
            "deleted": false,
        });
        let path = format!(
            "{INLINE_API}/{}/resolve/true/dangling/false",
            encode(id.as_str())
        );
        let answer: inline::ResolveResponse = match self.http.put_json(&path, &payload).await {
            Ok(r) => r,
            Err(e) => return Err(self.explain_inline_error("resolve inline comment", e).await),
        };
        if answer.resolve_properties.is_some_and(|r| !r.resolved) {
            return Err(ApiError::Rejected(format!(
                "resolve inline comment: the server answered but left {id} open"
            )));
        }
        Ok(())
    }

    // comments are content, inline ones too (SPEC-0003#s24)
    async fn update_comment(
        &self,
        id: &CommentId,
        _kind: CommentKind,
        body: &str,
    ) -> ApiResult<()> {
        let current = self
            .fetch_content(id.as_str(), &[("expand", "version,container".to_string())])
            .await?;
        let container = current
            .container
            .as_ref()
            .and_then(|c| c.id.as_ref())
            .map(Id::as_string);
        let version = current.summary("").version;
        let mut payload = json!({
            "id": id.as_str(),
            "type": "comment",
            "version": { "number": version + 1 },
            "body": storage_body(body),
        });
        if let Some(page) = container {
            payload["container"] = json!({ "id": page, "type": "page" });
        }
        let _: v1::Content = self
            .http
            .put_json(&format!("rest/api/content/{id}"), &payload)
            .await?;
        Ok(())
    }

    async fn delete_comment(&self, id: &CommentId, _kind: CommentKind) -> ApiResult<()> {
        self.http.delete(&format!("rest/api/content/{id}")).await
    }

    async fn server_version(&self) -> ApiResult<Option<String>> {
        Ok(self.load_version().await)
    }

    async fn search_users(&self, query: &str, limit: usize) -> ApiResult<Vec<User>> {
        v1::search_users(&self.http, query, limit).await
    }

    async fn search_cql(&self, cql: &str, limit: usize) -> ApiResult<Vec<SearchResult>> {
        let limit = limit.max(1);
        let raw: Vec<v1::SearchResult> = collect_offset(
            &self.http,
            "rest/api/search",
            &[
                ("cql", cql.to_string()),
                ("expand", v1::SEARCH_EXPAND.to_string()),
            ],
            limit.min(PAGE_SIZE),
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
        // some releases have only one of the two, or neither (SPEC-0003#s18)
        for endpoint in ["rest/api/content", "rest/experimental/content"] {
            let listed: ApiResult<Vec<v1::Version>> = collect_offset(
                &self.http,
                &format!("{endpoint}/{id}/version"),
                &[("expand", "content.version".to_string())],
                limit.min(PAGE_SIZE),
                Some(limit),
            )
            .await;
            match listed {
                Ok(raw) => return Ok(raw.into_iter().map(v1::Version::into_domain).collect()),
                Err(ApiError::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }

        self.walk_versions(id, limit).await
    }

    async fn get_page_at_version(&self, id: &PageId, version: u32) -> ApiResult<Page> {
        let content = self
            .fetch_content(
                id.as_str(),
                &[
                    ("version", version.to_string()),
                    ("expand", FULL_PAGE_EXPAND.to_string()),
                ],
            )
            .await?;
        let mut page = content.into_page("");
        page.summary.version = version;
        Ok(page)
    }
}

#[async_trait]
impl AdminClient for DcClient {
    async fn create_user(&self, user: &NewUser) -> ApiResult<User> {
        self.admin_create_user(user).await
    }

    async fn update_user(&self, username: &str, update: &UserUpdate) -> ApiResult<()> {
        self.admin_update_user(username, update).await
    }

    async fn set_user_enabled(&self, username: &str, enabled: bool) -> ApiResult<()> {
        self.admin_set_user_enabled(username, enabled).await
    }

    async fn delete_user(&self, username: &str) -> ApiResult<()> {
        self.admin_delete_user(username).await
    }

    async fn user_groups(&self, user: &str) -> ApiResult<Vec<Group>> {
        self.fetch_user_groups(user).await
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
        self.fetch_group_members(group, limit).await
    }

    async fn add_group_member(&self, group: &str, user: &str) -> ApiResult<()> {
        self.admin_set_membership(group, user, true).await
    }

    async fn remove_group_member(&self, group: &str, user: &str) -> ApiResult<()> {
        self.admin_set_membership(group, user, false).await
    }

    async fn space_permissions(&self, space_key: &str) -> ApiResult<Vec<SpacePermission>> {
        self.fetch_space_permissions(space_key).await
    }

    async fn grant_space_permissions(
        &self,
        space_key: &str,
        subject: &Subject,
        operations: &[SpaceOperation],
    ) -> ApiResult<()> {
        self.admin_change_space_permissions(space_key, subject, operations, true)
            .await
    }

    async fn revoke_space_permissions(
        &self,
        space_key: &str,
        subject: &Subject,
        operations: &[SpaceOperation],
    ) -> ApiResult<()> {
        self.admin_change_space_permissions(space_key, subject, operations, false)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_background_task_is_read_however_it_reports_itself() {
        assert_eq!(
            long_task_id(r#"{"complete":false,"longTaskId":"9000000t1"}"#).as_deref(),
            Some("9000000t1")
        );
        assert_eq!(long_task_id("<html>Moved</html>"), None);
        let state = |v: serde_json::Value| long_task_state(&v);
        assert_eq!(
            state(serde_json::json!({ "percentageComplete": 40, "successful": true })),
            LongTask::Running
        );
        assert_eq!(
            state(serde_json::json!({ "percentageComplete": 100, "successful": true })),
            LongTask::Succeeded
        );
        assert_eq!(
            state(serde_json::json!({ "finished": true, "successful": true })),
            LongTask::Running
        );
        assert_eq!(
            state(
                serde_json::json!({ "percentageComplete": 30, "successful": false,
                "messages": [{ "translation": "Moving" },
                             { "translation": "A page with this title already exists" }] })
            ),
            LongTask::Failed("A page with this title already exists".into())
        );
    }

    fn client() -> DcClient {
        DcClient::new("https://wiki.corp/confluence", Auth::None, 2).unwrap()
    }

    #[test]
    fn browser_urls_use_the_page_id_action() {
        let c = client();
        assert_eq!(
            c.page_url(&PageId::new("1001"), "DOCS"),
            "https://wiki.corp/confluence/pages/viewpage.action?pageId=1001"
        );
    }

    #[test]
    fn links_become_the_text_a_reader_sees() {
        let body = "<p>Ask <ac:link><ri:user ri:userkey=\"ff8081\" /></ac:link> about \
                    <ac:link><ri:page ri:content-title=\"CH-200.1\" /><ac:plain-text-link-body><![CDATA[the spec]]></ac:plain-text-link-body></ac:link> \
                    and <ac:link><ri:page ri:content-title=\"Glossary\" /></ac:link>.</p>";
        assert_eq!(
            replace_links(body),
            "<p>Ask @ff8081 about the spec and Glossary.</p>"
        );
        assert_eq!(replace_links("<p>plain</p>"), "<p>plain</p>");
    }

    #[test]
    fn capabilities_report_the_data_center_gaps() {
        let c = client();
        assert_eq!(c.flavor(), Flavor::DataCenter);
        assert!(
            c.capabilities().inline_comment_create,
            "through the inline-comment plugin API"
        );
        assert!(c.capabilities().comment_resolve);
        assert!(!c.capabilities().adf);
    }

    #[test]
    fn ancestors_are_omitted_for_root_pages() {
        assert_eq!(ancestors(None).to_string(), "[]");
        assert_eq!(
            ancestors(Some(&PageId::new("7"))).to_string(),
            r#"[{"id":"7"}]"#
        );
    }
}
