use crate::instance::client;
use confed_api::{AdminClient, PrincipalKind, SpaceOperation, Subject};
use serde_json::json;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn space_permissions_name_groups_users_and_anonymous() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/space/DOCS/permissions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "operation": { "targetType": "space", "operationKey": "read" },
              "subject": { "type": "group", "name": "writers" }, "spaceKey": "DOCS", "spaceId": 1001 },
            { "operation": { "targetType": "page", "operationKey": "create" },
              "subject": { "type": "user", "userKey": "ff80a1" }, "spaceKey": "DOCS", "spaceId": 1001 },
            { "operation": { "targetType": "space", "operationKey": "read" },
              "spaceKey": "DOCS", "spaceId": 1001 }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user"))
        .and(query_param("key", "ff80a1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "alice.ng", "userKey": "ff80a1", "displayName": "Alice Ng"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let perms = client(&server)
        .unwrap()
        .space_permissions("DOCS")
        .await
        .unwrap();
    assert_eq!(perms.len(), 3);
    assert_eq!(perms[0].principal.kind, PrincipalKind::Group);
    assert_eq!(perms[0].principal.name.as_deref(), Some("writers"));
    assert_eq!(perms[1].principal.name.as_deref(), Some("Alice Ng"));
    assert_eq!(perms[1].principal.username.as_deref(), Some("alice.ng"));
    assert_eq!(perms[1].principal.id.as_deref(), Some("ff80a1"));
    assert_eq!(perms[1].operation.to_string(), "page:create");
    assert_eq!(perms[2].principal.kind, PrincipalKind::Anonymous);
}

#[tokio::test]
async fn granting_to_a_user_puts_by_their_userkey() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/user"))
        .and(query_param("username", "alice.ng"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "alice.ng", "userKey": "ff80a1", "displayName": "Alice Ng"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(
            "/confluence/rest/api/space/DOCS/permissions/user/ff80a1/grant",
        ))
        .and(body_json(json!([
            { "targetType": "space", "operationKey": "read" },
            { "targetType": "page", "operationKey": "create" }
        ])))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(
            "/confluence/rest/api/space/DOCS/permissions/anonymous/revoke",
        ))
        .and(body_json(
            json!([{ "targetType": "space", "operationKey": "read" }]),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    let ops = [
        SpaceOperation::new("space", "read"),
        SpaceOperation::new("page", "create"),
    ];
    c.grant_space_permissions("DOCS", &Subject::User("alice.ng".into()), &ops)
        .await
        .unwrap();
    c.revoke_space_permissions("DOCS", &Subject::Anonymous, &ops[..1])
        .await
        .unwrap();
}
