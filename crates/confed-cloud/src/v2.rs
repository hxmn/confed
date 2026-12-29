//! The answers of Confluence Cloud's REST v2, and their mapping onto [`confed_api::types`].
//!
//! Every field a site may leave out is an `Option`.

use confed_api::paginate::CursorPage;
use confed_api::types::{
    AttachmentId, CommentId, CommentKind, InlineAnchor, PageId, PageStatus, PageSummary, SpaceId,
    User,
};
use confed_api::wire::Id;
use serde::Deserialize;

/// A space, from `api/v2/spaces`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Space {
    /// The numeric id v2 addresses the space by.
    pub id: Id,
    /// The key people know the space by, e.g. `DOCS`; a personal space's starts with `~`.
    pub key: String,
    /// The display name.
    #[serde(default)]
    pub name: Option<String>,
    /// `global`, `personal`, or another type the site has.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// The page the space opens with.
    #[serde(default)]
    pub homepage_id: Option<Id>,
    /// `current` or `archived`.
    #[serde(default)]
    pub status: Option<String>,
}

impl Space {
    /// The space as confed knows it; a space without a name takes its key for one.
    #[must_use]
    pub fn into_domain(self) -> confed_api::types::Space {
        confed_api::types::Space {
            id: SpaceId {
                key: self.key.clone(),
                numeric: Some(self.id.as_string()),
            },
            name: self.name.unwrap_or(self.key),
            kind: self.kind,
            homepage_id: self.homepage_id.map(|h| PageId::new(h.as_string())),
            status: self.status.map(|s| s.to_ascii_lowercase()),
        }
    }
}

/// One version of a page, comment or attachment.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    /// Counts up from 1.
    #[serde(default)]
    pub number: Option<u32>,
    /// The version comment its author left; may be empty.
    #[serde(default)]
    pub message: Option<String>,
    /// When it was saved, ISO 8601.
    #[serde(default)]
    pub created_at: Option<String>,
    /// The account id of who saved it.
    #[serde(default)]
    pub author_id: Option<String>,
}

/// A body in one representation.
#[derive(Debug, Deserialize)]
pub struct BodyValue {
    /// The markup itself.
    #[serde(default)]
    pub value: Option<String>,
}

/// The body of a page or comment, in the representations asked for.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Body {
    /// Storage format, sent for `body-format=storage`.
    #[serde(default)]
    pub storage: Option<BodyValue>,
    /// Atlassian Document Format, sent for `body-format=atlas_doc_format`, which confed never
    /// asks for.
    #[serde(default)]
    pub atlas_doc_format: Option<BodyValue>,
}

impl Body {
    /// The storage-format markup; empty when the answer has none.
    #[must_use]
    pub fn storage_value(&self) -> String {
        self.storage
            .as_ref()
            .and_then(|s| s.value.clone())
            .unwrap_or_default()
    }
}

/// A label on a page.
#[derive(Debug, Deserialize)]
pub struct Label {
    /// The label without its prefix.
    pub name: String,
}

/// A page, from the page routes and from listings, which leave out the body and labels.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    /// The content id.
    pub id: Id,
    /// `current`, `archived`, `draft`, `trashed` or `deleted`.
    #[serde(default)]
    pub status: Option<String>,
    /// Unique within the space.
    #[serde(default)]
    pub title: Option<String>,
    /// The numeric id of the space; the key is never sent.
    #[serde(default)]
    pub space_id: Option<Id>,
    /// What the page sits under; not always a page, see `parent_type`.
    #[serde(default)]
    pub parent_id: Option<Id>,
    /// `page`, `folder`, `whiteboard`, `database` or `embed`.
    #[serde(default)]
    pub parent_type: Option<String>,
    /// The account id of who created the page.
    #[serde(default)]
    pub author_id: Option<String>,
    /// When the page was created, ISO 8601.
    #[serde(default)]
    pub created_at: Option<String>,
    /// The page's place among the children of its parent.
    #[serde(default)]
    pub position: Option<i64>,
    /// The version this answer describes.
    #[serde(default)]
    pub version: Option<Version>,
    /// Sent only when a body format is asked for.
    #[serde(default)]
    pub body: Option<Body>,
    /// Sent only with `include-labels=true`.
    #[serde(default)]
    pub labels: Option<CursorPage<Label>>,
}

