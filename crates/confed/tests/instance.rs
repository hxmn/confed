//! End-to-end tests for `confed instance`: the real binary against a small
//! stateful Data Center.
//!
//! A move changes what the server answers afterwards — which space a page is
//! in, which pages a space lists — so instead of fixed responses the mock
//! server runs one responder over an in-memory instance: two spaces, their
//! pages, and the REST v1 routes confed uses. Everything else is as in
//! `cli.rs`: a temp dir per test, no network, every `--json` envelope checked
//! against the published schemas.

mod env;
mod schema;

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const TOKEN: &str = "pat-token";
const PERSONAL: &str = "~ff8081817a1b2c3d4e5f6071";

// ------------------------------------------------------------ the fixture ---

#[derive(Clone)]
struct Page {
    title: String,
    space: String,
    parent: Option<String>,
    version: u32,
    body: String,
}

#[derive(Default)]
struct World {
    spaces: BTreeMap<String, (u64, String, Option<String>)>,
    pages: BTreeMap<String, Page>,
    /// Spaces whose content answers 401, as if the token had no access.
    locked_out: Vec<String>,
    /// Mutating requests, `METHOD path`.
    writes: Vec<String>,
    /// Pages whose updates fail with a server error.
    broken_updates: Vec<String>,
    /// The status every move answers with instead of moving.
    refuse_moves: Option<u16>,
    /// A Data Center without the REST move endpoint, as Atlassian documents it.
    no_rest_move: bool,
    /// …and without the web UI's move action either.
    no_web_move: bool,
    /// How the web forms' XSRF check treats a script.
    xsrf: Xsrf,
    /// Every request, reads included.
    requests: usize,
    /// Requests to a move route, probes included.
    move_requests: usize,
    /// Background move tasks: page, target, position, polls until done.
    tasks: BTreeMap<String, (String, String, String, u32)>,
    /// Spaces that are archived: only `status=archived` lists them.
    archived: Vec<String>,
    /// The token lacks the global "Create Space" permission.
    no_create_permission: bool,
    /// Spaces created through the REST API, private ones marked.
    created: Vec<(String, bool)>,
    /// People by username: their user key and display name.
    users: BTreeMap<String, (String, String)>,
    /// Groups, and the usernames in each.
    groups: BTreeMap<String, Vec<String>>,
    /// What each space grants: who (`group/NAME`, `user/KEY` or `anonymous`,
    /// as the permission routes name them), then the operation's target and key.
    grants: BTreeMap<String, Vec<(String, String, String)>>,
}

/// Confluence's check against forged form submissions.
#[derive(Clone, Copy, Default, PartialEq)]
enum Xsrf {
    /// `X-Atlassian-Token: no-check` passes it.
    #[default]
    NoCheckPasses,
    /// Only a session's `atl_token`, with that session's cookie, passes it.
    TokenOnly,
    /// Nothing a script sends passes it.
    RefusesAll,
}

const SESSION: &str = "JSESSIONID=9000000abc";
const ATL_TOKEN: &str = "9000000def";

fn xsrf_page() -> ResponseTemplate {
    ResponseTemplate::new(403).set_body_string(
        "<html><head><title>Session Expired - Confluence</title></head><body>\
         XSRF Security Token Missing: a required security token was not present</body></html>",
    )
}

#[derive(Clone)]
struct Confluence(Arc<Mutex<World>>);

impl Confluence {
    /// `DOCS` and `ENG`:
    ///
    /// ```text
    /// DOCS  Team Handbook (home)      ENG  Engineering Home (home)
    ///         Onboarding                     Runbooks → DOCS:Week One
    ///           Week One
    ///         Policies → Onboarding
    /// OPS   Operations (home)
    /// ```
    fn new() -> Self {
        let mut world = World::default();
        world.spaces.insert(
            "DOCS".into(),
            (500, "Documentation".into(), Some("1001".into())),
        );
        world.spaces.insert(
            "ENG".into(),
            (501, "Engineering".into(), Some("2001".into())),
        );
        world.spaces.insert(
            "OPS".into(),
            (502, "Operations".into(), Some("3001".into())),
        );
        // A personal space on a newer Data Center: keyed by its owner's user key.
        world.spaces.insert(
            PERSONAL.into(),
            (503, "Alice Ng".into(), Some("4001".into())),
        );
        let mut page = |id: &str, title: &str, space: &str, parent: Option<&str>, body: &str| {
            world.pages.insert(
                id.into(),
                Page {
                    title: title.into(),
                    space: space.into(),
                    parent: parent.map(str::to_string),
                    version: 1,
                    body: body.into(),
                },
            );
        };
        page(
            "1001",
            "Team Handbook",
            "DOCS",
            None,
            "<p>Welcome to the team.</p>",
        );
        page(
            "1002",
            "Onboarding",
            "DOCS",
            Some("1001"),
            r#"<p>Read <ac:link><ri:page ri:content-title="Team Handbook" /></ac:link> first.</p>"#,
        );
        page(
            "1003",
            "Week One",
            "DOCS",
            Some("1002"),
            "<p>План работ, день за днём.</p>",
        );
        page(
            "1004",
            "Policies",
            "DOCS",
            Some("1001"),
            r#"<p>New here? <ac:link><ri:page ri:content-title="Onboarding" /></ac:link>.</p>"#,
        );
        page(
            "2001",
            "Engineering Home",
            "ENG",
            None,
            "<p>Engineering.</p>",
        );
        page(
            "2002",
            "Runbooks",
            "ENG",
            Some("2001"),
            r#"<p>Start: <ac:link><ri:page ri:space-key="DOCS" ri:content-title="Week One" /></ac:link>.</p>"#,
        );
        page("3001", "Operations", "OPS", None, "<p>Ops.</p>");
        page("4001", "Alice Ng", PERSONAL, None, "<p>Notes.</p>");
        for (username, key, name) in [
            ("alice.ng", "ff80a1", "Alice Ng"),
            ("bob.lee", "ff80b2", "Bob Lee"),
            ("carol", "ff80c3", "Carol"),
        ] {
            world
                .users
                .insert(username.into(), (key.into(), name.into()));
        }
        let names = |users: &[&str]| users.iter().map(|u| u.to_string()).collect::<Vec<_>>();
        world.groups.insert(
            "confluence-users".into(),
            names(&["alice.ng", "bob.lee", "carol"]),
        );
        world
            .groups
            .insert("docs-team".into(), names(&["alice.ng", "bob.lee"]));
        world
            .groups
            .insert("docs-readers".into(), names(&["carol"]));
        let grant = |who: &str, op: &str| {
            let (target, key) = op.split_once(':').unwrap();
            (who.to_string(), target.to_string(), key.to_string())
        };
        world.grants.insert(
            "DOCS".into(),
            vec![
                grant("group/confluence-users", "space:read"),
                grant("group/docs-team", "space:read"),
                grant("group/docs-team", "page:create"),
                grant("group/docs-team", "comment:create"),
                grant("user/ff80a1", "space:administer"),
                grant("anonymous", "space:read"),
            ],
        );
        world.grants.insert(
            "ENG".into(),
            vec![grant("group/confluence-users", "space:read")],
        );
        world.grants.insert(
            "OPS".into(),
            vec![grant("group/confluence-users", "space:read")],
        );
        Self(Arc::new(Mutex::new(world)))
    }

    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }
}

fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

fn error(status: u16, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "statusCode": status, "message": message }))
}

fn listing(results: Vec<Value>) -> Value {
    json!({ "results": results, "start": 0, "limit": 500, "size": 0, "_links": {} })
}

impl World {
    fn ancestors(&self, id: &str) -> Vec<Value> {
        let mut chain = Vec::new();
        let mut at = self.pages.get(id).and_then(|p| p.parent.clone());
        while let Some(parent) = at {
            chain.push(json!({ "id": parent, "type": "page" }));
            at = self.pages.get(&parent).and_then(|p| p.parent.clone());
        }
        chain.reverse();
        chain
    }

    fn content(&self, id: &str, body: bool) -> Value {
        let page = &self.pages[id];
        let (numeric, name, _) = &self.spaces[&page.space];
        let mut out = json!({
            "id": id,
            "type": "page",
            "status": "current",
            "title": page.title,
            "space": { "id": numeric, "key": page.space, "name": name },
            "version": { "number": page.version, "when": "2026-08-01T00:00:00Z",
                         "by": { "displayName": "Alice Ng" } },
            "ancestors": self.ancestors(id),
            "metadata": { "labels": { "results": [] } },
            "history": { "createdDate": "2026-01-01T00:00:00Z" },
        });
        if body {
            out["body"] = json!({ "storage": { "value": page.body, "representation": "storage" } });
        }
        out
    }

    fn space(&self, key: &str) -> Value {
        let (numeric, name, home) = &self.spaces[key];
        let kind = if key.starts_with('~') {
            "personal"
        } else {
            "global"
        };
        let status = if self.archived.iter().any(|a| a == key) {
            "archived"
        } else {
            "current"
        };
        json!({
            "id": numeric, "key": key, "name": name, "type": kind, "status": status,
            "homepage": home.as_ref().map(|h| json!({ "id": h, "type": "page", "title": self.pages[h].title })),
        })
    }

    fn user(&self, username: &str) -> Value {
        let (key, name) = &self.users[username];
        json!({ "type": "known", "username": username, "userKey": key, "displayName": name })
    }

    fn subtree(&self, root: &str) -> Vec<String> {
        let mut out = vec![root.to_string()];
        let mut i = 0;
        while i < out.len() {
            let parent = out[i].clone();
            out.extend(
                self.pages
                    .iter()
                    .filter(|(_, p)| p.parent.as_deref() == Some(&parent))
                    .map(|(id, _)| id.clone()),
            );
            i += 1;
        }
        out
    }
}

impl Respond for Confluence {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let authed = req
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            // A personal access token, or a username with it (Basic).
            .is_some_and(|v| v == format!("Bearer {TOKEN}") || v.starts_with("Basic "));
        if !authed {
            return error(401, "not authenticated");
        }
        let path = req.url.path().to_string();
        let query: BTreeMap<String, String> = req.url.query_pairs().into_owned().collect();
        let method = req.method.as_str().to_string();
        let mut world = self.world();
        world.requests += 1;
        if path.contains("/move/") || path.ends_with("movepage.action") {
            world.move_requests += 1;
        }
        // A probe names a page or target that cannot exist: it cannot write.
        let form = if method == "POST" {
            parse_form(&req.body)
        } else {
            BTreeMap::new()
        };
        let sent: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let probe = path.ends_with("/move/append/0")
            || form.get("pageId").is_some_and(|p| p == "0")
            || (path.starts_with("/rest/api/space") && sent["key"] == "!");
        if method != "GET" && !probe {
            world.writes.push(format!("{method} {path}"));
        }
        let segments: Vec<&str> = path.trim_matches('/').split('/').collect();

