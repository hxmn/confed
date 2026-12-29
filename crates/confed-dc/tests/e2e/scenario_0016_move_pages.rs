use crate::instance::client;
use confed_api::{ApiError, ConfluenceClient, MovePosition, PageId, Position, Probe};
use serde_json::json;
use wiremock::matchers::{body_json, body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

#[tokio::test]
async fn moving_a_page_re_parents_it_with_a_version_bump() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/1001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "1001", "type": "page", "title": "Onboarding", "version": { "number": 7 }
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/1001"))
        .and(body_json(json!({
            "id": "1001", "type": "page", "title": "Onboarding",
            "ancestors": [{ "id": "900" }],
            "version": { "number": 8, "message": "moved by confed" }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "1001" })))
        .expect(1)
        .mount(&server)
        .await;

    client(&server)
        .unwrap()
        .move_page(&PageId::new("1001"), &PageId::new("900"), Position::Append)
        .await
        .unwrap();
}

#[tokio::test]
async fn sibling_ordering_uses_the_move_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/1001/move/before/2002"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "pageId": "1001" })))
        .expect(1)
        .mount(&server)
        .await;

    client(&server)
        .unwrap()
        .move_page(
            &PageId::new("1001"),
            &PageId::new("900"),
            Position::Before(2002),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_move_to_another_space_uses_the_move_endpoint_for_every_position() {
    let server = MockServer::start().await;
    for position in ["append", "before", "after"] {
        Mock::given(method("PUT"))
            .and(path(format!(
                "/confluence/rest/api/content/1002/move/{position}/2002"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "pageId": "1002" })))
            .expect(1)
            .mount(&server)
            .await;
    }
    let c = client(&server).unwrap();
    for position in [
        MovePosition::Append,
        MovePosition::Before,
        MovePosition::After,
    ] {
        c.move_page_to(&PageId::new("1002"), position, &PageId::new("2002"))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_refused_move_keeps_its_meaning() {
    for (status, check) in [
        (
            403,
            (|e: &ApiError| matches!(e, ApiError::Forbidden(m) if m.contains("403")))
                as fn(&ApiError) -> bool,
        ),
        (404, |e: &ApiError| matches!(e, ApiError::NotFound(_))),
        (409, |e: &ApiError| matches!(e, ApiError::Conflict(_))),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/confluence/rest/api/content/1002/move/append/2002"))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({
                "statusCode": status, "message": "refused"
            })))
            .mount(&server)
            .await;
        let err = client(&server)
            .unwrap()
            .move_page_to(
                &PageId::new("1002"),
                MovePosition::Append,
                &PageId::new("2002"),
            )
            .await
            .unwrap_err();
        assert!(check(&err), "{status}: {err:?}");
    }
}

#[tokio::test]
async fn the_move_probe_names_no_real_page_in_a_write() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/0/move/append/0"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "statusCode": 404, "message": "No content found with id: ContentId{id=0}"
        })))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(
        client(&server)
            .unwrap()
            .probe_move(&PageId::new("1001"))
            .await
            .unwrap(),
        Probe::Available
    );

    let no_route = || {
        ResponseTemplate::new(404).set_body_json(json!({
            "statusCode": 404,
            "message": "null for uri: https://wiki.example.test/rest/api/content/1001/move/append/0"
        }))
    };
    let gate_passes = MockServer::start().await;
    Mock::given(method("PUT"))
        .respond_with(no_route())
        .mount(&gate_passes)
        .await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .and(header("X-Atlassian-Token", "no-check"))
        .and(body_string_contains("pageId=0"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>Page not found</html>"))
        .expect(1)
        .mount(&gate_passes)
        .await;
    assert_eq!(
        client(&gate_passes)
            .unwrap()
            .probe_move(&PageId::new("1001"))
            .await
            .unwrap(),
        Probe::WebAction
    );

    let refused = MockServer::start().await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(405))
        .mount(&refused)
        .await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .respond_with(ResponseTemplate::new(403).set_body_string(
            "<html><title>Session Expired</title>XSRF Security Token Missing</html>",
        ))
        .mount(&refused)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/pages/viewpage.action"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html></html>"))
        .mount(&refused)
        .await;
    assert_eq!(
        client(&refused)
            .unwrap()
            .probe_move(&PageId::new("1001"))
            .await
            .unwrap(),
        Probe::WebActionRefused
    );

    let neither = MockServer::start().await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(405))
        .mount(&neither)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(404).set_body_string(
            "There is no Action mapped for namespace [/pages] and action name [movepage]",
        ))
        .mount(&neither)
        .await;
    assert_eq!(
        client(&neither)
            .unwrap()
            .probe_move(&PageId::new("1001"))
            .await
            .unwrap(),
        Probe::Unavailable
    );
}