impl Page {
    /// The numeric id of the page's space.
    #[must_use]
    pub fn space_numeric(&self) -> Option<String> {
        self.space_id.as_ref().map(Id::as_string)
    }

    /// The page without its body. `space_key` is the caller's to supply: v2 answers have only
    /// the numeric id.
    pub fn summary(&self, space_key: &str) -> PageSummary {
        let version = self.version.as_ref();
        PageSummary {
            id: PageId::new(self.id.as_string()),
            title: self.title.clone().unwrap_or_default(),
            space_key: space_key.to_string(),
            // a page in a folder is top-level, its container kept apart (SPEC-0002#s20)
            parent_id: self
                .parent_id
                .as_ref()
                .filter(|_| self.parent_type.as_deref().is_none_or(|t| t == "page"))
                .map(|p| PageId::new(p.as_string())),
            container_parent: self.parent_type.clone().filter(|t| t != "page"),
            container_id: self
                .parent_id
                .as_ref()
                .filter(|_| self.parent_type.as_deref().is_some_and(|t| t != "page"))
                .map(Id::as_string),
            position: self.position,
            version: version.and_then(|v| v.number).unwrap_or(1),
            status: self
                .status
                .as_deref()
                .map_or(PageStatus::Current, PageStatus::parse),
            labels: self
                .labels
                .as_ref()
                .map(|l| l.results.iter().map(|x| x.name.clone()).collect()),
            // an account id; a name would cost a lookup per page (ADR-0021#d47)
            author: version
                .and_then(|v| v.author_id.clone())
                .or_else(|| self.author_id.clone()),
            created_at: self.created_at.clone(),
            updated_at: version.and_then(|v| v.created_at.clone()),
        }
    }

    /// The page with its body, which is empty when the answer has none; `space_key` as for
    /// [`Page::summary`].
    #[must_use]
    pub fn into_domain(self, space_key: &str) -> confed_api::types::Page {
        let summary = self.summary(space_key);
        let body_storage = self
            .body
            .as_ref()
            .map(Body::storage_value)
            .unwrap_or_default();
        confed_api::types::Page {
            summary,
            body_storage,
        }
    }
}

/// A file attached to a page.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    /// The attachment id, e.g. `att1001`.
    pub id: Id,
    /// The file name.
    #[serde(default)]
    pub title: Option<String>,
    /// The page it is attached to.
    #[serde(default)]
    pub page_id: Option<Id>,
    /// In bytes.
    #[serde(default)]
    pub file_size: Option<u64>,
    /// The media type stored at upload, e.g. `image/png`.
    #[serde(default)]
    pub media_type: Option<String>,
    /// The current version; each upload of the same file adds one.
    #[serde(default)]
    pub version: Option<Version>,
    /// Where the file is downloaded from, relative to the site and without `/wiki`.
    #[serde(default)]
    pub download_link: Option<String>,
}

impl Attachment {
    /// The attachment as confed knows it, on `fallback_page` when the answer names no page.
    #[must_use]
    pub fn into_domain(self, fallback_page: &PageId) -> confed_api::types::Attachment {
        let page_id = self
            .page_id
            .map_or_else(|| fallback_page.clone(), |p| PageId::new(p.as_string()));
        confed_api::types::Attachment {
            id: AttachmentId::new(self.id.as_string()),
            page_id,
            filename: self.title.unwrap_or_default(),
            media_type: self.media_type,
            file_size: self.file_size,
            version: self.version.and_then(|v| v.number).unwrap_or(1),
            download_url: self.download_link.unwrap_or_default(),
        }
    }
}

/// What an inline comment is attached to.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineProperties {
    /// The `ac:ref` of the comment's marker in the page's storage format.
    #[serde(default)]
    pub inline_marker_ref: Option<String>,
    /// The text selected when the comment was made.
    #[serde(default)]
    pub inline_original_selection: Option<String>,
}

