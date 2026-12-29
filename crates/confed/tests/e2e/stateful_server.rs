use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

pub const TOKEN: &str = "pat-token";
pub const PERSONAL: &str = "~ff8081817a1b2c3d4e5f6071";
const SESSION: &str = "JSESSIONID=9000000abc";
const ATL_TOKEN: &str = "9000000def";

#[derive(Clone)]
pub struct Page {
    pub title: String,
    pub space: String,
    pub parent: Option<String>,
    pub version: u32,
    pub body: String,
}

#[derive(Default)]
pub struct World {
    pub spaces: BTreeMap<String, (u64, String, Option<String>)>,
    pub pages: BTreeMap<String, Page>,
    pub locked_out: Vec<String>,
    pub writes: Vec<String>,
    pub broken_updates: Vec<String>,
    pub refuse_moves: Option<u16>,
    pub no_rest_move: bool,
    pub no_web_move: bool,
    pub xsrf: Xsrf,
    pub requests: usize,
    pub move_requests: usize,
    pub tasks: BTreeMap<String, (String, String, String, u32)>,
    pub archived: Vec<String>,
    pub no_create_permission: bool,
    pub created: Vec<(String, bool)>,
    pub users: BTreeMap<String, (String, String)>,
    pub groups: BTreeMap<String, Vec<String>>,
    pub grants: BTreeMap<String, Vec<(String, String, String)>>,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Xsrf {
    #[default]
    NoCheckPasses,
    TokenOnly,
    RefusesAll,
}

fn xsrf_page() -> ResponseTemplate {
    ResponseTemplate::new(403).set_body_string(
        "<html><head><title>Session Expired - Confluence</title></head><body>\
         XSRF Security Token Missing: a required security token was not present</body></html>",
    )
}

#[derive(Clone)]
pub struct Confluence(Arc<Mutex<World>>);

impl Confluence {
    pub fn new() -> Self {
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
        // Newer servers key a personal space by its owner's user key (SPEC-0003#s33)
        world.spaces.insert(
            PERSONAL.into(),
            (503, "Alice Ng".into(), Some("4001".into())),
        );
        world.add_pages();
        world.add_people();
        Self(Arc::new(Mutex::new(world)))
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

fn error(status: u16, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "statusCode": status, "message": message }))
}

fn listing(results: &[Value]) -> Value {
    json!({ "results": results, "start": 0, "limit": 500, "size": 0, "_links": {} })
}

