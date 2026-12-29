use crate::instance::{client, mount_manifest};
use confed_api::{AdminClient, ApiError, ConfluenceClient, NewUser, Secret};
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn people_are_found_by_name_with_their_userkey() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/search"))
        .and(query_param(
            "cql",
            "type = user and user.fullname ~ \"Danny\"",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "user": {
                "type": "known", "username": "kimball", "userKey": "8a8b81",
                "displayName": "Kimball Danny"
            } }],
            "size": 1, "_links": {}
        })))
        .mount(&server)
        .await;
    let people = client(&server)
        .unwrap()
        .search_users("Danny", 10)
        .await
        .unwrap();
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].user_key.as_deref(), Some("8a8b81"));
    assert_eq!(people[0].display_name, "Kimball Danny");
}

#[tokio::test]
async fn creating_a_user_sends_the_documented_body_and_returns_the_key() {
    let server = MockServer::start().await;
    mount_manifest(&server, "9.5.4").await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/admin/user"))
        .and(body_json(json!({
            "userName": "alice.ng", "fullName": "Alice Ng", "email": "alice@example.com",
            "notifyViaEmail": false, "password": "s3cret-Pass"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "userKey": "ff80a1" })))
        .expect(1)
        .mount(&server)
        .await;

    let created = client(&server)
        .unwrap()
        .create_user(&NewUser {
            username: "alice.ng".into(),
            full_name: "Alice Ng".into(),
            email: "alice@example.com".into(),
            password: Some(Secret::new("s3cret-Pass")),
            notify: false,
        })
        .await
        .unwrap();
    assert_eq!(created.user_key.as_deref(), Some("ff80a1"));
    assert_eq!(created.username.as_deref(), Some("alice.ng"));
}

#[tokio::test]
async fn deleting_a_user_follows_the_background_task() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/confluence/rest/api/admin/user/bob.lee"))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({ "id": "77" })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/longtask/77"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "successful": true, "percentageComplete": 100 })),
        )
        .expect(1)
        .mount(&server)
        .await;

    client(&server)
        .unwrap()
        .delete_user("bob.lee")
        .await
        .unwrap();
}

#[tokio::test]
async fn an_older_server_is_refused_before_anything_is_sent() {
    let server = MockServer::start().await;
    mount_manifest(&server, "8.2.1").await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/admin/group"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    let err = c.create_group("writers").await.unwrap_err();
    assert!(matches!(err, ApiError::Unsupported { .. }), "{err}");
    assert!(
        err.to_string().contains("needs Data Center 8.4 or later"),
        "{err}"
    );

    let server = MockServer::start().await;
    mount_manifest(&server, "9.0.1").await;
    let err = client(&server)
        .unwrap()
        .space_permissions("DOCS")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("9.1 or later"), "{err}");
}

#[tokio::test]
async fn a_group_is_created_with_its_entity_type() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/confluence/rest/api/admin/group"))
        .and(body_json(json!({ "type": "group", "name": "writers" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "name": "writers" })))
        .expect(1)
        .mount(&server)
        .await;

    let group = client(&server)
        .unwrap()
        .create_group("writers")
        .await
        .unwrap();
    assert_eq!(group.name, "writers");
}

#[tokio::test]
async fn members_of_a_missing_group_are_not_found_and_of_an_empty_one_are_none() {
    let server = MockServer::start().await;
    let no_members = json!({ "results": [], "start": 0, "limit": 100, "size": 0, "_links": {} });
    for name in ["nobody", "empty"] {
        Mock::given(method("GET"))
            .and(path(format!("/confluence/rest/api/group/{name}/member")))
            .respond_with(ResponseTemplate::new(200).set_body_json(no_members.clone()))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/group/nobody"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "no group" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/group/empty"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "name": "empty", "type": "group" })),
        )
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    let err = c.group_members("nobody", None).await.unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "{err}");
    assert!(err.to_string().contains("nobody"), "{err}");
    assert!(c.group_members("empty", None).await.unwrap().is_empty());
}

#[tokio::test]
async fn group_membership_goes_through_the_user_group_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(
            "/confluence/rest/api/user/alice.ng/group/tech%20writers",
        ))
        .and(header("X-Atlassian-Token", "no-check"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(
            "/confluence/rest/api/user/alice.ng/group/tech%20writers",
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/confluence/rest/api/group/tech%20writers/member"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "type": "known", "username": "alice.ng", "userKey": "ff80a1",
                          "displayName": "Alice Ng" }],
            "start": 0, "limit": 100, "size": 1, "_links": {}
        })))
        .mount(&server)
        .await;

    let c = client(&server).unwrap();
    c.add_group_member("tech writers", "alice.ng")
        .await
        .unwrap();
    c.remove_group_member("tech writers", "alice.ng")
        .await
        .unwrap();
    let members = c.group_members("tech writers", None).await.unwrap();
    assert_eq!(members[0].display_name, "Alice Ng");
}