/// A footer or inline comment; the route it came from tells which.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    /// The content id.
    pub id: Id,
    /// The page commented on; `None` when the answer leaves it out.
    #[serde(default)]
    pub page_id: Option<Id>,
    /// The comment this one replies to; `None` at the top of a thread.
    #[serde(default)]
    pub parent_comment_id: Option<Id>,
    /// The current version, with its author and time.
    #[serde(default)]
    pub version: Option<Version>,
    /// Sent only when a body format is asked for.
    #[serde(default)]
    pub body: Option<Body>,
    /// On inline comments: `open`, `resolved`, or `dangling` when the text is gone.
    #[serde(default)]
    pub resolution_status: Option<String>,
    /// On inline comments: what they are attached to.
    #[serde(default)]
    pub properties: Option<InlineProperties>,
}

impl Comment {
    /// The comment as confed knows it. `kind` is that of the route it came from, and
    /// `fallback_page` is the page when the answer names none.
    #[must_use]
    pub fn into_domain(
        self,
        kind: CommentKind,
        fallback_page: &PageId,
    ) -> confed_api::types::Comment {
        let status = self.resolution_status.as_deref().unwrap_or("");
        let anchor = (kind == CommentKind::Inline).then(|| {
            let props = self.properties.unwrap_or_default();
            InlineAnchor {
                text: props.inline_original_selection.unwrap_or_default(),
                context_before: String::new(),
                context_after: String::new(),
                marker_ref: props.inline_marker_ref,
                orphaned: status.eq_ignore_ascii_case("dangling"),
                ..Default::default()
            }
        });
        let version = self.version;
        confed_api::types::Comment {
            id: CommentId::new(self.id.as_string()),
            page_id: self
                .page_id
                .map_or_else(|| fallback_page.clone(), |p| PageId::new(p.as_string())),
            parent_comment_id: self
                .parent_comment_id
                .map(|p| CommentId::new(p.as_string())),
            kind,
            author: version.as_ref().and_then(|v| v.author_id.clone()),
            created_at: version.as_ref().and_then(|v| v.created_at.clone()),
            body_storage: self
                .body
                .as_ref()
                .map(Body::storage_value)
                .unwrap_or_default(),
            resolved: status.eq_ignore_ascii_case("resolved"),
            anchor,
        }
    }
}

/// An entry of a page's history, from `api/v2/pages/{id}/versions`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageVersion {
    /// Counts up from 1.
    #[serde(default)]
    pub number: Option<u32>,
    /// The version comment its author left; may be empty.
    #[serde(default)]
    pub message: Option<String>,
    /// When it was saved, ISO 8601.
    #[serde(default)]
    pub created_at: Option<String>,
    /// The account id of who saved it.
    #[serde(default)]
    pub author_id: Option<String>,
}

impl PageVersion {
    /// The version as confed knows it; an empty message is none.
    #[must_use]
    pub fn into_domain(self) -> confed_api::PageVersion {
        confed_api::PageVersion {
            number: self.number.unwrap_or(1),
            author: self.author_id,
            when: self.created_at,
            message: self.message.filter(|m| !m.is_empty()),
        }
    }
}

/// A person, from the v1 user and group routes.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentUser {
    /// The Atlassian account id, which is how Cloud identifies people.
    #[serde(default)]
    pub account_id: Option<String>,
    /// The login name, which Cloud no longer sends.
    #[serde(default)]
    pub username: Option<String>,
    /// The name to show; may be the public name, by the person's privacy settings.
    #[serde(default)]
    pub display_name: Option<String>,
    /// The public name or nickname.
    #[serde(default)]
    pub public_name: Option<String>,
    /// `None` when the person hides it.
    #[serde(default)]
    pub email: Option<String>,
}