        match (method.as_str(), segments.as_slice()) {
            ("GET", ["rest", "api", "user", "current"]) => ok(json!({
                "type": "known", "username": "tester", "userKey": "ff8081",
                "displayName": "Test User", "email": "tester@example.com",
            })),
            ("GET", ["rest", "api", "user"]) => {
                let by_key = query.get("key").and_then(|key| {
                    world.users.iter().find(|(_, (k, _))| k == key).map(|(name, _)| name.clone())
                });
                let by_name = query.get("username").filter(|u| world.users.contains_key(*u));
                match (by_key.as_ref().or(by_name), query.get("key").map(String::as_str)) {
                    (Some(username), _) => ok(world.user(username)),
                    (None, Some(key)) if PERSONAL.ends_with(key) => ok(json!({
                        "type": "known", "username": "alice", "userKey": key, "displayName": "Alice Ng",
                    })),
                    _ => error(404, "No user found"),
                }
            }
            ("GET", ["rest", "api", "group"]) => ok(listing(
                world.groups.keys().map(|g| json!({ "type": "group", "name": g })).collect(),
            )),
            ("GET", ["rest", "api", "group", group]) => match world.groups.contains_key(*group) {
                true => ok(json!({ "type": "group", "name": group })),
                false => error(404, &format!("No group with name : {group}")),
            },
            // As a server does: a group that does not exist has no members.
            ("GET", ["rest", "api", "group", group, "member"]) => ok(listing(
                world.groups.get(*group).into_iter().flatten().map(|u| world.user(u)).collect(),
            )),
            ("POST", ["rest", "api", "admin", "group"]) => {
                let name = sent["name"].as_str().unwrap_or_default().to_string();
                if world.groups.contains_key(&name) {
                    return error(409, &format!("Group {name} already exists"));
                }
                world.groups.insert(name.clone(), Vec::new());
                ok(json!({ "type": "group", "name": name }))
            }
            ("PUT" | "DELETE", ["rest", "api", "user", username, "group", group]) => {
                if !world.users.contains_key(*username) {
                    return error(404, &format!("No user found with username : {username}"));
                }
                let Some(members) = world.groups.get_mut(*group) else {
                    return error(404, &format!("No group with name : {group}"));
                };
                members.retain(|m| m != username);
                if method == "PUT" {
                    members.push(username.to_string());
                }
                ResponseTemplate::new(204)
            }
            ("GET", ["rest", "api", "space", key, "permissions"]) => {
                let Some(grants) = world.grants.get(*key) else {
                    return error(404, &format!("No space with key : {key}"));
                };
                // As a 9.1 server lists them: a user by userkey alone.
                let subject = |who: &str| match who.split_once('/') {
                    Some(("group", name)) => json!({ "type": "group", "name": name }),
                    Some((_, user_key)) => json!({ "type": "user", "userKey": user_key }),
                    None => Value::Null,
                };
                ok(json!(grants
                    .iter()
                    .map(|(who, target, op)| {
                        let mut entry =
                            json!({ "operation": { "targetType": target, "operationKey": op } });
                        if who != "anonymous" {
                            entry["subject"] = subject(who);
                        }
                        entry
                    })
                    .collect::<Vec<_>>()))
            }
            ("PUT", ["rest", "api", "space", key, "permissions", who @ .., change]) => {
                let who = who.join("/");
                let known = match who.split_once('/') {
                    Some(("group", name)) => world.groups.contains_key(name),
                    Some((_, user_key)) => world.users.values().any(|(k, _)| k == user_key),
                    None => who == "anonymous",
                };
                if !known {
                    return error(404, &format!("No subject {who}"));
                }
                let Some(grants) = world.grants.get_mut(*key) else {
                    return error(404, &format!("No space with key : {key}"));
                };
                for op in sent.as_array().into_iter().flatten() {
                    let entry = (
                        who.clone(),
                        op["targetType"].as_str().unwrap_or_default().to_string(),
                        op["operationKey"].as_str().unwrap_or_default().to_string(),
                    );
                    grants.retain(|g| *g != entry);
                    if *change == "grant" {
                        grants.push(entry);
                    }
                }
                ok(json!({}))
            }
            ("GET", ["rest", "api", "space"]) => {
                let archived = query.get("status").map(String::as_str) == Some("archived");
                let listed = |k: &String| world.archived.contains(k) == archived;
                let spaces = match query.get("spaceKey") {
                    Some(key) if world.spaces.contains_key(key) && listed(key) => {
                        vec![world.space(key)]
                    }
                    Some(_) => vec![],
                    None => world.spaces.keys().filter(|k| listed(k)).map(|k| world.space(k)).collect(),
                };
                ok(listing(spaces))
            }
            ("GET", ["rest", "api", "space", key]) => match world.spaces.contains_key(*key) {
                true => ok(world.space(key)),
                false => error(404, &format!("No space with key : {key}")),
            },
            // As a 9.5 server checks a new space: permission, then key, then name.
            ("POST", ["rest", "api", "space"] | ["rest", "api", "space", "_private"]) => {
                let refuse = |status: u16, authorized: bool, message: &str| {
                    ResponseTemplate::new(status).set_body_json(json!({
                        "statusCode": status,
                        "data": { "authorized": authorized, "valid": false, "allowedInReadOnlyMode": true,
                                  "errors": [{ "message": { "translation": message, "args": [] } }],
                                  "successful": false },
                        "message": "com.atlassian.confluence.api.service.exceptions.ServiceException",
                    }))
                };
                if world.no_create_permission {
                    return refuse(403, false, "No permission to create spaces");
                }
                let key = sent["key"].as_str().unwrap_or_default().to_string();
                if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return refuse(400, true, "Invalid space key");
                }
                if world.spaces.keys().any(|k| k.eq_ignore_ascii_case(&key)) {
                    return refuse(400, true, &format!("A space already exists with key {key}"));
                }
                let name = sent["name"].as_str().unwrap_or_default().to_string();
                if name.is_empty() {
                    return refuse(400, true, "Space name is required");
                }
                let numeric = 600 + world.created.len() as u64;
                let home = format!("{}", 9001 + world.created.len());
                world.spaces.insert(key.clone(), (numeric, name.clone(), Some(home.clone())));
                world.pages.insert(
                    home,
                    Page {
                        title: format!("{name} Home"),
                        space: key.clone(),
                        parent: None,
                        version: 1,
                        body: "<p>Welcome to your new space.</p>".into(),
                    },
                );
                world.created.push((key.clone(), segments.len() == 4));
                // What the site gives every new space.
                world.grants.insert(
                    key.clone(),
                    vec![("group/confluence-users".into(), "space".into(), "read".into())],
                );
                // The answer names the home page only as a link to it.
                ok(json!({ "id": numeric, "key": key, "name": name, "type": "global",
                           "status": "current", "_expandable": { "homepage": "/rest/api/content/x" } }))
            }
            ("GET", ["rest", "api", "content"]) => {
                let key = query.get("spaceKey").cloned().unwrap_or_default();
                if world.locked_out.contains(&key) {
                    return error(401, "no access to this space");
                }
                let ids: Vec<String> = world
                    .pages
                    .iter()
                    .filter(|(_, p)| p.space == key)
                    .map(|(id, _)| id.clone())
                    .collect();
                ok(listing(ids.iter().map(|id| world.content(id, false)).collect()))
            }
            ("GET", ["rest", "api", "content", id]) => match world.pages.get(*id) {
                Some(_) => ok(world.content(id, true)),
                None => error(404, &format!("No content found with id: {id}")),
            },
            ("GET", ["rest", "api", "content", _, "child", _]) => ok(listing(vec![])),
            ("GET", ["rest", "api", "content", _, "restriction", "byOperation"]) => ok(json!({})),
            ("GET", ["rest", "api", "search"]) => ok(listing(vec![])),
            ("PUT", ["rest", "api", "content", _, "move", _, _]) if world.no_rest_move => {
                error(404, &format!("null for uri: {path}"))
            }
            ("GET", ["pages", "viewpage.action"]) => ResponseTemplate::new(200)
                .insert_header("Set-Cookie", format!("{SESSION}; Path=/; HttpOnly").as_str())
                .set_body_string(format!(
                    r#"<html><head><meta name="ajs-atl-token" content="{ATL_TOKEN}"></head></html>"#
                )),
            ("POST", ["pages", "movepage.action"]) if !world.no_web_move => {
                let no_check = req
                    .headers
                    .get("x-atlassian-token")
                    .is_some_and(|v| v.to_str().unwrap_or_default() == "no-check");
                let token = form.get("atl_token").is_some_and(|t| t == ATL_TOKEN)
                    && req
                        .headers
                        .get("cookie")
                        .is_some_and(|c| c.to_str().unwrap_or_default().contains(SESSION));
                let passes = match world.xsrf {
                    Xsrf::NoCheckPasses => no_check || token,
                    Xsrf::TokenOnly => token,
                    Xsrf::RefusesAll => false,
                };
                if !passes {
                    return xsrf_page();
                }
                if form["pageId"] == "0" {
                    return ResponseTemplate::new(200).set_body_string("<html>Page not found</html>");
                }
                // As a 9.5 server does: the new parent by title, the move
                // started in the background, answered before it is done.
                let id = form["pageId"].clone();
                let (space, title) = (&form["spaceKey"], &form["targetTitle"]);
                let Some(target) = world
                    .pages
                    .iter()
                    .find(|(_, p)| &p.space == space && &p.title == title)
                    .map(|(id, _)| id.clone())
                else {
                    return ResponseTemplate::new(200).set_body_string("<html>No such page</html>");
                };
                let task = format!("9000000t{}", world.tasks.len() + 1);
                world.tasks.insert(task.clone(), (id.clone(), target, form["position"].clone(), 2));
                ok(json!({
                    "complete": false, "status": "Starting", "longTaskId": task,
                    "page": { "id": id, "space": { "key": world.pages[&id].space } },
                }))
            }
            ("GET", ["rest", "api", "longtask", task]) => {
                let Some((id, target, position, left)) = world.tasks.get(*task).cloned() else {
                    return error(404, "No long task found");
                };
                if left > 0 {
                    world.tasks.get_mut(*task).unwrap().3 = left - 1;
                    return ok(json!({ "percentageComplete": 50, "successful": true }));
                }
                if world.pages[&id].space != world.pages[&target].space
                    || world.pages[&id].parent.as_deref() != Some(target.as_str())
                {
                    let space = world.pages[&target].space.clone();
                    let parent = match position.as_str() {
                        "append" => Some(target),
                        _ => world.pages[&target].parent.clone(),
                    };
                    for moved in world.subtree(&id) {
                        world.pages.get_mut(&moved).unwrap().space = space.clone();
                    }
                    world.pages.get_mut(&id).unwrap().parent = parent;
                }
                ok(json!({ "percentageComplete": 100, "successful": true }))
            }
            ("PUT", ["rest", "api", "content", id, "move", position, target]) => {
                if let Some(status) = world.refuse_moves {
                    return error(status, "you may not move this page");
                }
                let (id, target) = (id.to_string(), target.to_string());
                if !world.pages.contains_key(&id) || !world.pages.contains_key(&target) {
                    return error(404, "No content found with id: 0");
                }
                let parent = match *position {
                    "append" => Some(target.clone()),
                    _ => world.pages[&target].parent.clone(),
                };
                let space = world.pages[&target].space.clone();
                for moved in world.subtree(&id) {
                    world.pages.get_mut(&moved).unwrap().space = space.clone();
                }
                world.pages.get_mut(&id).unwrap().parent = parent;
                ok(json!({ "pageId": id }))
            }
            ("PUT", ["rest", "api", "content", id])
                if world.broken_updates.iter().any(|b| b == id) =>
            {
                error(500, "the server fell over")
            }
            ("PUT", ["rest", "api", "content", id]) => {
                let sent: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
                let Some(page) = world.pages.get_mut(*id) else {
                    return error(404, "No content found");
                };
                let wanted = sent["version"]["number"].as_u64().unwrap_or(0) as u32;
                if wanted != page.version + 1 {
                    return error(409, "version conflict");
                }
                page.version = wanted;
                if let Some(title) = sent["title"].as_str() {
                    page.title = title.to_string();
                }
                if let Some(body) = sent["body"]["storage"]["value"].as_str() {
                    page.body = body.to_string();
                }
                if let Some(parent) = sent["ancestors"][0]["id"].as_str() {
                    page.parent = Some(parent.to_string());
                }
                let id = id.to_string();
                ok(world.content(&id, true))
            }
            ("GET" | "POST", ["pages", _]) => ResponseTemplate::new(404).set_body_string(format!(
                "<html>There is no Action mapped for namespace [/pages] and action name [{}]</html>",
                segments[1].trim_end_matches(".action")
            )),
            _ => error(404, &format!("null for uri: {path}")),
        }
    }
}

/// `a=1&b=x+y%26z` → {a: 1, b: "x y&z"}.
fn parse_form(body: &[u8]) -> BTreeMap<String, String> {
    let decode = |s: &str| {
        let bytes = s.replace('+', " ").into_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    };
    String::from_utf8_lossy(body)
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect()
}

async fn server() -> (MockServer, Confluence) {
    let server = MockServer::start().await;
    let confluence = Confluence::new();
    Mock::given(any())
        .respond_with(confluence.clone())
        .mount(&server)
        .await;
    (server, confluence)
}

// ------------------------------------------------------- running the tool ---

fn confed(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = env::confed_command();
    cmd.arg("-C").arg(dir);
    cmd.args(args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn run(dir: &Path, args: &[&str]) -> Output {
    confed(dir, args)
        .output()
        .expect("running the confed binary")
}

fn code(output: &Output) -> i32 {
    output.status.code().expect("confed exited via a signal")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn envelope(output: &Output, command: &str) -> Value {
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}):\n{text}\n--- stderr ---\n{}",
            stderr(output)
        )
    });
    schema::check("envelope", &value);
    assert_eq!(value["confed"]["command"], json!(command));
    assert_eq!(value["confed"]["exit_code"], json!(code(output)));
    if value["result"].is_object() {
        schema::check_result(command, &value["result"]);
    }
    value
}

/// Clone a space the ordinary way, into `dir/KEY`, with its own credential.
fn clone_alone(dir: &Path, server: &MockServer, key: &str) {
    let out = run(
        dir,
        &[
            "clone",
            key,
            "--json",
            "--base-url",
            &server.uri(),
            "--flavor",
            "dc",
            "--token",
            TOKEN,
            "--credential-store",
            "sqlite",
        ],
    );
    assert_eq!(code(&out), 0, "clone {key}: {}", stderr(&out));
}

/// An instance root with DOCS and ENG cloned into it, sharing one credential.
fn instance_root(server: &MockServer) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let out = run(
        root.path(),
        &[
            "instance",
            "init",
            "--json",
            "--base-url",
            &server.uri(),
            "--flavor",
            "dc",
            "--token",
            TOKEN,
            "--credential-store",
            "sqlite",
        ],
    );
    assert_eq!(code(&out), 0, "instance init: {}", stderr(&out));
    envelope(&out, "instance");
    let out = run(root.path(), &["instance", "clone", "DOCS", "ENG", "--json"]);
    assert_eq!(code(&out), 0, "instance clone: {}", stderr(&out));
    root
}

fn read(root: &Path, relative: &str) -> String {
    std::fs::read_to_string(root.join(relative))
        .unwrap_or_else(|e| panic!("reading {relative}: {e}"))
}

// ------------------------------------------------------------------ tests ---