#[tokio::test]
async fn a_web_action_that_refuses_even_the_sessions_token_is_exit_9() {
    let server = start_without_rest_move().await;
    mount_page_view(&server).await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .respond_with(ResponseTemplate::new(403).set_body_string(
            "<html><title>Session Expired</title>a required security token was not present</html>",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let err = client(&server)
        .unwrap()
        .move_page_to(
            &PageId::new("1002"),
            MovePosition::Append,
            &PageId::new("2002"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ApiError::Unsupported { operation, .. } if operation.contains("XSRF")),
        "{err:?}"
    );
}

async fn start_without_rest_move() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/confluence/rest/api/content/1002/move/append/2002"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "statusCode": 404,
            "message": "null for uri: https://wiki.example.test/rest/api/content/1002/move/append/2002"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/content/2002"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "2002", "type": "page", "title": "Runbooks & Checklists",
            "space": { "key": "ENG", "name": "Engineering" }
        })))
        .mount(&server)
        .await;
    server
}

async fn mount_page_view(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/confluence/pages/viewpage.action"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Set-Cookie", "JSESSIONID=9000000abc; Path=/; HttpOnly")
                .set_body_string(
                    r#"<html><head><meta name="ajs-atl-token" content="9000000def"></head></html>"#,
                ),
        )
        .mount(server)
        .await;
}

#[tokio::test]
async fn without_the_rest_endpoint_data_center_moves_through_the_web_action() {
    let server = start_without_rest_move().await;
    mount_page_view(&server).await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .and(header("X-Requested-With", "XMLHttpRequest"))
        .and(header("cookie", "JSESSIONID=9000000abc"))
        .and(body_string_contains("pageId=1002"))
        .and(body_string_contains("spaceKey=ENG"))
        .and(body_string_contains("targetTitle=Runbooks+%26+Checklists"))
        .and(body_string_contains("position=append"))
        .and(body_string_contains("mode=ASYNC"))
        .and(body_string_contains("atl_token=9000000def"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "complete": false, "status": "Starting", "longTaskId": "9000000t1"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let polls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counter = polls.clone();
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/longtask/9000000t1"))
        .respond_with(move |_: &Request| {
            let n = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let body = if n < 2 {
                json!({ "percentageComplete": 30, "successful": true })
            } else {
                json!({ "percentageComplete": 100, "successful": true })
            };
            ResponseTemplate::new(200).set_body_json(body)
        })
        .mount(&server)
        .await;
    client(&server)
        .unwrap()
        .move_page_to(
            &PageId::new("1002"),
            MovePosition::Append,
            &PageId::new("2002"),
        )
        .await
        .unwrap();
    assert_eq!(
        polls.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "followed to the end"
    );
    let sent = server.received_requests().await.unwrap();
    let form = sent.iter().find(|r| r.method.as_str() == "POST").unwrap();
    assert!(
        !String::from_utf8_lossy(&form.body).contains("targetId"),
        "as the browser: by title"
    );
}

#[tokio::test]
async fn a_move_task_that_fails_is_an_error_with_its_reason() {
    let server = start_without_rest_move().await;
    mount_page_view(&server).await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "complete": false, "longTaskId": "9000000t2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/longtask/9000000t2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "percentageComplete": 100, "successful": false,
            "messages": [{ "translation": "A page with this title already exists" }]
        })))
        .mount(&server)
        .await;
    let err = client(&server)
        .unwrap()
        .move_page_to(
            &PageId::new("1002"),
            MovePosition::Append,
            &PageId::new("2002"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ApiError::Server { body, .. } if body.contains("already exists")),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_web_action_that_lands_on_the_login_page_or_is_missing_is_said_plainly() {
    let server = start_without_rest_move().await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", "/confluence/login.action?os_destination=x"),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/login.action"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>Log in</html>"))
        .mount(&server)
        .await;
    let err = client(&server)
        .unwrap()
        .move_page_to(
            &PageId::new("1002"),
            MovePosition::Append,
            &PageId::new("2002"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ApiError::Auth(m) if m.contains("login page")),
        "{err:?}"
    );

    let missing = start_without_rest_move().await;
    Mock::given(method("POST"))
        .and(path("/confluence/pages/movepage.action"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&missing)
        .await;
    let err = client(&missing)
        .unwrap()
        .move_page_to(
            &PageId::new("1002"),
            MovePosition::Append,
            &PageId::new("2002"),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Unsupported { .. }), "{err:?}");
}