impl CurrentUser {
    /// The person as confed knows them, by the best name the answer has.
    #[must_use]
    pub fn into_domain(self) -> User {
        let display_name = self
            .display_name
            .or_else(|| self.public_name.clone())
            .or_else(|| self.username.clone())
            .or_else(|| self.account_id.clone())
            .unwrap_or_else(|| "unknown".to_string());
        User {
            user_key: None,
            account_id: self.account_id,
            username: self.username,
            display_name,
            email: self.email,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_maps_body_version_parent_and_labels() {
        let json = serde_json::json!({
            "id": "1001",
            "status": "current",
            "title": "Onboarding",
            "spaceId": "500",
            "parentId": "900",
            "createdAt": "2026-01-01T00:00:00Z",
            "version": { "number": 7, "createdAt": "2026-02-02T00:00:00Z", "authorId": "acc-1" },
            "body": { "storage": { "value": "<p>hi</p>", "representation": "storage" } },
            "labels": { "results": [{ "name": "guide" }, { "name": "team" }] }
        });
        let page: Page = serde_json::from_value(json).unwrap();
        assert_eq!(page.space_numeric().as_deref(), Some("500"));
        let domain = page.into_domain("DOCS");
        assert_eq!(domain.body_storage, "<p>hi</p>");
        assert_eq!(domain.summary.version, 7);
        assert_eq!(domain.summary.parent_id, Some(PageId::new("900")));
        assert_eq!(domain.summary.space_key, "DOCS");
        assert_eq!(
            domain.summary.labels,
            Some(vec!["guide".to_string(), "team".to_string()])
        );
        assert_eq!(domain.summary.status, PageStatus::Current);
        assert_eq!(
            domain.summary.updated_at.as_deref(),
            Some("2026-02-02T00:00:00Z")
        );
    }

    #[test]
    fn a_page_under_a_folder_is_top_level_and_says_so() {
        let page: Page = serde_json::from_value(serde_json::json!({
            "id": "1001", "title": "Notes", "parentId": "77", "parentType": "folder"
        }))
        .unwrap();
        let summary = page.summary("DOCS");
        assert!(summary.parent_id.is_none(), "no parent confed could list");
        assert_eq!(summary.container_parent.as_deref(), Some("folder"));

        let page: Page = serde_json::from_value(serde_json::json!({
            "id": "1002", "parentId": "1001", "parentType": "page"
        }))
        .unwrap();
        assert_eq!(page.summary("DOCS").parent_id, Some(PageId::new("1001")));
    }

    #[test]
    fn a_page_without_optional_fields_still_parses() {
        let page: Page = serde_json::from_value(serde_json::json!({ "id": 42 })).unwrap();
        let domain = page.into_domain("");
        assert_eq!(domain.summary.id, PageId::new("42"));
        assert_eq!(domain.summary.version, 1);
        assert!(domain.summary.parent_id.is_none());
        assert_eq!(domain.body_storage, "");
    }

    #[test]
    fn inline_comment_resolution_status_drives_resolved_and_orphaned() {
        let mk = |status: &str| -> confed_api::types::Comment {
            let c: Comment = serde_json::from_value(serde_json::json!({
                "id": "5",
                "pageId": "1001",
                "resolutionStatus": status,
                "properties": { "inlineMarkerRef": "m-1", "inlineOriginalSelection": "checklist" },
                "body": { "storage": { "value": "<p>note</p>" } }
            }))
            .unwrap();
            c.into_domain(CommentKind::Inline, &PageId::new("1001"))
        };
        let open = mk("open");
        assert!(!open.resolved);
        assert_eq!(open.anchor.as_ref().unwrap().text, "checklist");
        assert_eq!(
            open.anchor.as_ref().unwrap().marker_ref.as_deref(),
            Some("m-1")
        );
        assert!(mk("resolved").resolved);
        assert!(mk("dangling").anchor.unwrap().orphaned);
    }

    #[test]
    fn footer_comments_have_no_anchor() {
        let c: Comment = serde_json::from_value(serde_json::json!({
            "id": "6", "pageId": "1001", "body": { "storage": { "value": "<p>x</p>" } }
        }))
        .unwrap();
        let domain = c.into_domain(CommentKind::Footer, &PageId::new("1001"));
        assert!(domain.anchor.is_none());
        assert!(!domain.resolved);
    }

    #[test]
    fn current_user_falls_back_through_the_name_fields() {
        let u: CurrentUser =
            serde_json::from_value(serde_json::json!({ "accountId": "acc-9" })).unwrap();
        assert_eq!(u.into_domain().display_name, "acc-9");
    }
}
