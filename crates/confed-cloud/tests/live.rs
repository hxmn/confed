//! Every endpoint `confed-cloud` calls, exercised once against a live Cloud
//! site, with the answers parsed by the real DTOs (#111, under #119).
//!
//! `#[ignore]`d, and skipped with a printed reason unless the site is named in
//! `CONFED_LIVE_CLOUD_URL`, `CONFED_LIVE_CLOUD_USER` and
//! `CONFED_LIVE_CLOUD_TOKEN` (`docs/scenarios/SCENARIO-0001-live-cloud.md`); `make test-live-cloud`
//! runs them. Everything is made in a `CFT*` space of the test's own, deleted
//! when the test ends, also on a panic. Nothing about the site — host, ids,
//! names — is printed beyond what an assertion needs.

use confed_api::{
    AdminClient, ApiError, Auth, CommentKind, ConfluenceClient, Http, InlineAnchor, MovePosition,
    NewPage, NewSpace, PageId, PageUpdate, Probe, RoleMode, Secret, SpaceId, UserReference,
};
use confed_cloud::CloudClient;
use serde_json::{json, Value};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct Site {
    base_url: String,
    user: String,
    token: String,
}

fn site() -> Option<Site> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    match (
        var("CONFED_LIVE_CLOUD_URL"),
        var("CONFED_LIVE_CLOUD_USER"),
        var("CONFED_LIVE_CLOUD_TOKEN"),
    ) {
        (Some(url), Some(user), Some(token)) => Some(Site {
            base_url: url.trim_end_matches('/').to_string(),
            user,
            token,
        }),
        _ => {
            eprintln!(
                "skipped: set CONFED_LIVE_CLOUD_URL, CONFED_LIVE_CLOUD_USER and \
                 CONFED_LIVE_CLOUD_TOKEN to run the live Cloud tests (docs/scenarios/SCENARIO-0001-live-cloud.md)"
            );
            None
        }
    }
}

fn auth(site: &Site, token: &str) -> Auth {
    Auth::Basic {
        user: site.user.clone(),
        secret: Secret::new(token),
    }
}

fn client(site: &Site) -> CloudClient {
    CloudClient::new(&site.base_url, auth(site, &site.token), 4).expect("a client")
}

/// Plain HTTP with the same credentials, for what the client does not do.
fn raw(site: &Site) -> Http {
    Http::new(&site.base_url, auth(site, &site.token), 1).expect("http")
}

/// A `CFT*` space, deleted when it goes out of scope (v1: Cloud's own delete
/// runs in the background, and the sweep catches one it did not finish).
struct TestSpace {
    space: SpaceId,
    base_url: String,
    user: String,
    token: String,
}

impl Drop for TestSpace {
    fn drop(&mut self) {
        let site = Site {
            base_url: self.base_url.clone(),
            user: self.user.clone(),
            token: self.token.clone(),
        };
        let key = self.space.key.clone();
        let done =
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                Ok::<_, std::io::Error>(runtime.block_on(async move {
                    raw(&site).delete(&format!("rest/api/space/{key}")).await
                }))
            })
            .join();
        if !matches!(done, Ok(Ok(Ok(()) | Err(ApiError::NotFound(_))))) {
            eprintln!(
                "could not delete space {}: `make live-sweep`",
                self.space.key
            );
        }
    }
}

async fn make_space(site: &Site, c: &CloudClient) -> TestSpace {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let key = format!("CFT{}", stamp % 100_000_000);
    let made = c
        .create_space(&NewSpace {
            key: key.clone(),
            name: format!("confed live test {key}"),
            description: Some("Made by the confed test suite; deleted when the test ends.".into()),
            private: false,
        })
        .await
        .expect("POST a space");
    assert_eq!(made.id.key, key);
    TestSpace {
        space: made.id,
        base_url: site.base_url.clone(),
        user: site.user.clone(),
        token: site.token.clone(),
    }
}

fn page(space: &SpaceId, title: &str, parent: Option<&PageId>, body: &str) -> NewPage {
    NewPage {
        space: space.clone(),
        title: title.into(),
        parent_id: parent.cloned(),
        body_storage: body.into(),
        labels: vec![],
    }
}