/// Sharing one credential must not sign a workspace in as somebody else: when
/// the members hold different accounts, nothing is moved.
#[tokio::test]
async fn adopt_moves_no_credential_when_the_workspaces_hold_different_accounts() {
    let (server, _) = server().await;
    let root = tempfile::tempdir().unwrap();
    for (key, user) in [("DOCS", "alice.ng"), ("ENG", "bob.lee")] {
        let out = run(
            root.path(),
            &[
                "clone",
                key,
                "--json",
                "--base-url",
                &server.uri(),
                "--flavor",
                "dc",
                "--user",
                user,
                "--token",
                TOKEN,
                "--credential-store",
                "sqlite",
            ],
        );
        assert_eq!(code(&out), 0, "clone {key}: {}", stderr(&out));
    }
    let out = run(
        root.path(),
        &[
            "instance",
            "adopt",
            "--move-credentials",
            "--user",
            "alice.ng",
            "--credential-store",
            "sqlite",
            "--json",
        ],
    );
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert!(
        env["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("bob.lee"),
        "{env}"
    );
    assert!(
        root.path().join("ENG/.session.db").exists(),
        "bob's credential stays"
    );
    assert!(root.path().join("DOCS/.session.db").exists());
}

#[tokio::test]
async fn adopt_registers_existing_workspaces_and_shares_their_credential() {
    let (server, _) = server().await;
    let root = tempfile::tempdir().unwrap();
    clone_alone(root.path(), &server, "DOCS");
    clone_alone(root.path(), &server, "ENG");

    // A dry run says what it would do and does nothing.
    let out = run(root.path(), &["instance", "adopt", "--dry-run", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!root.path().join(".confed-instance.db").exists());

    // …and with --move-credentials, exactly what would happen to them.
    let out = run(
        root.path(),
        &[
            "instance",
            "adopt",
            "--dry-run",
            "--move-credentials",
            "--credential-store",
            "sqlite",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let credentials = envelope(&out, "instance")["result"]["credentials"].clone();
    assert_eq!(credentials["would_share"], true);
    assert_eq!(credentials["source"], "DOCS/.session.db (in the file)");
    assert_eq!(credentials["store"], "sqlite");
    assert_eq!(
        credentials["remove"],
        json!(["DOCS/.session.db", "ENG/.session.db"])
    );
    assert_eq!(credentials["keyring_entries_deleted"], json!([]));
    let out = run(
        root.path(),
        &["instance", "adopt", "--dry-run", "--move-credentials"],
    );
    let human = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        human.contains("check the credential from DOCS/.session.db"),
        "{human}"
    );
    assert!(
        human.contains("remove DOCS/.session.db, ENG/.session.db"),
        "{human}"
    );
    assert!(
        root.path().join("DOCS/.session.db").exists(),
        "a dry run removes nothing"
    );

    let out = run(
        root.path(),
        &[
            "instance",
            "adopt",
            "--move-credentials",
            "--credential-store",
            "sqlite",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let registered: Vec<&str> = env["result"]["registered"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["space_key"].as_str().unwrap())
        .collect();
    assert_eq!(registered, ["DOCS", "ENG"]);
    assert_eq!(
        env["result"]["credentials"]["moved_from"],
        json!(["DOCS", "ENG"])
    );

    // One credential, in the root; none left in the workspaces.
    assert!(root.path().join(".confed-instance-session.db").exists());
    for key in ["DOCS", "ENG"] {
        assert!(
            !root.path().join(key).join(".session.db").exists(),
            "{key} keeps no credential"
        );
        assert!(read(root.path(), &format!("{key}/CLAUDE.md")).contains("## Part of an instance"));
    }
    let gitignore = read(root.path(), ".gitignore");
    for pattern in [
        ".confed-instance.db",
        ".confed-instance-session.db",
        "*/.session.db",
    ] {
        assert!(gitignore.contains(pattern), "{pattern} in {gitignore}");
    }
    assert!(read(root.path(), "CLAUDE.md").contains("confed instance root"));

    // Every workspace still works on its own, through the root's credential.
    let out = run(&root.path().join("ENG"), &["status", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let out = run(&root.path().join("ENG"), &["fetch", "--json"]);
    assert_eq!(
        code(&out),
        0,
        "fetch uses the shared credential: {}",
        stderr(&out)
    );
}

#[tokio::test]
async fn adopt_refuses_workspaces_of_two_instances_and_names_them() {
    let (one, _) = server().await;
    let (two, _) = server().await;
    let root = tempfile::tempdir().unwrap();
    clone_alone(root.path(), &one, "DOCS");
    clone_alone(root.path(), &two, "ENG");

    let out = run(root.path(), &["instance", "adopt", "--json"]);
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let message = env["errors"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("DOCS: ") && message.contains("ENG: "),
        "{message}"
    );
    assert!(!root.path().join(".confed-instance.db").exists());
}

#[tokio::test]
async fn clone_takes_only_the_missing_spaces_and_a_second_run_does_nothing() {
    let (server, confluence) = server().await;
    let root = tempfile::tempdir().unwrap();
    let out = run(
        root.path(),
        &[
            "instance",
            "init",
            "--base-url",
            &server.uri(),
            "--flavor",
            "dc",
            "--token",
            TOKEN,
            "--credential-store",
            "sqlite",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));

    // A comma list excludes each key in it; one that names no space is said.
    let out = run(
        root.path(),
        &[
            "instance",
            "clone",
            "--all",
            "--exclude",
            "OPS,NOPE",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert!(
        env["warnings"].to_string().contains("--exclude NOPE"),
        "{env}"
    );
    let statuses: Vec<(String, String)> = env["result"]["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["space_key"].as_str().unwrap().into(),
                s["status"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        statuses,
        [
            ("DOCS".into(), "cloned".into()),
            ("ENG".into(), "cloned".into())
        ]
    );
    assert!(root
        .path()
        .join("DOCS/Team Handbook/Onboarding/Week One.md")
        .exists());
    assert!(!root.path().join("OPS").exists());
    assert!(
        !root.path().join("DOCS/.session.db").exists(),
        "the root's credential is used"
    );

    let writes = confluence.world().writes.len();
    let out = run(
        root.path(),
        &["instance", "clone", "--all", "--exclude", "OPS", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert!(env["result"]["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["status"] == "skipped"));
    assert_eq!(confluence.world().writes.len(), writes);
}

#[tokio::test]
async fn status_reports_every_space_and_one_failing_space_is_exit_8() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);

    let out = run(root.path(), &["instance", "status", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["result"]["action"], "status");
    let spaces = env["result"]["spaces"].as_array().unwrap();
    assert_eq!(spaces.len(), 2);
    for (space, key) in spaces.iter().zip(["DOCS", "ENG"]) {
        assert_eq!(space["space_key"], key);
        assert_eq!(space["dir"], key);
        assert_eq!(space["ok"], true);
        assert_eq!(space["exit_code"], 0);
        // The single-space result, as it is.
        assert!(space["result"]["pages"].is_array(), "{space}");
    }

    // ENG's content now refuses this token; DOCS is unaffected.
    confluence.world().locked_out.push("ENG".into());
    let out = run(root.path(), &["instance", "status", "--fetch", "--json"]);
    assert_eq!(code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let spaces = env["result"]["spaces"].as_array().unwrap();
    assert_eq!(spaces[0]["ok"], true);
    assert!(
        spaces[0]["result"].is_object(),
        "the space that worked is intact"
    );
    assert_eq!(spaces[1]["ok"], false);
    assert_eq!(spaces[1]["exit_code"], 3);
    assert!(env["errors"][0]["message"]
        .as_str()
        .unwrap()
        .starts_with("ENG: "));

    // --space narrows it.
    let out = run(
        root.path(),
        &["instance", "status", "--space", "DOCS", "--fetch", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
}

#[tokio::test]
async fn instance_push_reports_a_space_whose_plan_was_refused() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let docs = root.path().join("DOCS/Team Handbook.md");
    let text = std::fs::read_to_string(&docs).unwrap();
    std::fs::write(&docs, format!("{text}\nAn ordinary edit.\n")).unwrap();
    let eng = root.path().join("ENG/Engineering Home/Runbooks.md");
    let text = std::fs::read_to_string(&eng).unwrap();
    std::fs::write(&eng, format!("{text}\nA local edit.\n")).unwrap();
    {
        let mut world = confluence.world();
        let page = world.pages.get_mut("2002").unwrap();
        page.version += 1;
        page.body.push_str("<p>Edited on the server.</p>");
    }
    assert_eq!(code(&run(root.path(), &["instance", "fetch", "--json"])), 0);

    let out = run(
        root.path(),
        &["instance", "push", "-m", "x", "--yes", "--json"],
    );
    assert_ne!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let keys: Vec<&str> = env["result"]["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["space_key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["DOCS", "ENG"], "{env}");
    assert!(!env["errors"].as_array().unwrap().is_empty(), "{env}");
}

#[tokio::test]
async fn a_dry_run_move_of_an_unpushed_file_moves_nothing() {
    let (server, _) = server().await;
    let root = instance_root(&server);
    let draft = root.path().join("DOCS/Team Handbook/Draft.md");
    std::fs::write(&draft, "---\ntitle: Draft\n---\n\nNot pushed yet.\n").unwrap();
    let src = "DOCS:Team Handbook/Draft.md";

    let out = run(
        root.path(),
        &["instance", "mv", src, "ENG:", "--dry-run", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["result"]["dry_run"], json!(true), "{env}");
    assert!(draft.exists(), "a dry run moves nothing");
    assert!(!root.path().join("ENG/Draft.md").exists());

    // A real run asks; unattended, only --yes answers.
    let out = run(root.path(), &["instance", "mv", src, "ENG:", "--json"]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(draft.exists());
    let out = run(
        root.path(),
        &["instance", "mv", src, "ENG:", "--yes", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!draft.exists() && root.path().join("ENG/Draft.md").exists());
}

/// `instance remove --delete-files` refuses while the workspace holds work no
/// page state shows: an attachment never pushed.
#[tokio::test]
async fn removing_with_files_keeps_a_workspace_with_unpushed_attachments() {
    let (server, _) = server().await;
    let root = instance_root(&server);
    let sidecar = root.path().join("DOCS/.Team Handbook");
    std::fs::create_dir_all(&sidecar).unwrap();
    std::fs::write(sidecar.join("new.png"), b"png").unwrap();

    let out = run(
        root.path(),
        &["instance", "remove", "DOCS", "--delete-files", "--json"],
    );
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert!(
        env["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("unpushed"),
        "{env}"
    );
    assert!(sidecar.join("new.png").exists());
    assert!(root.path().join("DOCS/Team Handbook.md").exists());
}

#[tokio::test]
async fn a_move_into_a_workspace_that_will_not_open_says_why() {
    let (server, _) = server().await;
    let root = instance_root(&server);
    std::fs::remove_file(root.path().join("ENG/.state.db")).unwrap();

    for args in [
        &["instance", "mv", "1002", "ENG:", "--dry-run", "--json"][..],
        &[
            "instance",
            "mv",
            "--children-of",
            "DOCS:Team Handbook.md",
            "ENG:",
            "--dry-run",
            "--json",
        ],
    ] {
        let out = run(root.path(), args);
        assert_eq!(
            code(&out),
            7,
            "{args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            stderr(&out)
        );
        let env = envelope(&out, "instance");
        let message = env["errors"][0]["message"].as_str().unwrap_or_default();
        assert!(message.contains("ENG"), "{env}");
    }
}

#[tokio::test]
async fn a_dry_run_move_with_push_first_is_refused_before_any_write() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let file = root.path().join("DOCS/Team Handbook/Onboarding.md");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}\nAn unpushed line.\n")).unwrap();

    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "1002",
            "ENG:",
            "--push-first",
            "-m",
            "tidy",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );
}

/// A space already registered is not quietly pointed at another directory:
/// `instance add` refuses (exit 7), and `--force` does it.
#[tokio::test]
async fn adding_a_registered_space_elsewhere_needs_force() {
    let (server, _) = server().await;
    let root = instance_root(&server);
    let other = root.path().join("copies");
    std::fs::create_dir_all(&other).unwrap();
    clone_alone(&other, &server, "DOCS");

    let out = run(
        root.path(),
        &["instance", "add", "DOCS", "copies/DOCS", "--json"],
    );
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert!(env.to_string().contains("already registered"), "{env}");

    let out = run(
        root.path(),
        &[
            "instance",
            "add",
            "DOCS",
            "copies/DOCS",
            "--force",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "instance")["result"]["dir"],
        json!("copies/DOCS")
    );
}

/// `--push-first` pushes the page and whatever is under it — a page with
/// nothing under it included: there is no folder of children to push then.
#[tokio::test]
async fn push_first_moves_a_page_without_children() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let file = root.path().join("DOCS/Team Handbook/Policies.md");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}\nAn unpushed line.\n")).unwrap();

    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "1004",
            "ENG:",
            "--push-first",
            "-m",
            "tidy",
            "-y",
            "--json",
        ],
    );
    assert_eq!(
        code(&out),
        0,
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        stderr(&out)
    );
    let world = confluence.world();
    assert!(
        world.pages["1004"].body.contains("An unpushed line."),
        "pushed first"
    );
    assert_eq!(world.pages["1004"].space, "ENG");
}

#[tokio::test]
async fn a_page_tree_moves_to_another_space_and_both_end_clean() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);

    let src = "DOCS:Team Handbook/Onboarding.md";
    let dst = "ENG:Engineering Home/Runbooks.md";
    let out = run(
        root.path(),
        &["instance", "mv", src, dst, "--dry-run", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let plan = &env["result"];
    let pages: Vec<&str> = plan["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["page_id"].as_str().unwrap())
        .collect();
    assert_eq!(pages, ["1002", "1003"], "the whole subtree");
    let linkers: Vec<&str> = plan["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["page_id"].as_str().unwrap())
        .collect();
    assert!(
        linkers.contains(&"1004") && linkers.contains(&"2002") && linkers.contains(&"1002"),
        "{linkers:?}"
    );
    assert!(
        confluence.world().writes.is_empty(),
        "a dry run writes nothing"
    );

    // Without --yes, a run that cannot ask refuses.
    let out = run(root.path(), &["instance", "mv", src, dst, "--json"]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));

    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            src,
            dst,
            "-m",
            "Engineering owns onboarding",
            "-y",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let result = &env["result"];
    assert!(result["journal_id"].as_str().unwrap().starts_with("mv-"));
    let moved: Vec<&str> = result["moved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["page_id"].as_str().unwrap())
        .collect();
    assert_eq!(moved, ["1002", "1003"], "same ids");
    assert_eq!(
        result["moved"][0]["to"]["path"],
        "Engineering Home/Runbooks/Onboarding.md"
    );

    {
        let world = confluence.world();
        assert_eq!(world.pages["1002"].space, "ENG");
        assert_eq!(world.pages["1003"].space, "ENG");
        assert!(world.pages["1004"]
            .body
            .contains(r#"ri:space-key="ENG" ri:content-title="Onboarding""#));
        assert!(world.pages["2002"]
            .body
            .contains(r#"ri:space-key="ENG" ri:content-title="Week One""#));
    }

    let moved_file = read(root.path(), "ENG/Engineering Home/Runbooks/Onboarding.md");
    assert!(moved_file.contains("space_key: ENG"), "{moved_file}");
    assert!(root
        .path()
        .join("ENG/Engineering Home/Runbooks/Onboarding/Week One.md")
        .exists());
    assert!(!root
        .path()
        .join("DOCS/Team Handbook/Onboarding.md")
        .exists());
    assert!(!root.path().join("DOCS/Team Handbook/Onboarding").exists());

    for key in ["DOCS", "ENG"] {
        let out = run(&root.path().join(key), &["status", "--json"]);
        assert_eq!(code(&out), 0, "{key}: {}", stderr(&out));
        let pages = envelope(&out, "status")["result"]["pages"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            pages.iter().all(|p| p["state"] == "unchanged"),
            "{key}: {pages:?}"
        );
    }
    let out = run(root.path(), &["instance", "doctor", "--json"]);
    let env = envelope(&out, "instance");
    let checks = env["result"]["instance"]["checks"].as_array().unwrap();
    for name in ["pages tracked once", "journal", "page spaces"] {
        let check = checks.iter().find(|c| c["name"] == name).unwrap();
        assert_eq!(check["status"], "pass", "{check}");
    }
}

#[tokio::test]
async fn moves_that_cannot_be_made_are_refused_before_any_write() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);

    // The home page.
    let out = run(
        root.path(),
        &["instance", "mv", "1001", "ENG:", "--dry-run", "--json"],
    );
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    assert!(envelope(&out, "instance")["errors"][0]["message"]
        .as_str()
        .unwrap()
        .contains("home page"));

    // A dirty page in the subtree and a title the destination has, together.
    let week = root
        .path()
        .join("DOCS/Team Handbook/Onboarding/Week One.md");
    let mut text = std::fs::read_to_string(&week).unwrap();
    text.push_str("\nUnpushed.\n");
    std::fs::write(&week, text).unwrap();
    {
        let mut world = confluence.world();
        world.pages.insert(
            "2005".into(),
            Page {
                title: "Onboarding".into(),
                space: "ENG".into(),
                parent: Some("2001".into()),
                version: 1,
                body: "<p/>".into(),
            },
        );
    }
    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "DOCS:Team Handbook/Onboarding.md",
            "ENG:",
            "--json",
        ],
    );
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let message = envelope(&out, "instance")["errors"][0]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        message.contains("Week One.md: has local changes"),
        "{message}"
    );
    assert!(message.contains(r#"title "Onboarding""#), "{message}");

    // A lock held by a live process: this one, through the operating system.
    let held = std::fs::File::create(root.path().join("ENG/.confed.lock")).unwrap();
    held.lock().unwrap();
    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "DOCS:Team Handbook/Policies.md",
            "ENG:",
            "-y",
            "--json",
        ],
    );
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    drop(held);

    // Bad arguments are exit 2.
    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "DOCS:Team Handbook/Policies.md",
            "DOCS:",
            "--json",
        ],
    );
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    let out = run(
        root.path(),
        &["instance", "mv", "NOPE:x.md", "ENG:", "--json"],
    );
    assert_eq!(code(&out), 2, "{}", stderr(&out));

    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );
}

#[tokio::test]
async fn single_space_commands_point_at_instance_mv_for_another_space() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let docs = root.path().join("DOCS");

    // `confed mv` into another workspace: exit 2, with the command to use.
    let out = run(
        &docs,
        &[
            "mv",
            "Team Handbook/Policies.md",
            "../ENG/Engineering Home/Policies.md",
        ],
    );
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("confed instance mv \"DOCS:Team Handbook/Policies.md\" \"ENG:Engineering Home/Policies.md\""), "{err}");
    assert!(docs.join("Team Handbook/Policies.md").exists());

    // A parent_id in another space: push refuses the page, exit 7.
    let path = docs.join("Team Handbook/Policies.md");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("parent_id: '1001'", "parent_id: '2001'");
    std::fs::write(&path, text).unwrap();
    let out = run(&docs, &["push", "-m", "move it", "--json"]);
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "push");
    let message = env["errors"][0]["message"].as_str().unwrap();
    assert!(
        message.contains(r#"confed instance mv "DOCS:Team Handbook/Policies.md" 2001"#),
        "the hint is a command that works as it is: {message}"
    );
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );
}

#[tokio::test]
async fn an_interrupted_move_is_reported_and_resumed_to_the_same_end() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    // The move itself succeeds; rewriting one page's links afterwards does not.
    confluence.world().broken_updates.push("1004".into());

    let src = "DOCS:Team Handbook/Onboarding.md";
    let out = run(
        root.path(),
        &["instance", "mv", src, "ENG:", "-y", "-m", "move", "--json"],
    );
    // Stopped part-way: a local state to finish, said with the way to finish it.
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let hint = env["errors"][0]["hint"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(hint.contains("confed instance resume mv-"), "{env}");
    assert_eq!(
        confluence.world().pages["1002"].space,
        "ENG",
        "the server moved"
    );

    // Every command keeps working, and doctor says what is unfinished.
    let out = run(&root.path().join("DOCS"), &["status", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    // …and at the root, instance status says what is unfinished too.
    let out = run(root.path(), &["instance", "status", "--json"]);
    let env = envelope(&out, "instance");
    assert!(
        env["warnings"].to_string().contains("unfinished move"),
        "{env}"
    );
    let out = run(root.path(), &["instance", "doctor", "--json"]);
    let env = envelope(&out, "instance");
    let journal = env["result"]["instance"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "journal")
        .unwrap()
        .clone();
    assert_eq!(journal["status"], "fail");
    assert!(
        journal["detail"]
            .as_str()
            .unwrap()
            .contains("after `local_src_removed`"),
        "{journal}"
    );

    // Abort is too late now.
    let out = run(root.path(), &["instance", "abort", "--json"]);
    assert_eq!(code(&out), 7, "{}", stderr(&out));

    confluence.world().broken_updates.clear();
    let out = run(root.path(), &["instance", "resume", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["result"]["resumed_from"], "local_src_removed");
    assert!(confluence.world().pages["1004"]
        .body
        .contains(r#"ri:space-key="ENG""#));

    let out = run(root.path(), &["instance", "doctor", "--json"]);
    let env = envelope(&out, "instance");
    for check in env["result"]["instance"]["checks"].as_array().unwrap() {
        if ["journal", "pages tracked once", "page spaces"]
            .contains(&check["name"].as_str().unwrap())
        {
            assert_eq!(check["status"], "pass", "{check}");
        }
    }
    for key in ["DOCS", "ENG"] {
        let out = run(&root.path().join(key), &["status", "--json"]);
        let pages = envelope(&out, "status")["result"]["pages"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            pages.iter().all(|p| p["state"] == "unchanged"),
            "{key}: {pages:?}"
        );
    }
    let out = run(root.path(), &["instance", "resume", "--json"]);
    assert_eq!(code(&out), 0, "nothing left to resume: {}", stderr(&out));
}

#[tokio::test]
async fn a_refused_move_changes_nothing_and_can_be_aborted() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    confluence.world().refuse_moves = Some(403);

    let src = "DOCS:Team Handbook/Onboarding.md";
    let out = run(
        root.path(),
        &["instance", "mv", src, "ENG:", "-y", "--json"],
    );
    // A permission, not the credential: 7, as every `no_permission`.
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["errors"][0]["kind"], json!("no_permission"), "{env}");
    let message = env["errors"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("HTTP 403") && message.contains("permission"),
        "{message}"
    );
    assert_eq!(confluence.world().pages["1002"].space, "DOCS");
    assert!(root
        .path()
        .join("DOCS/Team Handbook/Onboarding.md")
        .exists());

    // A single-space command in either workspace says the move is unfinished.
    for key in ["DOCS", "ENG"] {
        let out = run(&root.path().join(key), &["status", "--json"]);
        let warnings = envelope(&out, "status")["warnings"].to_string();
        assert!(
            warnings.contains("unfinished move") && warnings.contains("instance resume"),
            "{key}: {warnings}"
        );
    }

    // The journal lists it; a newer confed's plan is refused; it can be
    // discarded, with --yes as it is unfinished.
    let out = run(root.path(), &["instance", "journal", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let entries = envelope(&out, "instance")["result"]["entries"].clone();
    assert_eq!(entries.as_array().unwrap().len(), 1, "{entries}");
    assert_eq!(entries[0]["finished"], json!(false));
    assert_eq!(entries[0]["source"], json!("DOCS"));
    let id = entries[0]["id"].as_str().unwrap().to_string();

    let out = run(root.path(), &["instance", "abort", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let out = run(
        root.path(),
        &["instance", "journal", "--discard", &id, "--json"],
    );
    assert_eq!(
        code(&out),
        0,
        "a finished entry goes without --yes: {}",
        stderr(&out)
    );
    let out = run(root.path(), &["instance", "journal", "--json"]);
    assert_eq!(envelope(&out, "instance")["result"]["entries"], json!([]));
    let out = run(root.path(), &["instance", "doctor", "--offline", "--json"]);
    let env = envelope(&out, "instance");
    let journal = env["result"]["instance"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "journal")
        .unwrap()
        .clone();
    assert_eq!(journal["status"], "pass");
    let out = run(&root.path().join("DOCS"), &["status", "--json"]);
    assert!(!envelope(&out, "status")["warnings"]
        .to_string()
        .contains("unfinished move"));
}

#[tokio::test]
async fn on_data_center_without_the_rest_move_the_web_action_moves_the_tree() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    confluence.world().no_rest_move = true;

    let src = "DOCS:Team Handbook/Onboarding.md";
    let dst = "ENG:Engineering Home/Runbooks.md";
    let out = run(
        root.path(),
        &["instance", "mv", src, dst, "--dry-run", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let warned = env["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("pages/movepage.action"));
    assert!(warned, "the dry run says which way it will move: {env}");
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    let out = run(
        root.path(),
        &["instance", "mv", src, dst, "-y", "-m", "move", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    {
        let world = confluence.world();
        assert_eq!(world.pages["1002"].space, "ENG");
        assert_eq!(world.pages["1003"].space, "ENG");
        assert_eq!(world.pages["1002"].parent.as_deref(), Some("2002"));
        assert!(world
            .writes
            .iter()
            .any(|w| w == "POST /pages/movepage.action"));
    }
    for key in ["DOCS", "ENG"] {
        let out = run(&root.path().join(key), &["status", "--json"]);
        let pages = envelope(&out, "status")["result"]["pages"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            pages.iter().all(|p| p["state"] == "unchanged"),
            "{key}: {pages:?}"
        );
    }
}

#[tokio::test]
async fn a_dry_run_on_a_server_that_cannot_move_is_exit_9() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    {
        let mut world = confluence.world();
        world.no_rest_move = true;
        world.no_web_move = true;
    }
    let src = "DOCS:Team Handbook/Onboarding.md";
    let out = run(
        root.path(),
        &["instance", "mv", src, "ENG:", "--dry-run", "--json"],
    );
    assert_eq!(code(&out), 9, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let message = env["errors"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("cannot move pages between spaces"),
        "{message}"
    );
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    // whoami says the same when asked, without moving anything.
    let out = run(
        &root.path().join("DOCS"),
        &["whoami", "--probe-move", "--json"],
    );
    let env = envelope(&out, "whoami");
    assert_eq!(
        env["result"]["capabilities"]["move_between_spaces"],
        "unavailable"
    );
}

/// `confed clone ~id` does not make a folder named `~id`, which a shell reads
/// as a home directory: it is `@id`, as `instance` falls back to.
#[tokio::test]
async fn a_personal_space_cloned_alone_is_not_a_tilde_folder() {
    let (server, _) = server().await;
    let dir = tempfile::tempdir().unwrap();
    clone_alone(dir.path(), &server, PERSONAL);
    let at = format!("@{}", PERSONAL.trim_start_matches('~'));
    assert!(dir.path().join(&at).join(".state.db").exists(), "{at}");
    assert!(!dir.path().join(PERSONAL).exists());
}

#[tokio::test]
async fn a_personal_space_is_cloned_under_its_owners_name_and_tables_line_up() {
    let (server, _) = server().await;
    let root = instance_root(&server);

    let out = run(root.path(), &["instance", "clone", PERSONAL, "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["result"]["spaces"][0]["dir"], "@alice");
    assert!(root.path().join("@alice/Alice Ng.md").exists());

    let out = run(root.path(), &["instance", "spaces", "--remote"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let table = String::from_utf8_lossy(&out.stdout).into_owned();
    let lines: Vec<&str> = table.lines().filter(|l| !l.trim().is_empty()).collect();
    // Every row's second column starts where the heading's does.
    let name_at = lines[0].find("NAME").unwrap();
    for line in &lines[1..] {
        let key_end = line.find(' ').unwrap();
        assert!(key_end <= name_at, "{table}");
        assert_ne!(&line[name_at..name_at + 1], " ", "misaligned row:\n{table}");
        assert_eq!(&line[name_at - 1..name_at], " ", "misaligned row:\n{table}");
    }
    assert!(table.contains("@alice"), "{table}");
}

#[tokio::test]
async fn a_web_action_that_wants_a_session_token_gets_one() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    {
        let mut world = confluence.world();
        world.no_rest_move = true;
        world.xsrf = Xsrf::TokenOnly;
    }
    let src = "DOCS:Team Handbook/Onboarding.md";
    let out = run(
        root.path(),
        &["instance", "mv", src, "ENG:", "--dry-run", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let out = run(
        root.path(),
        &["instance", "mv", src, "ENG:", "-y", "-m", "move", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(confluence.world().pages["1002"].space, "ENG");
}

#[tokio::test]
async fn a_server_whose_web_action_refuses_scripts_still_shows_the_whole_plan() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    {
        let mut world = confluence.world();
        world.no_rest_move = true;
        world.xsrf = Xsrf::RefusesAll;
    }
    let src = "DOCS:Team Handbook/Onboarding.md";
    let out = run(
        root.path(),
        &["instance", "mv", src, "ENG:", "--dry-run", "--json"],
    );
    assert_eq!(code(&out), 9, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let result = &env["result"];
    assert_eq!(
        result["pages"].as_array().unwrap().len(),
        2,
        "the plan is there: {env}"
    );
    assert!(!result["links"].as_array().unwrap().is_empty());
    assert!(
        result["blocked"].as_str().unwrap().contains("XSRF"),
        "{env}"
    );
    let error = &env["errors"][0];
    assert_eq!(error["code"], "UNSUPPORTED");
    assert!(error["hint"]
        .as_str()
        .unwrap()
        .contains("confed instance pull"));

    // Without --dry-run and without -y: still the server's answer, and the plan.
    let out = run(root.path(), &["instance", "mv", src, "ENG:", "--json"]);
    assert_eq!(code(&out), 9, "{}", stderr(&out));

    // Other problems are not hidden behind it: they come first, with it.
    let out = run(
        root.path(),
        &["instance", "mv", "1001", "ENG:", "--dry-run", "--json"],
    );
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let message = envelope(&out, "instance")["errors"][0]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        message.contains("home page") && message.contains("XSRF"),
        "{message}"
    );
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    let out = run(
        &root.path().join("DOCS"),
        &["doctor", "--probe-move", "--json"],
    );
    let env = envelope(&out, "doctor");
    let check = env["result"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "move between spaces")
        .unwrap()
        .clone();
    assert!(check["detail"].as_str().unwrap().contains("403"), "{check}");
}

#[tokio::test]
async fn nothing_probes_a_page_unless_asked_and_offline_asks_the_server_nothing() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let docs = root.path().join("DOCS");

    let before = confluence.world().requests;
    let moves_before = confluence.world().move_requests;
    for args in [&["whoami", "--json"][..], &["doctor", "--json"][..]] {
        let out = run(&docs, args);
        assert!(code(&out) == 0 || code(&out) == 1, "{}", stderr(&out));
    }
    let out = run(root.path(), &["instance", "doctor", "--json"]);
    let env = envelope(&out, "instance");
    let checks = env["result"]["instance"]["checks"].as_array().unwrap();
    assert!(!checks.iter().any(|c| c["name"] == "move between spaces"));
    assert!(confluence.world().requests > before);
    assert_eq!(
        confluence.world().move_requests,
        moves_before,
        "no move request, not even a probe"
    );
    let out = run(&docs, &["whoami", "--json"]);
    assert!(envelope(&out, "whoami")["result"]["capabilities"]
        .get("move_between_spaces")
        .is_none());

    let before = confluence.world().requests;
    let out = run(root.path(), &["instance", "doctor", "--offline", "--json"]);
    assert!(code(&out) == 0 || code(&out) == 1, "{}", stderr(&out));
    assert_eq!(
        confluence.world().requests,
        before,
        "--offline sends nothing, in any space"
    );
}

/// As for `confed mv`, `--before`/`--after` alone say where to: the page
/// takes its place beside that sibling, in the sibling's space.
#[tokio::test]
async fn a_move_beside_a_sibling_needs_no_destination() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "DOCS:Team Handbook/Policies.md",
            "--before",
            "ENG:Engineering Home/Runbooks.md",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["result"]["dest"], "ENG", "{env}");
    assert_eq!(env["result"]["position"], "before", "{env}");
    assert!(confluence.world().writes.is_empty());
}

#[tokio::test]
async fn reordering_happens_on_the_server_or_not_at_all() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let docs = root.path().join("DOCS");
    let args = [
        "mv",
        "Team Handbook/Policies.md",
        "--before",
        "Team Handbook/Onboarding.md",
    ];

    let out = run(&docs, &args);
    assert_eq!(
        code(&out),
        2,
        "without --push there is nothing that could carry it"
    );

    let mut with_push = args.to_vec();
    with_push.extend(["--push", "--json"]);
    let out = run(&docs, &with_push);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(envelope(&out, "mv")["result"]["reordered"], true);
    assert!(confluence
        .world()
        .writes
        .iter()
        .any(|w| w == "PUT /rest/api/content/1004/move/before/1002"));

    // Data Center without the REST route: the web action, as for a move.
    confluence.world().no_rest_move = true;
    let out = run(&docs, &with_push);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(confluence
        .world()
        .writes
        .iter()
        .any(|w| w == "POST /pages/movepage.action"));
}

#[tokio::test]
async fn a_space_cloned_into_a_root_without_a_shared_credential_gets_its_own() {
    let (server, _) = server().await;
    let root = tempfile::tempdir().unwrap();
    clone_alone(root.path(), &server, "DOCS");
    let out = run(root.path(), &["instance", "adopt", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!root.path().join(".confed-instance-session.db").exists());

    let out = run(root.path(), &["instance", "clone", "OPS", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(root.path().join("OPS/.session.db").exists());
    let out = run(&root.path().join("OPS"), &["fetch", "--json"]);
    assert_eq!(
        code(&out),
        0,
        "the new space works on its own: {}",
        stderr(&out)
    );
}

#[tokio::test]
async fn doctor_says_unreachable_the_way_other_commands_do() {
    let (server, _) = server().await;
    let root = instance_root(&server);
    // Nothing listens on the discard port. Another server than the session's
    // is only used with a token of its own.
    let elsewhere = ["--base-url", "http://127.0.0.1:9", "--token", "t", "--json"];
    let out = run(
        &root.path().join("DOCS"),
        &[&["doctor"][..], &elsewhere].concat(),
    );
    assert_eq!(code(&out), 5, "{}", stderr(&out));
    let out = run(
        &root.path().join("DOCS"),
        &[&["status", "--fetch"][..], &elsewhere].concat(),
    );
    assert_eq!(code(&out), 5, "{}", stderr(&out));
}

// ------------------------------------------- several pages, URLs, locating ---

/// A page added on the server after the clone: no workspace has it.
fn add_page(confluence: &Confluence, id: &str, title: &str, space: &str, parent: &str) {
    confluence.world().pages.insert(
        id.into(),
        Page {
            title: title.into(),
            space: space.into(),
            parent: Some(parent.into()),
            version: 1,
            body: "<p/>".into(),
        },
    );
}

#[tokio::test]
async fn every_page_under_the_home_page_moves_in_one_plan_and_is_verified() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let dst = "ENG:Engineering Home/Runbooks.md";

    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "--children-of",
            "DOCS:",
            dst,
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(
        env["result"]["roots"],
        json!(["1002", "1004"]),
        "in their order, home page left"
    );
    assert_eq!(env["result"]["summary"]["pages"], 3);
    assert!(confluence.world().writes.is_empty());

    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "--children-of",
            "DOCS:",
            dst,
            "-y",
            "-m",
            "hand over",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let result = envelope(&out, "instance")["result"].clone();
    assert!(
        result["journal_id"].as_str().unwrap().starts_with("mv-"),
        "one journal entry"
    );
    assert_eq!(
        result["verified"],
        json!({
            "pages": 3,
            "at_destination": 3,
            "source_remaining": ["Team Handbook.md"],
            "source_remaining_count": 1,
            "links_resolve": true,
            "workspaces_clean": true,
        })
    );
    let world = confluence.world();
    let moves: Vec<&String> = world
        .writes
        .iter()
        .filter(|w| w.contains("/move/"))
        .collect();
    assert_eq!(
        moves,
        [
            "PUT /rest/api/content/1002/move/append/2002",
            "PUT /rest/api/content/1004/move/append/2002"
        ],
        "appended in their old order"
    );
    for id in ["1002", "1003", "1004"] {
        assert_eq!(world.pages[id].space, "ENG", "{id}");
    }
    assert_eq!(world.pages["1004"].parent.as_deref(), Some("2002"));
    drop(world);

    let out = run(root.path(), &["instance", "doctor", "--json"]);
    let env = envelope(&out, "instance");
    for check in env["result"]["instance"]["checks"].as_array().unwrap() {
        if ["journal", "pages tracked once", "page spaces"]
            .contains(&check["name"].as_str().unwrap())
        {
            assert_eq!(check["status"], "pass", "{check}");
        }
    }
}

#[tokio::test]
async fn several_sources_move_together_and_a_nested_one_is_refused() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);

    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "1004",
            "1002",
            "ENG:",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "instance")["result"]["roots"],
        json!(["1004", "1002"]),
        "as named"
    );

    // Week One is under Onboarding: naming both is a mistake, shown in the plan.
    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "1002",
            "1003",
            "ENG:",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["result"]["blocking"][0]["kind"], "nested_source");

    // Pages from two spaces are two moves.
    let out = run(
        root.path(),
        &["instance", "mv", "1002", "2002", "OPS:", "--json"],
    );
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(confluence.world().writes.is_empty());
}

#[tokio::test]
async fn a_dry_run_that_cannot_run_still_shows_the_whole_plan_and_what_to_rename() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    add_page(&confluence, "2005", "Onboarding", "ENG", "2001");
    let src = "DOCS:Team Handbook/Onboarding.md";

    let out = run(
        root.path(),
        &["instance", "mv", src, "ENG:", "--dry-run", "--json"],
    );
    assert_eq!(
        code(&out),
        7,
        "still a failure for scripts: {}",
        stderr(&out)
    );
    let env = envelope(&out, "instance");
    let result = &env["result"];
    assert_eq!(result["summary"]["pages"], 2, "the plan is there: {result}");
    assert_eq!(result["pages"].as_array().unwrap().len(), 2);
    let blocker = &result["blocking"][0];
    assert_eq!(blocker["kind"], "title_taken");
    assert_eq!(blocker["existing_page_id"], "2005");
    assert_eq!(blocker["suggested_title"], "Onboarding (DOCS)");
    assert!(env["errors"][0]["message"]
        .as_str()
        .unwrap()
        .contains(r#"title "Onboarding""#));

    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            src,
            "ENG:",
            "--on-conflict",
            "suffix",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "instance")["result"]["renamed"],
        json!([{
            "page_id": "1002",
            "from_title": "Onboarding",
            "to_title": "Onboarding (DOCS)",
            "reason": "conflict_suffix",
        }]),
        "only the page renamed, not the pages under it"
    );
    assert!(confluence.world().writes.is_empty());
}

#[tokio::test]
async fn a_destination_given_by_url_and_not_pulled_yet_is_pulled_alone() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    add_page(&confluence, "2003", "Platform", "ENG", "2001");
    add_page(&confluence, "2004", "Unrelated", "ENG", "2001");
    let dest = format!("{}/spaces/ENG/pages/2003/Platform", server.uri());
    let source = format!("{}/pages/viewpage.action?pageId=1004", server.uri());

    let out = run(
        root.path(),
        &["instance", "mv", &source, &dest, "--dry-run", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["result"]["new_parent_id"], "2003");
    assert_eq!(
        env["result"]["pulled"],
        json!([{ "space": "ENG", "page_id": "2003", "path": "Engineering Home/Platform.md" }])
    );
    assert!(root
        .path()
        .join("ENG/Engineering Home/Platform.md")
        .exists());
    assert!(
        !root
            .path()
            .join("ENG/Engineering Home/Unrelated.md")
            .exists(),
        "only what it needs"
    );
    assert!(confluence.world().writes.is_empty());

    // Another server's URL is not a page of this instance.
    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "https://wiki.example.test/pages/viewpage.action?pageId=1004",
            "ENG:",
            "--json",
        ],
    );
    assert_eq!(code(&out), 2, "{}", stderr(&out));
}

#[tokio::test]
async fn locate_and_tree_name_pages_by_id_url_and_path() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    add_page(&confluence, "2003", "Platform", "ENG", "2001");

    let url = format!("{}/display/DOCS/Week+One", server.uri());
    let out = run(root.path(), &["instance", "locate", "1002", &url, "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let pages = env["result"]["pages"].as_array().unwrap();
    assert_eq!(pages[0]["file"], "DOCS/Team Handbook/Onboarding.md");
    assert_eq!(pages[0]["local"], true);
    assert_eq!(pages[0]["state"], "unchanged");
    assert_eq!(pages[1]["page_id"], "1003");

    // Not pulled anywhere: offline, not found; with --remote, where it is.
    let out = run(root.path(), &["instance", "locate", "2003", "--json"]);
    assert_eq!(code(&out), 6, "{}", stderr(&out));
    let out = run(
        root.path(),
        &["instance", "locate", "2003", "--remote", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let page = &env["result"]["pages"][0];
    assert_eq!(
        (page["space"].clone(), page["local"].clone()),
        (json!("ENG"), json!(false))
    );
    assert_eq!(page["remote_version"], 1);

    let out = run(
        root.path(),
        &["instance", "tree", "1001", "--depth", "1", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let ids: Vec<&str> = env["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["page_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["1002", "1004"],
        "children only, not the files beside them"
    );

    let out = run(
        root.path(),
        &["instance", "tree", "ENG:", "--remote", "--json"],
    );
    let env = envelope(&out, "instance");
    let platform = env["result"]["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["page_id"] == "2003")
        .cloned()
        .unwrap();
    assert_eq!(
        (platform["local"].clone(), platform["depth"].clone()),
        (json!(false), json!(1))
    );

    let out = run(
        &root.path().join("DOCS"),
        &["tree", "Team Handbook/Onboarding.md", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "tree")["result"]["pages"][0]["page_id"],
        "1003"
    );
}

#[tokio::test]
async fn status_summarizes_and_select_prints_just_what_is_asked() {
    let (server, _) = server().await;
    let root = instance_root(&server);

    let out = run(root.path(), &["instance", "status", "--summary", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let docs = &env["result"]["spaces"][0]["result"];
    assert_eq!(docs["counts_by_state"], json!({ "unchanged": 4 }));
    assert!(docs.get("pages").is_none());

    let out = run(
        root.path(),
        &[
            "instance",
            "status",
            "--summary",
            "--select",
            "spaces.*.result.clean",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let selected: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(selected, json!([true, true]));

    // A filter keeps the elements that match; an object keeps its keys.
    let select = |path: &str| -> Value {
        let out = run(
            root.path(),
            &["instance", "status", "--summary", "--select", path],
        );
        assert_eq!(code(&out), 0, "{path}: {}", stderr(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    };
    assert_eq!(select("spaces[space_key=ENG].dir"), json!(["ENG"]));
    assert_eq!(
        select("spaces.0.result.counts_by_state.*"),
        json!({ "unchanged": 4 })
    );

    // One that cannot be read is exit 2, in the envelope, before anything runs.
    let out = run(
        root.path(),
        &["instance", "status", "--select", "spaces[space_key=ENG"],
    );
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert!(
        env["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("--select"),
        "{env}"
    );
}

#[tokio::test]
async fn old_agent_docs_are_named_by_every_instance_command() {
    let (server, _) = server().await;
    let root = instance_root(&server);
    for file in ["CLAUDE.md", "DOCS/CLAUDE.md"] {
        let path = root.path().join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        let (_, rest) = text.split_once('\n').unwrap();
        std::fs::write(
            &path,
            format!("<!-- confed:agent-docs version=0.0.1 -->\n{rest}"),
        )
        .unwrap();
    }
    let out = run(root.path(), &["instance", "status", "--json"]);
    let env = envelope(&out, "instance");
    let warning = env["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|w| w.contains("instance doctor --fix"))
        .unwrap_or_else(|| panic!("{env}"))
        .to_string();
    assert!(
        warning.contains("CLAUDE.md (confed 0.0.1)") && warning.contains("DOCS/CLAUDE.md"),
        "{warning}"
    );

    let out = run(
        root.path(),
        &["instance", "doctor", "--fix", "--offline", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let out = run(root.path(), &["instance", "status", "--json"]);
    assert!(envelope(&out, "instance")["warnings"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn progress_can_be_read_as_json_lines_and_a_closed_pipe_is_no_panic() {
    let (server, _) = server().await;
    let root = instance_root(&server);
    let out = run(
        root.path(),
        &["instance", "pull", "--progress", "jsonl", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let events: Vec<Value> = stderr(&out)
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "stage_done" && e["stage"] == "Listing pages"),
        "{events:?}"
    );
    assert!(events.iter().all(|e| e["elapsed_ms"].is_u64()));

    let mut child = confed(root.path(), &["instance", "status", "--json"])
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    assert!(!stderr(&out).contains("panicked"), "{}", stderr(&out));
}

#[tokio::test]
async fn several_trees_move_one_after_the_other_through_the_web_action() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    confluence.world().no_rest_move = true;

    let out = run(
        root.path(),
        &[
            "instance",
            "mv",
            "--children-of",
            "1001",
            "ENG:Engineering Home/Runbooks.md",
            "-y",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["result"]["verified"]["at_destination"], 3);
    let world = confluence.world();
    assert_eq!(world.tasks.len(), 2, "one background task per tree");
    for id in ["1002", "1003", "1004"] {
        assert_eq!(world.pages[id].space, "ENG", "{id}");
    }
}

// -------------------------------------------------------- creating spaces ---

/// The kinds in an envelope's `errors`, in order.
fn kinds(env: &Value) -> Vec<String> {
    env["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap_or("-").to_string())
        .collect()
}

#[tokio::test]
async fn a_new_space_is_created_cloned_registered_and_listed_after_a_dry_run() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let writes = confluence.world().writes.len();

    let create = [
        "instance",
        "create",
        "NOTES",
        "--name",
        "Заметки",
        "--description",
        "Shared notes",
    ];
    let out = run(
        root.path(),
        &[&create[..], &["--dry-run", "--json"]].concat(),
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let result = &env["result"];
    assert_eq!(result["action"], "create");
    assert_eq!(result["dry_run"], true);
    assert_eq!(result["checks"]["key_free"], true);
    assert_eq!(
        result["checks"]["may_create"], true,
        "the probe tells a key refusal from a 403"
    );
    assert_eq!(result["dir"], "NOTES");
    assert_eq!(result["planned"].as_array().unwrap().len(), 3);
    assert!(!root.path().join("NOTES").exists());
    assert!(confluence.world().created.is_empty());
    assert_eq!(
        confluence.world().writes.len(),
        writes,
        "a dry run writes nothing"
    );

    let out = run(root.path(), &[&create[..], &["-y", "--json"]].concat());
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let result = &env["result"];
    assert_eq!(result["space"]["key"], "NOTES");
    assert_eq!(result["space"]["id"], "600");
    assert_eq!(result["space"]["name"], "Заметки");
    assert_eq!(
        result["space"]["home_page_id"], "9001",
        "read back: the create answer omits it"
    );
    assert_eq!(
        result["space"]["url"],
        format!("{}/display/NOTES", server.uri())
    );
    assert_eq!(result["cloned"], json!({ "dir": "NOTES", "pages": 1 }));
    assert_eq!(confluence.world().created, [("NOTES".to_string(), false)]);
    assert!(root.path().join("NOTES/Заметки Home.md").exists());
    assert!(read(root.path(), "CLAUDE.md").contains("| `NOTES` | `NOTES/` |"));
    assert!(read(root.path(), "NOTES/CLAUDE.md").contains("**NOTES**"));

    let out = run(
        root.path(),
        &["instance", "status", "--space", "NOTES", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    let notes = &env["result"]["spaces"][0];
    assert_eq!(notes["space_key"], "NOTES");
    assert_eq!(notes["result"]["clean"], true, "{notes}");

    // A private space goes to `_private`; --no-clone leaves the root alone.
    let out = run(
        root.path(),
        &[
            "instance",
            "create",
            "PRIV",
            "--name",
            "Private",
            "--private",
            "--no-clone",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["result"]["cloned"], Value::Null);
    assert_eq!(confluence.world().created[1], ("PRIV".to_string(), true));
    assert!(!root.path().join("PRIV").exists());
    assert!(!read(root.path(), "CLAUDE.md").contains("PRIV"));
}

#[tokio::test]
async fn a_taken_key_and_a_missing_permission_are_exit_7_each_with_its_kind() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    {
        let mut world = confluence.world();
        world
            .spaces
            .insert("OLD".into(), (504, "Old Notes".into(), None));
        world.archived.push("OLD".into());
    }
    let writes = confluence.world().writes.len();

    for (key, taken_by) in [
        ("OLD", "archived space"),
        ("DOCS", "space"),
        (PERSONAL, "personal"),
    ] {
        let out = run(
            root.path(),
            &[
                "instance",
                "create",
                key,
                "--name",
                "X",
                "--dry-run",
                "--json",
            ],
        );
        assert_eq!(code(&out), 7, "{key}: {}", stderr(&out));
        let env = envelope(&out, "instance");
        assert_eq!(kinds(&env), ["key_taken"], "{key}");
        assert_eq!(env["errors"][0]["code"], "STATE");
        assert!(
            env["errors"][0]["message"]
                .as_str()
                .unwrap()
                .contains(taken_by),
            "{env}"
        );
        assert_eq!(
            env["result"]["checks"]["key_free"], false,
            "the plan is still shown"
        );
    }

    confluence.world().no_create_permission = true;
    let out = run(
        root.path(),
        &[
            "instance",
            "create",
            "NEW",
            "--name",
            "X",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(kinds(&env), ["no_permission"]);
    assert_eq!(env["result"]["checks"]["may_create"], false);

    let out = run(
        root.path(),
        &[
            "instance",
            "create",
            "OLD",
            "--name",
            "X",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(code(&out), 7);
    assert_eq!(
        kinds(&envelope(&out, "instance")),
        ["key_taken", "no_permission"]
    );
    assert_eq!(
        confluence.world().writes.len(),
        writes,
        "dry runs write nothing"
    );

    // For real, the server's refusal is read the same way.
    let out = run(
        root.path(),
        &["instance", "create", "NEW", "--name", "X", "-y", "--json"],
    );
    assert_eq!(code(&out), 7, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(kinds(&env), ["no_permission"]);
    assert!(env["errors"][0]["message"]
        .as_str()
        .unwrap()
        .contains("Create Space"));
    assert!(!root.path().join("NEW").exists());

    // A taken key is refused before anything is sent.
    confluence.world().no_create_permission = false;
    let out = run(
        root.path(),
        &["instance", "create", "OLD", "--name", "X", "-y", "--json"],
    );
    assert_eq!(code(&out), 7);
    assert_eq!(kinds(&envelope(&out, "instance")), ["key_taken"]);
    assert!(confluence.world().created.is_empty());
}

#[tokio::test]
async fn a_bad_key_or_a_missing_name_is_exit_2_before_the_server_is_asked() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let requests = confluence.world().requests;

    for (args, kind, says) in [
        (&["NO-TES", "--name", "X"][..], "invalid_key", "A-Z"),
        (
            &["notes", "--name", "X"],
            "invalid_key",
            "did you mean NOTES",
        ),
        (&["NOTES"], "name_required", "--name"),
        (&["NOTES", "--name", " "], "name_required", "--name"),
    ] {
        let out = run(
            root.path(),
            &[&["instance", "create"][..], args, &["--json"]].concat(),
        );
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        let env = envelope(&out, "instance");
        assert_eq!(kinds(&env), [kind], "{args:?}");
        assert_eq!(env["errors"][0]["code"], "USAGE");
        let text = format!(
            "{} {}",
            env["errors"][0]["message"], env["errors"][0]["hint"]
        );
        assert!(text.contains(says), "{args:?}: {text}");
    }
    // A long key is refused with the flavor's limit.
    let long = "A".repeat(256);
    let out = run(
        root.path(),
        &["instance", "create", &long, "--name", "X", "--json"],
    );
    assert_eq!(code(&out), 2);
    assert!(envelope(&out, "instance")["errors"][0]["message"]
        .as_str()
        .unwrap()
        .contains("255"));
    assert_eq!(
        confluence.world().requests,
        requests,
        "nothing was asked of the server"
    );
}

#[tokio::test]
async fn a_clone_that_fails_after_the_create_says_so_and_instance_clone_finishes_it() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    // The new space's content refuses this token, so the clone fails.
    confluence.world().locked_out.push("NOTES".into());

    let out = run(
        root.path(),
        &[
            "instance", "create", "NOTES", "--name", "Notes", "-y", "--json",
        ],
    );
    assert_eq!(code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(kinds(&env), ["clone_failed"]);
    assert_eq!(
        env["result"]["space"]["key"], "NOTES",
        "the space is reported"
    );
    assert_eq!(env["result"]["cloned"], Value::Null);
    let error = &env["errors"][0];
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("was created on the server"),
        "{error}"
    );
    assert!(
        error["hint"]
            .as_str()
            .unwrap()
            .contains("confed instance clone NOTES"),
        "{error}"
    );
    assert_eq!(confluence.world().created.len(), 1);

    // Asked again, the create refuses: the key is now taken.
    let out = run(
        root.path(),
        &["instance", "create", "NOTES", "--name", "Notes", "--json"],
    );
    assert_eq!(code(&out), 7);

    confluence.world().locked_out.clear();
    let out = run(root.path(), &["instance", "clone", "NOTES", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(env["result"]["spaces"][0]["status"], "cloned", "{env}");
    assert_eq!(env["result"]["spaces"][0]["pages"], 1);
    assert!(root.path().join("NOTES/Notes Home.md").exists());
    let out = run(
        root.path(),
        &["instance", "status", "--space", "NOTES", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(confluence.world().created.len(), 1, "never created twice");
}

#[tokio::test]
async fn space_create_only_creates_the_space() {
    let (server, confluence) = server().await;
    let dir = tempfile::tempdir().unwrap();
    let flags = [
        "--base-url",
        &server.uri(),
        "--flavor",
        "dc",
        "--token",
        TOKEN,
        "--json",
    ];

    let out = run(
        dir.path(),
        &[
            &["space", "create", "SOLO", "--name", "Solo", "--dry-run"][..],
            &flags,
        ]
        .concat(),
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "space");
    assert_eq!(env["result"]["dry_run"], true);
    assert!(confluence.world().created.is_empty());

    let out = run(
        dir.path(),
        &[&["space", "create", "SOLO", "--name", "Solo"][..], &flags].concat(),
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let env = envelope(&out, "space");
    assert_eq!(env["result"]["action"], "create");
    assert_eq!(env["result"]["space"]["key"], "SOLO");
    assert_eq!(env["result"]["space"]["home_page_id"], "9001");
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "no workspace is made"
    );

    let out = run(
        dir.path(),
        &[&["space", "create", "SOLO", "--name", "Solo"][..], &flags].concat(),
    );
    assert_eq!(code(&out), 7);
    assert_eq!(kinds(&envelope(&out, "space")), ["key_taken"]);
}

// --------------------------------------------------------- administration ---

#[tokio::test]
async fn admin_runs_at_the_root_with_the_shared_credential() {
    let (server, _) = server().await;
    let root = instance_root(&server);

    let out = run(
        root.path(),
        &["admin", "group", "members", "docs-team", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let value = envelope(&out, "admin");
    assert_eq!(value["result"]["members"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn admin_at_a_root_without_a_shared_credential_uses_a_workspaces_own() {
    let (server, _) = server().await;
    let root = tempfile::tempdir().unwrap();
    clone_alone(root.path(), &server, "DOCS");
    let out = run(root.path(), &["instance", "adopt", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!root.path().join(".confed-instance-session.db").exists());

    let out = run(
        root.path(),
        &["admin", "group", "members", "docs-team", "--json"],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "admin")["result"]["members"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn perms_at_the_root_take_the_space_as_a_flag_or_a_target_and_say_when_none_is_named() {
    let (server, _) = server().await;
    let root = instance_root(&server);

    for args in [
        &["admin", "perms", "list", "--space", "DOCS", "--json"][..],
        &["admin", "perms", "list", "DOCS:", "--json"],
    ] {
        let out = run(root.path(), args);
        assert_eq!(code(&out), 0, "{args:?}: {}", stderr(&out));
        let value = envelope(&out, "admin");
        assert_eq!(value["result"]["space"], "DOCS", "{args:?}");
        assert_eq!(
            value["result"]["permissions"].as_array().unwrap().len(),
            6,
            "{args:?}"
        );
    }

    // A space that is not cloned here is a space all the same.
    let out = run(root.path(), &["admin", "perms", "list", "OPS:", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        envelope(&out, "admin")["result"]["permissions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let out = run(
        root.path(),
        &["admin", "perms", "list", "NOSUCH:", "--json"],
    );
    assert_eq!(code(&out), 6, "{}", stderr(&out));

    // No space named: said as such, before the server is asked anything.
    let before = server.received_requests().await.unwrap().len();
    for args in [
        &["admin", "perms", "list", "--json"][..],
        &[
            "admin",
            "perms",
            "grant",
            "group:docs-team",
            "--op",
            "space:read",
            "--json",
        ],
    ] {
        let out = run(root.path(), args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr(&out));
        let value = envelope(&out, "admin");
        assert_eq!(value["errors"][0]["kind"], "space_required", "{args:?}");
        assert!(
            value["errors"][0]["hint"]
                .as_str()
                .unwrap()
                .contains("DOCS, ENG"),
            "{value}"
        );
    }
    assert_eq!(server.received_requests().await.unwrap().len(), before);

    // The subject and the space, in either order.
    for args in [
        &[
            "admin",
            "perms",
            "grant",
            "group:docs-readers",
            "ENG:",
            "--op",
            "space:read",
        ][..],
        &[
            "admin",
            "perms",
            "grant",
            "ENG:",
            "group:docs-readers",
            "--op",
            "comment:create",
        ],
    ] {
        let out = run(root.path(), &[args, &["--json"]].concat());
        assert_eq!(code(&out), 0, "{args:?}: {}", stderr(&out));
        assert_eq!(envelope(&out, "admin")["result"]["space"], "ENG");
    }
}

#[tokio::test]
async fn listings_are_narrowed_by_the_command_not_by_a_script() {
    let (server, _) = server().await;
    let root = instance_root(&server);
    let result = |args: &[&str]| -> Value {
        let out = run(root.path(), &[args, &["--json"]].concat());
        assert_eq!(code(&out), 0, "{args:?}: {}", stderr(&out));
        envelope(&out, "admin")["result"].clone()
    };

    // One subject's permissions.
    let team = result(&[
        "admin",
        "perms",
        "list",
        "DOCS:",
        "--subject",
        "group:docs-team",
    ]);
    assert_eq!(team["subject"], "group:docs-team");
    let operations: Vec<&str> = team["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .inspect(|p| assert_eq!(p["subject"]["name"], "docs-team"))
        .map(|p| p["operation"].as_str().unwrap())
        .collect();
    assert_eq!(operations, ["space:read", "page:create", "comment:create"]);

    // One entry per subject, each named as a command takes it.
    let compact = result(&["admin", "perms", "list", "DOCS:", "--compact"]);
    assert!(compact.get("permissions").is_none(), "{compact}");
    let subjects = compact["subjects"].as_array().unwrap();
    let named: Vec<&str> = subjects
        .iter()
        .map(|s| s["subject"].as_str().unwrap())
        .collect();
    assert_eq!(
        named,
        [
            "group:confluence-users",
            "group:docs-team",
            "user:alice.ng",
            "anonymous"
        ]
    );
    assert_eq!(
        subjects[1],
        json!({ "subject": "group:docs-team", "type": "group", "id": "docs-team",
                "name": "docs-team",
                "operations": ["space:read", "page:create", "comment:create"] })
    );
    assert_eq!(subjects[2]["name"], "Alice Ng");
    assert_eq!(subjects[2]["id"], "ff80a1");

    // A user is asked for by username, and both narrow together.
    let alice = result(&[
        "admin",
        "perms",
        "list",
        "DOCS:",
        "--subject",
        "user:alice.ng",
        "--compact",
    ]);
    assert_eq!(alice["subjects"].as_array().unwrap().len(), 1);
    assert_eq!(
        alice["subjects"][0]["operations"],
        json!(["space:administer"])
    );
    let nobody = result(&[
        "admin",
        "perms",
        "list",
        "DOCS:",
        "--subject",
        "group:docs-readers",
    ]);
    assert_eq!(nobody["permissions"], json!([]));

    // …and --select reads the rest out of it.
    let out = run(
        root.path(),
        &[
            "admin",
            "perms",
            "list",
            "DOCS:",
            "--select",
            "permissions[subject.name=docs-team].operation",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let selected: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        selected,
        json!(["space:read", "page:create", "comment:create"])
    );

    let out = run(root.path(), &["admin", "perms", "list", "DOCS:"]);
    let human = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(human.contains("user:alice.ng (Alice Ng)"), "{human}");
    assert!(
        human.contains("space:read page:create comment:create"),
        "{human}"
    );

    // Groups by a part of their name, in any letter case.
    let groups = result(&["admin", "group", "list", "--match", "DOCS"]);
    assert_eq!(
        groups["groups"],
        json!([{ "name": "docs-readers", "id": null }, { "name": "docs-team", "id": null }])
    );
    let groups = result(&["admin", "group", "list", "--match", "docs", "--limit", "1"]);
    assert_eq!(groups["groups"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn spaces_narrows_to_the_spaces_named_without_listing_the_site() {
    let (server, _) = server().await;
    let root = instance_root(&server);
    let rows = |args: &[&str]| -> Vec<Value> {
        let out = run(
            root.path(),
            &[&["instance", "spaces", "--json"], args].concat(),
        );
        assert_eq!(code(&out), 0, "{args:?}: {}", stderr(&out));
        envelope(&out, "instance")["result"]["spaces"]
            .as_array()
            .unwrap()
            .clone()
    };

    let before = server.received_requests().await.unwrap().len();
    let ops = rows(&["--remote", "--space", "OPS"]);
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(ops[0]["space_key"], "OPS");
    assert_eq!(ops[0]["name"], "Operations");
    assert_eq!(
        (ops[0]["cloned"].clone(), ops[0]["on_server"].clone()),
        (json!(false), json!(true))
    );
    let asked: Vec<String> = server.received_requests().await.unwrap()[before..]
        .iter()
        .map(|r| r.url.path().to_string())
        .collect();
    assert_eq!(
        asked,
        ["/rest/api/space/OPS"],
        "one space is asked for by its key"
    );

    let docs = rows(&["--remote", "--space", "DOCS"]);
    assert_eq!(docs.len(), 1);
    assert_eq!(
        (docs[0]["name"].clone(), docs[0]["cloned"].clone()),
        (json!("Documentation"), json!(true))
    );
    assert_eq!(rows(&["--space", "ENG"]).len(), 1, "without the server too");
    assert_eq!(rows(&["--remote", "--space", "DOCS,OPS"]).len(), 2);

    for args in [&["--remote", "--space", "NOSUCH"][..], &["--space", "OPS"]] {
        let out = run(
            root.path(),
            &[&["instance", "spaces", "--json"], args].concat(),
        );
        assert_eq!(code(&out), 6, "{args:?}: {}", stderr(&out));
        assert_eq!(
            envelope(&out, "instance")["errors"][0]["kind"],
            "unknown_space"
        );
    }
}

/// The usernames in a `members` list.
fn usernames(members: &Value) -> Vec<&str> {
    members
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["username"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_change_reports_what_it_came_to() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let admin = |args: &[&str]| run(root.path(), &[&["admin"], args, &["--json"]].concat());
    let result = |args: &[&str]| -> Value {
        let out = admin(args);
        assert_eq!(code(&out), 0, "{args:?}: {}", stderr(&out));
        envelope(&out, "admin")["result"].clone()
    };

    // A grant and a revoke: everything the subject holds afterwards.
    let readers = "group:docs-readers";
    let granted = result(&[
        "perms",
        "grant",
        readers,
        "DOCS:",
        "--op",
        "space:read,comment:create",
    ]);
    assert_eq!(
        granted["operations"],
        json!(["space:read", "comment:create"])
    );
    assert_eq!(granted["held"], json!(["space:read", "comment:create"]));
    let granted = result(&["perms", "grant", readers, "DOCS:", "--op", "page:create"]);
    assert_eq!(granted["operations"], json!(["page:create"]));
    assert_eq!(
        granted["held"],
        json!(["space:read", "comment:create", "page:create"])
    );
    let revoked = result(&["perms", "revoke", readers, "DOCS:", "--op", "space:read"]);
    assert_eq!(revoked["held"], json!(["comment:create", "page:create"]));
    let alice = result(&[
        "perms",
        "grant",
        "user:alice.ng",
        "DOCS:",
        "--op",
        "page:delete",
    ]);
    assert_eq!(alice["held"], json!(["space:administer", "page:delete"]));

    // Members: who was added, who was in already, who nobody knows, and who
    // is in the group now. The unknown one stops nobody else.
    let out = admin(&[
        "group",
        "add",
        "docs-readers",
        "alice.ng",
        "carol",
        "nobody",
    ]);
    assert_eq!(code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "admin");
    assert_eq!(env["result"]["users"], json!(["alice.ng"]));
    assert_eq!(env["result"]["already_members"], json!(["carol"]));
    assert_eq!(env["result"]["unknown_users"], json!(["nobody"]));
    assert_eq!(usernames(&env["result"]["members"]), ["carol", "alice.ng"]);
    assert_eq!(kinds(&env), ["unknown_user"]);
    assert_eq!(env["errors"][0]["code"], "NOT_FOUND");

    let removed = result(&["group", "remove", "docs-readers", "alice.ng", "bob.lee"]);
    assert_eq!(removed["users"], json!(["alice.ng"]));
    assert_eq!(removed["not_members"], json!(["bob.lee"]));
    assert_eq!(usernames(&removed["members"]), ["carol"]);

    let out = admin(&["group", "remove", "docs-readers", "nobody", "carol"]);
    assert_eq!(code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "admin");
    assert_eq!(env["result"]["users"], json!(["carol"]));
    assert_eq!(env["result"]["unknown_users"], json!(["nobody"]));
    assert_eq!(env["result"]["members"], json!([]));

    // Alone, an unknown user or group is the command's own failure, and a
    // group that does not exist is found out before anything is sent.
    let out = admin(&["group", "add", "docs-readers", "nobody"]);
    assert_eq!(code(&out), 6, "{}", stderr(&out));
    assert_eq!(kinds(&envelope(&out, "admin")), ["unknown_user"]);
    let writes = confluence.world().writes.len();
    let out = admin(&["group", "add", "nosuch", "alice.ng", "carol"]);
    assert_eq!(code(&out), 6, "{}", stderr(&out));
    assert_eq!(confluence.world().writes.len(), writes);
}

#[tokio::test]
async fn a_group_is_created_with_the_members_of_another() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let admin = |args: &[&str]| {
        run(
            root.path(),
            &[&["admin", "group"], args, &["--json"]].concat(),
        )
    };

    // A dry run reads who would be added and sends nothing.
    let out = admin(&[
        "create",
        "notes-team",
        "--members-from",
        "docs-team",
        "--dry-run",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let plan = envelope(&out, "admin")["result"].clone();
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["users"], json!(["alice.ng", "bob.lee"]));
    assert_eq!(plan["planned"].as_array().unwrap().len(), 3, "{plan}");
    assert!(!confluence.world().groups.contains_key("notes-team"));
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    let out = admin(&["create", "notes-team", "--members-from", "docs-team"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let made = envelope(&out, "admin")["result"].clone();
    assert_eq!(made["action"], "group.create");
    assert_eq!(made["group"]["name"], "notes-team");
    assert_eq!(made["members_from"], "docs-team");
    assert_eq!(made["users"], json!(["alice.ng", "bob.lee"]));
    assert_eq!(
        usernames(&made["members"]),
        ["alice.ng", "bob.lee"],
        "read back from the server"
    );
    assert_eq!(
        confluence.world().groups["notes-team"],
        ["alice.ng", "bob.lee"]
    );

    // A source that is not there stops it before the group is made, and a
    // group that is there already says how to add to it instead.
    let out = admin(&["create", "other-team", "--members-from", "nosuch"]);
    assert_eq!(code(&out), 6, "{}", stderr(&out));
    assert!(!confluence.world().groups.contains_key("other-team"));
    for dry in [&[][..], &["--dry-run"]] {
        let out = admin(
            &[
                &["create", "notes-team", "--members-from", "docs-readers"],
                dry,
            ]
            .concat(),
        );
        assert_eq!(code(&out), 4, "{dry:?}: {}", stderr(&out));
        let env = envelope(&out, "admin");
        assert_eq!(kinds(&env), ["group_exists"]);
        assert!(env["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("group add notes-team"));
    }
    let out = admin(&["add", "notes-team", "--members-from", "docs-readers"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let added = envelope(&out, "admin")["result"].clone();
    assert_eq!(added["users"], json!(["carol"]));
    assert_eq!(
        usernames(&added["members"]),
        ["alice.ng", "bob.lee", "carol"]
    );

    // Run again, it has nothing left to do and says so.
    let out = admin(&["add", "notes-team", "--members-from", "docs-team"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let again = envelope(&out, "admin")["result"].clone();
    assert_eq!(again["users"], json!([]));
    assert_eq!(again["already_members"], json!(["alice.ng", "bob.lee"]));
}

#[tokio::test]
async fn one_subjects_permissions_are_copied_to_another_space_and_read_back() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let copy = |args: &[&str]| {
        run(
            root.path(),
            &[&["admin", "perms", "copy", "--json"], args].concat(),
        )
    };
    let team = ["space:read", "page:create", "comment:create"];
    let renamed = [
        "--from",
        "DOCS",
        "--to",
        "ENG",
        "--subject",
        "group:docs-team",
        "--as",
        "group:notes-team",
    ];

    // Whoever --as names has to be there: nothing is granted to nobody.
    let out = copy(&renamed);
    assert_eq!(code(&out), 6, "{}", stderr(&out));
    let env = envelope(&out, "admin");
    assert_eq!(kinds(&env), ["unknown_group"]);
    assert!(env["errors"][0]["hint"]
        .as_str()
        .unwrap()
        .contains("group create notes-team"));
    assert!(confluence.world().writes.is_empty());

    let out = run(
        root.path(),
        &[
            "admin",
            "group",
            "create",
            "notes-team",
            "--members-from",
            "docs-team",
            "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let writes = confluence.world().writes.len();

    // A dry run reads both spaces and says what it would grant.
    let out = copy(&[&renamed[..], &["--dry-run"]].concat());
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let plan = envelope(&out, "admin")["result"].clone();
    assert_eq!(
        (plan["dry_run"].clone(), plan["action"].clone()),
        (json!(true), json!("perms.copy"))
    );
    assert_eq!(plan["copied"][0]["granted"], json!(team));
    assert!(
        plan["copied"][0].get("held").is_none(),
        "nothing changed, nothing to read back"
    );
    assert_eq!(plan["planned"].as_array().unwrap().len(), 1, "{plan}");
    assert_eq!(confluence.world().writes.len(), writes);

    let out = copy(&renamed);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let done = envelope(&out, "admin")["result"].clone();
    assert_eq!(
        (done["from"].clone(), done["to"].clone()),
        (json!("DOCS"), json!("ENG"))
    );
    assert_eq!(
        (done["subject"].clone(), done["as"].clone()),
        (json!("group:docs-team"), json!("group:notes-team"))
    );
    assert_eq!(
        done["copied"],
        json!([{ "from": "group:docs-team", "subject": "group:notes-team", "ok": true,
                 "granted": team, "already_granted": [], "held": team }])
    );
    assert_eq!(done["skipped"], json!([]));

    // Again: all of it is there already, and nothing is sent.
    let writes = confluence.world().writes.len();
    let out = copy(&renamed);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let again = envelope(&out, "admin")["result"]["copied"][0].clone();
    assert_eq!(
        (again["granted"].clone(), again["already_granted"].clone()),
        (json!([]), json!(team))
    );
    assert_eq!(again["held"], json!(team));
    assert_eq!(confluence.world().writes.len(), writes);

    // What cannot be copied says why, each with its kind.
    for (args, exit, kind) in [
        (
            &[
                "--from",
                "DOCS",
                "--to",
                "ENG",
                "--subject",
                "group:docs-readers",
            ][..],
            6,
            "nothing_to_copy",
        ),
        (
            &[
                "--from",
                "DOCS",
                "--to",
                "ENG",
                "--subject",
                "user:alice.ng",
                "--as",
                "user:nobody",
            ],
            6,
            "unknown_user",
        ),
    ] {
        let out = copy(args);
        assert_eq!(code(&out), exit, "{args:?}: {}", stderr(&out));
        assert_eq!(kinds(&envelope(&out, "admin")), [kind], "{args:?}");
    }
    assert_eq!(code(&copy(&["--from", "DOCS", "--to", "DOCS"])), 2);
    assert_eq!(code(&copy(&["--from", "NOSUCH", "--to", "ENG"])), 6);
    assert_eq!(confluence.world().writes.len(), writes);
}

#[tokio::test]
async fn every_grant_of_a_space_is_copied_and_one_that_fails_stops_no_other() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let copy = |args: &[&str]| {
        run(
            root.path(),
            &[&["admin", "perms", "copy", "--json"], args].concat(),
        )
    };

    let out = copy(&["--from", "DOCS", "--to", "OPS"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let done = envelope(&out, "admin")["result"].clone();
    let entries: Vec<(&str, usize, usize)> = done["copied"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            assert_eq!(e["from"], e["subject"], "each to itself");
            let count = |key: &str| e[key].as_array().unwrap().len();
            (
                e["subject"].as_str().unwrap(),
                count("granted"),
                count("already_granted"),
            )
        })
        .collect();
    assert_eq!(
        entries,
        [
            ("group:confluence-users", 0, 1),
            ("group:docs-team", 3, 0),
            ("user:alice.ng", 1, 0),
            ("anonymous", 1, 0)
        ]
    );
    assert_eq!(done["copied"][2]["held"], json!(["space:administer"]));
    let ops = confluence.world().grants["OPS"].clone();
    assert!(
        ops.contains(&("user/ff80a1".into(), "space".into(), "administer".into())),
        "{ops:?}"
    );
    assert!(
        ops.contains(&("anonymous".into(), "space".into(), "read".into())),
        "{ops:?}"
    );
    assert_eq!(
        ops.len(),
        6,
        "what OPS granted already stays, once: {ops:?}"
    );

    // A group that was deleted and a user nobody knows any more still hold
    // permissions in the source. The first fails, the second is skipped, and
    // everybody else is copied.
    {
        let mut world = confluence.world();
        let grants = world.grants.get_mut("DOCS").unwrap();
        grants.insert(
            0,
            ("group/gone-team".into(), "page".into(), "delete".into()),
        );
        grants.push(("user/ff80zz".into(), "space".into(), "read".into()));
    }
    let out = copy(&["--from", "DOCS", "--to", "ENG"]);
    assert_eq!(code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "admin");
    assert_eq!(kinds(&env), ["unknown_group"]);
    let copied = env["result"]["copied"].as_array().unwrap();
    assert_eq!(copied.len(), 5);
    assert_eq!(
        (copied[0]["subject"].clone(), copied[0]["ok"].clone()),
        (json!("group:gone-team"), json!(false))
    );
    assert_eq!(
        (copied[0]["granted"].clone(), copied[0]["held"].clone()),
        (json!([]), json!([]))
    );
    assert!(copied[1..].iter().all(|e| e["ok"] == true), "{copied:?}");
    assert_eq!(
        env["result"]["skipped"],
        json!([{ "subject": "user:ff80zz", "reason": "the server no longer knows this user" }])
    );
    assert_eq!(confluence.world().grants["ENG"].len(), 6);
}

#[tokio::test]
async fn a_new_space_takes_another_spaces_permissions_in_the_same_command() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let create = |args: &[&str]| {
        let base = [
            "instance",
            "create",
            "NOTES",
            "--name",
            "Team Notes",
            "--json",
        ];
        run(root.path(), &[&base[..], args].concat())
    };
    let mapped = [
        "--permissions-from",
        "DOCS",
        "--map",
        "group:docs-team=group:notes-team",
    ];
    let team = ["space:read", "page:create", "comment:create"];

    // What the copy needs is checked before the space exists.
    for (args, kind) in [
        (&mapped[..], "unknown_group"),
        (
            &[
                "--permissions-from",
                "DOCS",
                "--map",
                "group:docs-readers=group:docs-team",
            ],
            "nothing_to_copy",
        ),
    ] {
        let out = create(&[args, &["-y"]].concat());
        assert_eq!(code(&out), 6, "{args:?}: {}", stderr(&out));
        assert_eq!(kinds(&envelope(&out, "instance")), [kind], "{args:?}");
    }
    assert_eq!(code(&create(&["--permissions-from", "NOSUCH", "-y"])), 6);
    assert_eq!(
        code(&create(&[
            "--permissions-from",
            "DOCS",
            "--map",
            "docs-team",
            "-y"
        ])),
        2
    );
    assert!(confluence.world().created.is_empty());
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    // A dry run: the group it would make, and what it would grant.
    let out = create(&[&mapped[..], &["--create-groups", "--dry-run"]].concat());
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let plan = envelope(&out, "instance")["result"].clone();
    assert_eq!(
        plan["permissions"]["groups_created"],
        json!([{ "group": "notes-team", "members_from": "docs-team", "users": ["alice.ng", "bob.lee"] }])
    );
    assert_eq!(
        plan["permissions"]["copied"][1]["subject"],
        "group:notes-team"
    );
    assert_eq!(plan["permissions"]["copied"][1]["granted"], json!(team));
    let steps: Vec<&str> = plan["planned"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    assert!(
        steps.contains(&"create group notes-team with the 2 members of docs-team"),
        "{steps:?}"
    );
    assert!(
        confluence.world().writes.is_empty(),
        "{:?}",
        confluence.world().writes
    );

    // The whole task, in one command.
    let out = create(&[&mapped[..], &["--create-groups", "-y"]].concat());
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let done = envelope(&out, "instance")["result"].clone();
    assert_eq!(done["space"]["key"], "NOTES");
    assert_eq!(done["cloned"]["dir"], "NOTES");
    let permissions = &done["permissions"];
    assert_eq!(
        (permissions["from"].clone(), permissions["to"].clone()),
        (json!("DOCS"), json!("NOTES"))
    );
    assert_eq!(permissions["groups_created"][0]["group"], "notes-team");
    assert_eq!(
        usernames(&permissions["groups_created"][0]["members"]),
        ["alice.ng", "bob.lee"]
    );
    assert_eq!(
        permissions["copied"][1],
        json!({ "from": "group:docs-team", "subject": "group:notes-team", "ok": true,
                "granted": team, "already_granted": [], "held": team })
    );
    // What the new space grants by default is there already, and stays.
    assert_eq!(
        permissions["copied"][0]["subject"],
        "group:confluence-users"
    );
    assert_eq!(
        permissions["copied"][0]["already_granted"],
        json!(["space:read"])
    );
    let world = confluence.world();
    assert_eq!(world.groups["notes-team"], ["alice.ng", "bob.lee"]);
    assert_eq!(
        world.grants["NOTES"].len(),
        6,
        "{:?}",
        world.grants["NOTES"]
    );
    assert!(!world.grants["NOTES"]
        .iter()
        .any(|(who, _, _)| who == "group/docs-team"));
}

#[tokio::test]
async fn permissions_that_fail_after_the_create_say_so_and_perms_copy_finishes_them() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    // A group that was deleted still holds a permission in the source.
    confluence.world().grants.get_mut("DOCS").unwrap().push((
        "group/gone-team".into(),
        "page".into(),
        "delete".into(),
    ));

    let out = run(
        root.path(),
        &[
            "instance",
            "create",
            "NOTES",
            "--name",
            "Team Notes",
            "--permissions-from",
            "DOCS",
            "-y",
            "--json",
        ],
    );
    assert_eq!(code(&out), 8, "{}", stderr(&out));
    let env = envelope(&out, "instance");
    assert_eq!(kinds(&env), ["unknown_group"]);
    assert_eq!(
        env["result"]["space"]["key"], "NOTES",
        "the space was created"
    );
    assert_eq!(env["result"]["cloned"]["dir"], "NOTES", "and cloned");
    let copied = env["result"]["permissions"]["copied"].as_array().unwrap();
    assert_eq!(
        copied.iter().filter(|e| e["ok"] == true).count(),
        4,
        "{copied:?}"
    );
    let warning = env["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect::<String>();
    assert!(
        warning.contains("confed admin perms copy --from DOCS --to NOTES"),
        "{warning}"
    );

    // Finishing it grants nothing twice.
    confluence
        .world()
        .groups
        .insert("gone-team".into(), Vec::new());
    let writes = confluence.world().writes.len();
    let out = run(
        root.path(),
        &[
            "admin", "perms", "copy", "--from", "DOCS", "--to", "NOTES", "--json",
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let granted: Vec<usize> = envelope(&out, "admin")["result"]["copied"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["granted"].as_array().unwrap().len())
        .collect();
    assert_eq!(granted, [0, 0, 0, 0, 1]);
    assert_eq!(confluence.world().writes.len(), writes + 1);
}

#[tokio::test]
async fn doctor_fix_writes_the_administration_section_and_its_examples_run() {
    let (server, _) = server().await;
    let root = instance_root(&server);

    // A root whose contract was written by an older confed.
    let path = root.path().join("CLAUDE.md");
    std::fs::write(
        &path,
        "<!-- confed:agent-docs version=0.0.1 -->\n# confed instance root\n",
    )
    .unwrap();
    let out = run(root.path(), &["instance", "doctor", "--fix", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let guide = read(root.path(), "CLAUDE.md");
    assert!(guide.contains("## Administration"), "{guide}");
    for task in [
        "**Who can read a space**",
        "**Copy a group**",
        "**Copy a space's permissions**",
    ] {
        assert!(guide.contains(task), "{task}");
    }
    assert!(
        guide.contains("--select 'spaces.*.result.clean'"),
        "quoted, for zsh"
    );
    assert!(!guide.contains("--select spaces"), "never unquoted");

    // What it tells an agent to type works as written, here at the root.
    let select = |args: &[&str]| -> Value {
        let out = run(root.path(), args);
        assert_eq!(code(&out), 0, "{args:?}: {}", stderr(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let readers = select(&[
        "admin",
        "perms",
        "list",
        "DOCS:",
        "--compact",
        "--select",
        "subjects[operations=space:read].subject",
    ]);
    assert_eq!(
        readers,
        json!(["group:confluence-users", "group:docs-team", "anonymous"])
    );
    assert_eq!(
        select(&[
            "instance",
            "status",
            "--select",
            "spaces[ok=false].space_key"
        ]),
        json!([])
    );
    let flags = select(&[
        "commands",
        "admin",
        "group",
        "create",
        "--select",
        "commands.0.flags.*.long",
    ]);
    assert_eq!(flags, json!(["--members-from", "--dry-run"]));
}

/// The task this was built for, as an agent now runs it: a new space, and a
/// group with the members and the permissions of another space's group. Three
/// calls at the root, no `-C`, and each result enough to confirm its change.
#[tokio::test]
async fn a_space_and_a_group_like_anothers_take_three_calls_that_confirm_themselves() {
    let (server, confluence) = server().await;
    let root = instance_root(&server);
    let call = |args: &[&str]| -> Value {
        let out = run(root.path(), args);
        assert_eq!(code(&out), 0, "{args:?}: {}", stderr(&out));
        let command = if args[0] == "instance" {
            "instance"
        } else {
            "admin"
        };
        let env = envelope(&out, command);
        assert_eq!(env["errors"], json!([]), "{args:?}");
        env["result"].clone()
    };

    let space = call(&[
        "instance",
        "create",
        "NOTES",
        "--name",
        "Team Notes",
        "-y",
        "--json",
    ]);
    assert_eq!(space["space"]["key"], "NOTES");
    assert_eq!(space["cloned"]["dir"], "NOTES");

    let group = call(&[
        "admin",
        "group",
        "create",
        "notes-team",
        "--members-from",
        "docs-team",
        "--json",
    ]);
    assert_eq!(group["group"]["name"], "notes-team");
    assert_eq!(usernames(&group["members"]), ["alice.ng", "bob.lee"]);
    assert_eq!(group["unknown_users"], json!([]));

    let perms = call(&[
        "admin",
        "perms",
        "copy",
        "--from",
        "DOCS",
        "--to",
        "NOTES",
        "--subject",
        "group:docs-team",
        "--as",
        "group:notes-team",
        "--json",
    ]);
    let held = json!(["space:read", "page:create", "comment:create"]);
    assert_eq!(perms["copied"][0]["subject"], "group:notes-team");
    assert_eq!(perms["copied"][0]["granted"], held);
    assert_eq!(perms["copied"][0]["held"], held);

    // The server agrees with what the three results said.
    let world = confluence.world();
    assert_eq!(world.groups["notes-team"], ["alice.ng", "bob.lee"]);
    let granted: Vec<String> = world.grants["NOTES"]
        .iter()
        .filter(|(who, _, _)| who == "group/notes-team")
        .map(|(_, target, key)| format!("{target}:{key}"))
        .collect();
    assert_eq!(json!(granted), held);
}
