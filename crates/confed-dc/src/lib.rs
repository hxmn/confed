//! Confluence Data Center client (REST API v1).
//!
//! `base_url` is the Confluence context root, e.g. `https://wiki.corp/confluence`.
//! Everything lives under `rest/api/*`, spaces are addressed by key, and collections
//! page with `start`/`limit`.
//!
//! Inline comments are the exception: REST v1 cannot create, reply to or resolve
//! them, so those go through the private plugin API the page view itself uses,
//! `rest/inlinecomments/1.0`. It is undocumented and may change in any release;
//! the request shapes come from captures of DC 9.5.4 (`tests/fixtures/dc-inline`),
//! majors outside [`TESTED_MAJORS`] get a warning, and its failures name the step
//! that failed.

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

/// v1 collections are happiest at 100 per request; 200+ times out on older instances.
pub(crate) const PAGE_SIZE: usize = 100;

/// The expansions a page needs to fill a [`PageSummary`] without extra round trips.
const PAGE_EXPAND: &str = "version,ancestors,metadata.labels,space";
const FULL_PAGE_EXPAND: &str = "body.storage,version,ancestors,metadata.labels,space";
const COMMENT_EXPAND: &str =
    "body.storage,extensions.inlineProperties,extensions.resolution,ancestors,history,container";

/// The private inline-comment API.
const INLINE_API: &str = "rest/inlinecomments/1.0/comments";

/// Data Center majors the inline-comment API was captured on.
pub const TESTED_MAJORS: &[u32] = &[9];

/// What the page view sends for highlight positions. The real value records
/// DOM positions confed cannot reproduce; the server accepts an empty list.
const SERIALIZED_HIGHLIGHTS: &str = "[]";

pub struct DcClient {
    http: Http,
    base_url: String,
    capabilities: Capabilities,
    /// The product version, fetched once on first use of the private API.
    version: tokio::sync::OnceCell<Option<String>>,
}

impl DcClient {
    /// `base_url` is the Confluence context root, e.g. `https://wiki.corp/confluence`.
    pub fn new(base_url: &str, auth: Auth, concurrency: usize) -> ApiResult<Self> {
        let mut caps = Capabilities::data_center();
        if concurrency > 0 {
            caps.max_request_concurrency = concurrency;
        }
        Ok(Self {
            http: Http::new(base_url, auth, caps.max_request_concurrency)?,
            base_url: base_url.trim_end_matches('/').to_string(),
            capabilities: caps,
            version: tokio::sync::OnceCell::new(),
        })
    }

    pub fn http(&self) -> &Http {
        &self.http
    }

    pub fn with_http(mut self, http: Http) -> Self {
        self.http = http;
        self
    }

    /// Move a page the way the browser's "Move page" dialog does, through
    /// `pages/movepage.action`: Data Center's REST API has no move between
    /// spaces. The action keeps the page's id and history like the REST move.
    ///
    /// It is not a documented API. The form is the one a 9.5 browser was seen
    /// to send: the page, the destination space, the new parent *by title*,
    /// the position, `mode=ASYNC`, and the session's `atl_token`. The session
    /// is opened as a browser's is, by viewing the page;
    /// `X-Atlassian-Token: no-check` goes too, which is what lets a script
    /// through where no session can be had. A refusal by the XSRF check
    /// ("Session Expired", 403) is exit 9.
    ///
    /// The server answers before it has moved anything — `complete: false`,
    /// and a `longTaskId` — and moves the pages in a background task. That
    /// task is followed through `rest/api/longtask/{id}` until it finishes;
    /// one that finishes unsuccessfully is an error with its messages. Even
    /// then the caller reads the pages back: this answers for the task, not
    /// for where the pages are.
    async fn move_by_web_action(
        &self,
        id: &PageId,
        position: MovePosition,
        target: &PageId,
    ) -> ApiResult<()> {
        let target_page = self
            .fetch_content(target.as_str(), &[("expand", "space".to_string())])
            .await?;
        let mut form = vec![
            ("pageId", id.0.clone()),
            ("spaceKey", target_page.space_key().unwrap_or_default()),
            ("targetTitle", target_page.title.clone().unwrap_or_default()),
            (
                "position",
                match position {
                    MovePosition::Append => "append",
                    // Not yet seen in a browser's request; a wrong guess is
                    // caught when the page is read back.
                    MovePosition::Before => "above",
                    MovePosition::After => "below",
                }
                .to_string(),
            ),
            ("mode", "ASYNC".to_string()),
        ];
        let session = self.web_session(id).await?;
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
        match long_task_id(&answer.body) {
            Some(task) => self.follow_long_task(&task, "move").await,
            None => Ok(()),
        }
    }