/// Every endpoint the client calls, in one space: spaces, pages, versions,
/// labels, moves, attachments, comments, search, people, groups and roles.
#[tokio::test]
#[ignore = "live: needs CONFED_LIVE_CLOUD_*; run with `make test-live-cloud`"]
async fn every_endpoint_answers_and_parses() {
    let Some(site) = site() else { return };
    let c = client(&site);

    // People.
    let me = c.whoami().await.expect("GET rest/api/user/current");
    let account = me.account_id.clone().expect("an account id");
    let looked_up = c
        .lookup_user(&UserReference::AccountId(account.clone()))
        .await
        .expect("GET rest/api/user");
    assert_eq!(looked_up.account_id.as_deref(), Some(account.as_str()));
    c.search_users(&me.display_name, 5)
        .await
        .expect("GET user search");

    // Spaces.
    assert!(matches!(
        c.probe_create_space().await,
        Ok(Probe::Available | Probe::Unknown)
    ));
    let ts = make_space(&site, &c).await;
    let space = ts.space.clone();
    let got = c
        .get_space(&space.key)
        .await
        .expect("GET api/v2/spaces?keys=");
    let home = got
        .homepage_id
        .clone()
        .expect("a new space has a home page");
    assert!(c.find_space(&space.key).await.expect("find").is_some());
    c.list_spaces(Some(30)).await.expect("GET api/v2/spaces");
    c.list_archived_spaces().await.expect("GET archived spaces");

    // Pages, at the top of the space when there is no parent (L1). (Cloud's
    // v2 create ignores a version message: checked 2026-12-01.)
    let top = c
        .create_page(&page(&space, "Top", None, "<p>Top.</p>"))
        .await
        .expect("POST page");
    assert_eq!(
        top.summary.parent_id, None,
        "root-level: not under the home page"
    );
    let first = c
        .create_page(&page(
            &space,
            "First",
            Some(&home),
            "<p>One <strong>two</strong>.</p>",
        ))
        .await
        .expect("POST api/v2/pages");
    let id = first.summary.id.clone();
    let fetched = c
        .get_page(&id, confed_api::BodyFormat::Storage)
        .await
        .expect("GET page");
    assert!(
        fetched.body_storage.contains("two"),
        "{}",
        fetched.body_storage
    );
    c.get_page_summary(&id).await.expect("GET page summary");
    let listed = c
        .list_pages(&space)
        .await
        .expect("GET api/v2/spaces/{id}/pages");
    assert!(listed.iter().any(|p| p.id == id));
    let found = c
        .find_page_by_title(&space.key, "First")
        .await
        .expect("find by title");
    assert_eq!(found.map(|p| p.id), Some(id.clone()));

    // Versions: an update, a stale update refused as a conflict, history.
    let update = |version: u32, body: &str| PageUpdate {
        title: "First".into(),
        body_storage: Some(body.into()),
        version,
        parent_id: None,
        status: None,
        message: Some("confed live test".into()),
    };
    let updated = c
        .update_page(&id, &update(2, "<p>Updated.</p>"))
        .await
        .expect("PUT page");
    assert_eq!(updated.summary.version, 2);
    let stale = c.update_page(&id, &update(2, "<p>Stale.</p>")).await;
    assert!(
        matches!(stale, Err(ApiError::Conflict(_))),
        "a stale update: {stale:?}"
    );
    let versions = c.get_page_versions(&id, 10).await.expect("GET versions");
    assert!(versions.len() >= 2, "{versions:?}");
    let old = c
        .get_page_at_version(&id, 1)
        .await
        .expect("GET v1 historical body");
    assert!(old.body_storage.contains("two"), "{}", old.body_storage);

    // Labels (v1 writes), restrictions and operations.
    c.add_label(&id, "live-test")
        .await
        .expect("POST rest/api/content/{id}/label");
    assert!(c
        .get_labels(&id)
        .await
        .expect("GET labels")
        .contains(&"live-test".to_string()));
    c.remove_label(&id, "live-test")
        .await
        .expect("DELETE label");
    c.page_restrictions(&id)
        .await
        .expect("GET restriction/byOperation");
    c.page_operations(&id).await.expect("GET operations");

    // Moves (v1).
    let second = c
        .create_page(&page(&space, "Second", Some(&home), "<p>Second.</p>"))
        .await
        .expect("POST page");
    assert!(
        matches!(c.probe_move(&id).await, Ok(Probe::Available)),
        "the move probe"
    );
    c.move_page_to(&second.summary.id, MovePosition::Before, &id)
        .await
        .expect("move before");
    c.move_page_to(&second.summary.id, MovePosition::Append, &id)
        .await
        .expect("move append");

    // Attachments: an upload, a new version of it (415 without a media type,
    // CM-15), a download, a delete.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("live.txt");
    std::fs::write(&file, b"first").unwrap();
    let attached = c
        .upload_attachment(&id, &file, None)
        .await
        .expect("POST child/attachment");
    assert_eq!(attached.media_type.as_deref(), Some("text/plain"));
    std::fs::write(&file, b"second version").unwrap();
    let again = c
        .upload_attachment(&id, &file, Some(&attached.id))
        .await
        .expect("POST child/attachment/{id}/data");
    assert!(again.version >= 2, "{again:?}");
    let listed = c.list_attachments(&id).await.expect("GET attachments");
    let current = listed
        .iter()
        .find(|a| a.id == attached.id)
        .expect("listed")
        .clone();
    let out = dir.path().join("down.txt");
    c.download_attachment(&current, &out)
        .await
        .expect("GET download");
    assert_eq!(std::fs::read(&out).unwrap(), b"second version");
    c.delete_attachment(&attached.id)
        .await
        .expect("DELETE api/v2/attachments/{id}");

    // Comments: a footer thread with a reply (CM-7, CM-8), an inline one on
    // text with a non-breaking space (CM-5), resolving both kinds (CM-12),
    // editing, and deleting a comment with its replies.
    c.update_page(&id, &update(3, "<p>Read the team&nbsp;handbook first.</p>"))
        .await
        .expect("PUT page");
    let footer = c
        .add_footer_comment(&id, "<p>Footer.</p>", None)
        .await
        .expect("POST footer");
    let reply = c
        .add_footer_comment(&id, "<p>Reply.</p>", Some(&footer.id))
        .await
        .expect("POST footer reply (parentCommentId only)");
    let anchor = InlineAnchor {
        text: "team\u{a0}handbook".into(),
        match_index: Some(0),
        match_count: Some(1),
        ..Default::default()
    };
    let inline = c
        .add_inline_comment(&id, &anchor, "<p>Inline.</p>")
        .await
        .expect("POST inline");
    let inline_reply = c
        .add_inline_reply(&id, &inline.id, "<p>Inline reply.</p>")
        .await
        .expect("POST reply");
    let comments = c
        .list_comments(&id)
        .await
        .expect("GET comments and their children");
    for wanted in [&footer.id, &reply.id, &inline.id, &inline_reply.id] {
        assert!(
            comments.iter().any(|c| &c.id == wanted),
            "{wanted} listed: {comments:?}"
        );
    }
    let listed_reply = comments.iter().find(|c| c.id == reply.id).unwrap();
    assert_eq!(listed_reply.parent_comment_id.as_ref(), Some(&footer.id));
    c.update_comment(&footer.id, CommentKind::Footer, "<p>Footer, edited.</p>")
        .await
        .expect("PUT footer comment");
    c.resolve_comment(&inline.id)
        .await
        .expect("resolve an inline comment");
    c.resolve_comment(&footer.id)
        .await
        .expect("resolve a footer comment");
    c.delete_comment(&footer.id, CommentKind::Footer)
        .await
        .expect("DELETE footer and replies");
    let after = c.list_comments(&id).await.expect("GET comments");
    assert!(
        !after.iter().any(|c| c.id == reply.id),
        "the reply went with its comment"
    );

    // Search (the index lags: answers are checked, hits are not).
    c.search_cql(&format!("space = \"{}\" and type = page", space.key), 10)
        .await
        .expect("GET rest/api/search");
    c.recent_comment_activity(&space, 30)
        .await
        .expect("comment activity");
    c.recent_attachment_activity(&space, 30)
        .await
        .expect("attachment activity");

    // Folders: a page in a folder names it (TREE-11).
    let numeric = space.numeric.clone().unwrap_or_default();
    let folder: Result<Value, _> = raw(&site)
        .post_json(
            "api/v2/folders",
            &json!({ "spaceId": numeric, "title": "Folder", "parentId": home.as_str() }),
        )
        .await;
    if let Ok(folder) = folder {
        let folder_id = folder["id"].as_str().unwrap_or_default().to_string();
        let filed: Value = raw(&site)
            .post_json(
                "api/v2/pages",
                &json!({ "spaceId": numeric, "status": "current", "title": "Filed",
                         "parentId": folder_id, "body": { "representation": "storage",
                         "value": "<p>Filed.</p>" } }),
            )
            .await
            .expect("POST a page into the folder");
        let listed = c.list_pages(&space).await.expect("GET pages");
        let filed_id = filed["id"].as_str().unwrap_or_default();
        let summary = listed
            .iter()
            .find(|p| p.id.as_str() == filed_id)
            .expect("listed");
        assert_eq!(summary.container_parent.as_deref(), Some("folder"));
        assert_eq!(summary.container_id.as_deref(), Some(folder_id.as_str()));
        let above = c
            .container_parent("folder", &folder_id)
            .await
            .expect("GET folder");
        assert_eq!(above, Some(("page".to_string(), home.0.clone())));
    } else {
        eprintln!("folders are not on for this site: the folder steps were skipped");
    }

    // Groups and roles.
    let mode = c.space_role_mode().await.expect("GET space-role-mode");
    if mode.assigns_roles() {
        c.space_roles(&space.key).await.expect("GET space-roles");
        c.space_role_assignments(&space.key)
            .await
            .expect("GET role-assignments");
    }
    if mode != RoleMode::Roles {
        c.space_permissions(&space.key)
            .await
            .expect("GET space permissions");
    }
    c.list_groups(Some(10)).await.expect("GET rest/api/group");
    c.user_groups(&account).await.expect("GET user/memberof");
    let group = format!("cft-live-{}", space.key.to_lowercase());
    c.create_group(&group).await.expect("POST group");
    c.add_group_member(&group, &account)
        .await
        .expect("add member");
    let mut members = Vec::new();
    for _ in 0..10 {
        members = c.group_members(&group, None).await.expect("GET members");
        if !members.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(members
        .iter()
        .any(|m| m.account_id.as_deref() == Some(account.as_str())));
    c.remove_group_member(&group, &account)
        .await
        .expect("remove member");
    c.delete_group(&group).await.expect("DELETE group");

    // Deleting a page.
    c.delete_page(&second.summary.id)
        .await
        .expect("DELETE api/v2/pages/{id}");
    drop(ts);
}

/// How Cloud's refusals map: a bad token is an authentication failure (L7),
/// a missing page is not found.
#[tokio::test]
#[ignore = "live: needs CONFED_LIVE_CLOUD_*; run with `make test-live-cloud`"]
async fn refusals_map_to_their_errors() {
    let Some(site) = site() else { return };
    let bad = CloudClient::new(&site.base_url, auth(&site, "not-a-token"), 1).unwrap();
    let refused = bad.whoami().await;
    assert!(
        matches!(refused, Err(ApiError::Auth(_))),
        "a bad token: {refused:?}"
    );
    let space = SpaceId {
        key: "CFTNONE".into(),
        numeric: Some("1".into()),
    };
    let listing = bad.list_pages(&space).await;
    assert!(
        matches!(listing, Err(ApiError::Auth(_))),
        "a bad token on v2: {listing:?}"
    );

    let c = client(&site);
    let missing = c
        .get_page(&PageId::new("1"), confed_api::BodyFormat::Storage)
        .await;
    assert!(
        matches!(missing, Err(ApiError::NotFound(_))),
        "a missing page: {missing:?}"
    );
}
