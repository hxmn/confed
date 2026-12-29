use crate::failure::{Failure, Result};
use crate::invocation::{confed_authed, run};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Output;
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

pub const SPACE: &str = "DOCS";
pub const ROOT_PAGE: &str = "1001";
pub const CHILD_PAGE: &str = "1002";
pub const ROOT_FILE: &str = "Team Handbook.md";
pub const CHILD_FILE: &str = "Team Handbook/Onboarding.md";

pub async fn start_dc_server() -> MockServer {
    let server = MockServer::start().await;
    mount_whoami(
        &server,
        200,
        json!({
            "type": "known",
            "username": "tester",
            "userKey": "ff8081",
            "displayName": "Test User",
            "email": "tester@corp.example",
        }),
    )
    .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/space"))
        .and(query_param("spaceKey", SPACE))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": 500, "key": SPACE, "name": "Documentation", "type": "global",
                "homepage": { "id": ROOT_PAGE, "type": "page", "title": "Team Handbook" }
            }],
            "size": 1, "start": 0, "limit": 1, "_links": {}
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path_regex(r"^/rest/api/content/[0-9]+/label$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [], "start": 0, "limit": 200, "size": 0, "_links": {}
        })))
        .with_priority(10)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/rest/api/content"))
        .and(query_param("spaceKey", SPACE))
        .and(query_param("type", "page"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                summary(ROOT_PAGE, "Team Handbook", None, 3),
                summary(CHILD_PAGE, "Onboarding", Some(ROOT_PAGE), 1),
            ],
            "start": 0, "limit": 100, "size": 2, "_links": {}
        })))
        .mount(&server)
        .await;

    mount_page(
        &server,
        ROOT_PAGE,
        "Team Handbook",
        None,
        3,
        "<p>Welcome to the team.</p>",
    )
    .await;
    mount_page(
        &server,
        CHILD_PAGE,
        "Onboarding",
        Some(ROOT_PAGE),
        1,
        "<p>First week checklist.</p>",
    )
    .await;

    for id in [ROOT_PAGE, CHILD_PAGE] {
        mount_empty_collection(&server, &format!("/rest/api/content/{id}/child/attachment")).await;
        mount_empty_collection(&server, &format!("/rest/api/content/{id}/child/comment")).await;
    }

    Mock::given(method("GET"))
        .and(path("/rest/api/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                search_hit(CHILD_PAGE, "Onboarding", 1, "2026-08-30T09:00:00Z"),
                search_hit(ROOT_PAGE, "Team Handbook", 3, "2026-08-01T00:00:00Z"),
            ],
            "start": 0, "limit": 25, "size": 2, "_links": {}
        })))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path(format!("/rest/api/content/{ROOT_PAGE}")))
        .respond_with(|req: &Request| {
            let sent: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            ResponseTemplate::new(200).set_body_json(json!({
                "id": ROOT_PAGE,
                "type": "page",
                "status": "current",
                "title": sent["title"],
                "space": { "key": SPACE },
                "version": { "number": sent["version"]["number"] },
                "body": { "storage": { "value": sent["body"]["storage"]["value"] } }
            }))
        })
        .mount(&server)
        .await;

    server
}

pub fn summary(id: &str, title: &str, parent: Option<&str>, version: u32) -> Value {
    json!({
        "id": id,
        "type": "page",
        "status": "current",
        "title": title,
        "space": { "id": 500, "key": SPACE, "name": "Documentation" },
        "version": {
            "number": version,
            "when": "2026-08-01T00:00:00Z",
            "by": { "displayName": "Alice Ng" }
        },
        "ancestors": parent.map(|p| json!([{ "id": p, "type": "page" }])).unwrap_or(json!([])),
        "metadata": { "labels": { "results": [] } },
        "history": { "createdDate": "2026-01-01T00:00:00Z" }
    })
}

fn search_hit(id: &str, title: &str, version: u32, when: &str) -> Value {
    json!({
        "content": {
            "id": id,
            "type": "page",
            "status": "current",
            "title": title,
            "space": { "id": 500, "key": SPACE, "name": "Documentation" },
            "version": { "number": version, "when": when, "by": { "displayName": "Alice Ng" } }
        },
        "title": title,
        "url": format!("/pages/viewpage.action?pageId={id}"),
        "lastModified": when
    })
}

pub async fn mount_page(
    server: &MockServer,
    id: &str,
    title: &str,
    parent: Option<&str>,
    version: u32,
    body: &str,
) {
    let mut page = summary(id, title, parent, version);
    page["body"] = json!({ "storage": { "value": body, "representation": "storage" } });
    Mock::given(method("GET"))
        .and(path(format!("/rest/api/content/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(page))
        .mount(server)
        .await;
}

pub async fn mount_empty_collection(server: &MockServer, route: &str) {
    Mock::given(method("GET"))
        .and(path(route.to_string()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [], "start": 0, "limit": 100, "size": 0, "_links": {}
        })))
        .mount(server)
        .await;
}

pub async fn mount_whoami(server: &MockServer, status: u16, body: Value) {
    Mock::given(method("GET"))
        .and(path("/rest/api/user/current"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

pub fn init(dir: &Path, server: &MockServer) -> Result<Output> {
    run(confed_authed(
        dir,
        &[
            "init",
            "--json",
            "--base-url",
            &server.uri(),
            "--flavor",
            "dc",
            "--space",
            SPACE,
            "--credential-store",
            "sqlite",
        ],
    ))
}

pub async fn mutations(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| matches!(r.method.as_str(), "POST" | "PUT" | "DELETE" | "PATCH"))
        .map(|r| format!("{} {}", r.method.as_str(), r.url.path()))
        .collect()
}

pub async fn last_body(server: &MockServer, http_method: &str) -> Result<Value> {
    let requests = server.received_requests().await.unwrap_or_default();
    let request = requests
        .iter()
        .rev()
        .find(|r| r.method.as_str() == http_method)
        .ok_or_else(|| Failure::new(format!("no {http_method} request was made")))?;
    Ok(serde_json::from_slice(&request.body)?)
}