    /// Follow a background task until it finishes: `rest/api/longtask/{id}`.
    /// Gives up waiting — not failing — after [`LONG_TASK_WAIT`]: the caller
    /// keeps checking where the pages are for as long as it was told to.
    /// `purpose` names the task in logs and errors ("move", "user deletion").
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
            if started.elapsed() >= LONG_TASK_WAIT {
                return Ok(());
            }
            // The dialog's pace: five quick looks, then every half second.
            polls += 1;
            let pause = if polls <= 5 { 100 } else { 500 };
            tokio::time::sleep(std::time::Duration::from_millis(pause)).await;
        }
    }

    /// The web UI's session, as a browser holds it after viewing `page`: its
    /// cookie, and the `atl_token` the page carries for its forms. `None`
    /// when the server keeps no session for this credential.
    async fn web_session(&self, page: &PageId) -> ApiResult<Option<WebSession>> {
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

    /// Whether the web move action takes a scripted request past its XSRF
    /// check, asked about page 0, which does not exist: the check runs before
    /// the action looks for the page, and there is nothing to move.
    async fn probe_web_action(&self, page: &PageId) -> ApiResult<Probe> {
        let form = vec![
            ("pageId", "0".to_string()),
            ("targetId", "0".to_string()),
            ("position", "append".to_string()),
        ];
        let answer = self.http.post_form(MOVE_ACTION, &form, None).await?;
        let answer = if answer.is_xsrf_refusal() {
            // The page whose view gives a session is a real one; viewing it
            // changes nothing.
            let Some(session) = self.web_session(page).await? else {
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
            // Struts' own answer for an action that is not there.
            404 if answer.body.to_ascii_lowercase().contains("action mapped") => Probe::Unavailable,
            // Any other 404: no such action, or no page 0 — not told apart.
            _ => Probe::Unknown,
        })
    }

    async fn fetch_content(&self, id: &str, query: &[(&str, String)]) -> ApiResult<v1::Content> {
        self.http
            .get_json(&format!("rest/api/content/{id}"), query)
            .await
    }

    /// Second half of creating a comment with mentions or page links: the
    /// comment exists with plain text, and gets its real body through the
    /// content API, which takes storage as is. A failure here must not fail the
    /// create — the comment is on the server — so it is reported, with the fix.
    async fn put_links_back(&self, comment: &mut Comment, body: &str, posted: &str) {
        if let Err(e) = self
            .update_comment(&comment.id, CommentKind::Inline, body)
            .await
        {
            tracing::warn!(
                target: "confed::api",
                comment = %comment.id, error = %e,
                "comment {} was created without its mentions and links, which could not be \
                 added: `confed comment edit {}` adds them",
                comment.id, comment.id
            );
            comment.body_storage = posted.to_string();
        }
    }

    async fn cached_version(&self) -> Option<String> {
        self.version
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

    /// Before the first call to the private API: warn when this server's major
    /// is one the API was not captured on.
    async fn check_inline_api(&self) {
        let version = self.cached_version().await;
        static WARNED: std::sync::Once = std::sync::Once::new();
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

    /// Name the step that failed and what the status means for this API.
    async fn inline_error(&self, step: &str, err: ApiError) -> ApiError {
        let on = match self.cached_version().await {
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

/// `<version>9.5.4</version>` from the applinks manifest (XML by default,
/// JSON when the server prefers it).
fn parse_manifest_version(manifest: &str) -> Option<String> {
    let value = if let Some(start) = manifest.find("<version>") {
        let rest = &manifest[start + "<version>".len()..];
        rest[..rest.find('<')?].to_string()
    } else {
        let json: serde_json::Value = serde_json::from_str(manifest).ok()?;
        json.get("version")?.as_str()?.to_string()
    };
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// The body without its `<ac:link>` elements, each replaced by the text a reader
/// would see. Data Center's inline-comment API answers 500 to a body with a
/// mention or page link; the comment is created from this, and the real body
/// put through the content API right after.
fn without_ac_links(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(start) = rest.find("<ac:link") {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let open_end = tail.find('>').map_or(tail.len(), |i| i + 1);
        let end = if tail[..open_end].ends_with("/>") {
            open_end
        } else {
            tail.find("</ac:link>")
                .map_or(tail.len(), |i| i + "</ac:link>".len())
        };
        out.push_str(&link_text(&tail[..end]));
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// What a reader sees for one `<ac:link>…</ac:link>`.
fn link_text(link: &str) -> String {
    let between = |s: &str, a: &str, b: &str| -> Option<String> {
        let i = s.find(a)? + a.len();
        let j = s[i..].find(b)? + i;
        Some(s[i..j].to_string())
    };
    let attr = |name: &str| between(link, &format!("{name}=\""), "\"");
    let label = between(link, "<![CDATA[", "]]>").or_else(|| {
        between(link, "<ac:link-body>", "</ac:link-body>").map(|inner| {
            let mut text = String::new();
            let mut in_tag = false;
            for c in inner.chars() {
                match c {
                    '<' => in_tag = true,
                    '>' => in_tag = false,
                    c if !in_tag => text.push(c),
                    _ => {}
                }
            }
            text
        })
    });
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

fn now_millis() -> String {
    chrono::Utc::now().timestamp_millis().to_string()
}

/// A username is a path segment, so `/` and `?` must not survive, but the dots
/// and hyphens usernames are full of should stay readable.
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

/// The web UI's move action, the one the "Move page" dialog submits.
const MOVE_ACTION: &str = "pages/movepage.action";

/// How long to follow a background move task before leaving the waiting to
/// the caller.
const LONG_TASK_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

/// The background task a web action answered with, from its JSON answer.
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

/// Where a background task stands.
#[derive(Debug, PartialEq, Eq)]
enum LongTask {
    Running,
    Succeeded,
    /// With what its messages say.
    Failed(String),
}

/// Read `rest/api/longtask/{id}` the way Data Center's own move dialog does
/// (9.5.4, `page-move-resources.js`): failed as soon as `successful` is
/// false, with the last message's `translation` as the reason; done when it
/// is successful and `percentageComplete` reaches 100. Nothing else in the
/// answer is relied on.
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

/// A web UI session: its cookie, and the token its forms carry.
struct WebSession {
    cookie: String,
    token: String,
}

/// The `atl_token` a Confluence page embeds for its forms.
fn page_token(html: &str) -> Option<String> {
    for name in [
        r#"name="ajs-atl-token""#,
        r#"name="atlassian-token""#,
        r#"id="atlassian-token""#,
    ] {
        let Some(at) = html.find(name) else { continue };
        // The tag around the attribute, whichever order its attributes are in.
        let start = html[..at].rfind('<').unwrap_or(at);
        let end = at + html[at..].find('>').unwrap_or(html.len() - at);
        let tag = &html[start..end];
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

/// What the move form's answer says, short of reading the page back.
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
        // Data Center takes exactly one of these, and userkey is what mentions
        // in page content carry.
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
        // Data Center profiles live at a tilde-prefixed username, not at the
        // opaque key the markup uses.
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
                page.body_storage = body.clone();
            }
        }
        Ok(page)
    }

    async fn delete_page(&self, id: &PageId) -> ApiResult<()> {
        self.http.delete(&format!("rest/api/content/{id}")).await
    }

    async fn move_page(&self, id: &PageId, parent: &PageId, pos: Position) -> ApiResult<()> {
        match pos {
            // Re-parenting is a normal content update with new ancestors, which means
            // it needs a version bump like any other edit.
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
            // Sibling ordering needs a move endpoint: the REST one where there is
            // one, else — Data Center — the web UI's, as for a move between spaces.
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
        // Attachments are content, so they are deleted through the content endpoint.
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
        // A freshly created comment has no `extensions`, so it always parses as a
        // footer comment — which is exactly what this endpoint creates.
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
        self.check_inline_api().await;
        let version = self
            .fetch_content(page.as_str(), &[("expand", "version".to_string())])
            .await?
            .summary("")
            .version;
        // The page view's own request (fixtures/dc-inline/create.request.json),
        // less the author fields the server takes from the credentials.
        let has_links = body.contains("<ac:link");
        let posted_body = if has_links {
            without_ac_links(body)
        } else {
            body.to_string()
        };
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
            Err(e) => return Err(self.inline_error("create inline comment", e).await),
        };
        let mut comment = created.into_comment(page);
        comment.body_storage = body.to_string();
        if has_links {
            self.put_links_back(&mut comment, body, &posted_body).await;
        }
        if let Some(a) = comment.anchor.as_mut() {
            if a.text.is_empty() {
                a.text = anchor.text.clone();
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
        self.check_inline_api().await;
        let parent_id: serde_json::Value = parent
            .as_str()
            .parse::<u64>()
            .map_or_else(|_| parent.as_str().into(), Into::into);
        let has_links = body.contains("<ac:link");
        let posted_body = if has_links {
            without_ac_links(body)
        } else {
            body.to_string()
        };
        let payload = json!({ "body": posted_body, "commentId": parent_id });
        let path = format!(
            "{INLINE_API}/{}/replies?containerId={}",
            encode(parent.as_str()),
            encode(page.as_str())
        );
        let created: inline::InlineComment = match self.http.post_json(&path, &payload).await {
            Ok(c) => c,
            Err(e) => return Err(self.inline_error("reply to inline comment", e).await),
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
        // The page view sends the whole comment back; rebuild it from REST v1.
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
        self.check_inline_api().await;
        let numeric: serde_json::Value = id
            .as_str()
            .parse::<u64>()
            .map_or_else(|_| id.as_str().into(), Into::into);
        let payload = json!({
            "id": numeric,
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
            Err(e) => return Err(self.inline_error("resolve inline comment", e).await),
        };
        if answer.resolve_properties.is_some_and(|r| !r.resolved) {
            return Err(ApiError::Rejected(format!(
                "resolve inline comment: the server answered but left {id} open"
            )));
        }
        Ok(())
    }

    /// Comments are content on Data Center, inline ones included, so the
    /// public REST v1 content endpoint edits and deletes both.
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
        Ok(self.cached_version().await)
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

    /// Version history. `rest/api/content/{id}/version` is missing on some Data
    /// Center releases (9.5.4 answers 404), so the experimental endpoint is
    /// tried next, and failing that each version is read through the content
    /// endpoint every release has. A 404 means a missing page only when the
    /// page itself is missing.
    async fn get_page_versions(&self, id: &PageId, limit: usize) -> ApiResult<Vec<PageVersion>> {
        let limit = limit.max(1);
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
                Err(ApiError::NotFound(_)) => continue,
                Err(e) => return Err(e),
            }
        }

        // No history endpoint: walk back from the current version.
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
                // A version the server no longer keeps ends the walk.
                Err(ApiError::NotFound(_)) => break,
                Err(e) => return Err(e),
            }
        }
        Ok(versions)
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

    async fn space_permissions(&self, space_key: &str) -> ApiResult<Vec<SpacePermission>> {
        self.admin_space_permissions(space_key).await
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
        // `finished` is not something the dialog reads, and neither does confed.
        assert_eq!(
            state(serde_json::json!({ "finished": true, "successful": true })),
            LongTask::Running
        );
        // Failed as soon as it says so, with the last message.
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
            without_ac_links(body),
            "<p>Ask @ff8081 about the spec and Glossary.</p>"
        );
        assert_eq!(without_ac_links("<p>plain</p>"), "<p>plain</p>");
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