impl World {
    fn add_pages(&mut self) {
        let mut page = |id: &str, title: &str, space: &str, parent: Option<&str>, body: &str| {
            self.pages.insert(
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
    }

    fn add_people(&mut self) {
        for (username, key, name) in [
            ("alice.ng", "ff80a1", "Alice Ng"),
            ("bob.lee", "ff80b2", "Bob Lee"),
            ("carol", "ff80c3", "Carol"),
        ] {
            self.users
                .insert(username.into(), (key.into(), name.into()));
        }
        let names = |users: &[&str]| users.iter().map(ToString::to_string).collect::<Vec<_>>();
        self.groups.insert(
            "confluence-users".into(),
            names(&["alice.ng", "bob.lee", "carol"]),
        );
        self.groups
            .insert("docs-team".into(), names(&["alice.ng", "bob.lee"]));
        self.groups.insert("docs-readers".into(), names(&["carol"]));
        let grant = |who: &str, target: &str, operation: &str| {
            (who.to_string(), target.to_string(), operation.to_string())
        };
        self.grants.insert(
            "DOCS".into(),
            vec![
                grant("group/confluence-users", "space", "read"),
                grant("group/docs-team", "space", "read"),
                grant("group/docs-team", "page", "create"),
                grant("group/docs-team", "comment", "create"),
                grant("user/ff80a1", "space", "administer"),
                grant("anonymous", "space", "read"),
            ],
        );
        self.grants.insert(
            "ENG".into(),
            vec![grant("group/confluence-users", "space", "read")],
        );
        self.grants.insert(
            "OPS".into(),
            vec![grant("group/confluence-users", "space", "read")],
        );
    }

    fn move_tree(&mut self, id: &str, target: &str, position: &str) {
        let space = self.pages[target].space.clone();
        let parent = match position {
            "append" => Some(target.to_string()),
            _ => self.pages[target].parent.clone(),
        };
        for moved in self.subtree(id) {
            if let Some(page) = self.pages.get_mut(&moved) {
                page.space.clone_from(&space);
            }
        }
        if let Some(page) = self.pages.get_mut(id) {
            page.parent = parent;
        }
    }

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
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per route reads as the server's routing table"
    )]
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let authed = req
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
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
        // A probe names a page or target that cannot exist, so it writes nothing (SPEC-0003#s36)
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
                &world.groups.keys().map(|g| json!({ "type": "group", "name": g })).collect::<Vec<_>>(),
            )),
            ("GET", ["rest", "api", "group", group]) => {
                if world.groups.contains_key(*group) {
                    ok(json!({ "type": "group", "name": group }))
                } else {
                    error(404, &format!("No group with name : {group}"))
                }
            }
            // A group that does not exist has no members, not a 404 (SPEC-0003#s34)
            ("GET", ["rest", "api", "group", group, "member"]) => ok(listing(
                &world.groups.get(*group).into_iter().flatten().map(|u| world.user(u)).collect::<Vec<_>>(),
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
                // Data Center 9.1 names a user by userKey alone (SPEC-0003#s34)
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
                ok(listing(&spaces))
            }
            ("GET", ["rest", "api", "space", key]) => {
                if world.spaces.contains_key(*key) {
                    ok(world.space(key))
                } else {
                    error(404, &format!("No space with key : {key}"))
                }
            }
            // Data Center 9.5 checks the permission, then the key, then the name (SPEC-0003#s35)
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
                world.grants.insert(
                    key.clone(),
                    vec![("group/confluence-users".into(), "space".into(), "read".into())],
                );
                // The answer names the home page only as a link to it (SPEC-0003#s35)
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
                ok(listing(&ids.iter().map(|id| world.content(id, false)).collect::<Vec<_>>()))
            }
            ("GET", ["rest", "api", "content", id]) => match world.pages.get(*id) {
                Some(_) => ok(world.content(id, true)),
                None => error(404, &format!("No content found with id: {id}")),
            },
            ("GET", ["rest", "api", "content", _, "child", _] | ["rest", "api", "search"]) => {
                ok(listing(&[]))
            }
            ("GET", ["rest", "api", "content", _, "restriction", "byOperation"]) => ok(json!({})),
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
                // The new parent goes by title, and the move ends after the answer (SPEC-0003#s36)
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
                    if let Some(pending) = world.tasks.get_mut(*task) {
                        pending.3 = left - 1;
                    }
                    return ok(json!({ "percentageComplete": 50, "successful": true }));
                }
                if world.pages[&id].space != world.pages[&target].space
                    || world.pages[&id].parent.as_deref() != Some(target.as_str())
                {
                    world.move_tree(&id, &target, &position);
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
                world.move_tree(&id, &target, position);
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
                let wanted = page.version + 1;
                if sent["version"]["number"] != json!(wanted) {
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

fn parse_form(body: &[u8]) -> BTreeMap<String, String> {
    let body = String::from_utf8_lossy(body);
    reqwest::Url::parse(&format!("http://form.example.test/?{body}"))
        .map(|url| url.query_pairs().into_owned().collect())
        .unwrap_or_default()
}

pub async fn start_stateful_server() -> (MockServer, Confluence) {
    let server = MockServer::start().await;
    let confluence = Confluence::new();
    Mock::given(any())
        .respond_with(confluence.clone())
        .mount(&server)
        .await;
    (server, confluence)
}
