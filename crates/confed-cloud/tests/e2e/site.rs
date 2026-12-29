use confed_api::{ApiResult, Auth, Http, RetryPolicy, Secret};
use confed_cloud::CloudClient;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub fn client(server: &MockServer) -> ApiResult<CloudClient> {
    let base = format!("{}/wiki", server.uri());
    let auth = Auth::Basic {
        user: "tester@example.com".into(),
        secret: Secret::new("token"),
    };
    let http = Http::new(&base, auth, 4)?.with_policy(RetryPolicy::immediate());
    Ok(CloudClient::new(&base, Auth::None, 4)?.with_http(http))
}

pub fn space_body() -> serde_json::Value {
    json!({ "results": [{ "id": "500", "key": "DOCS", "name": "Documentation", "type": "global",
                          "homepageId": "1000" }] })
}

pub async fn mount_space_lookup(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces/500"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "id": "500", "key": "DOCS", "name": "Documentation" })),
        )
        .mount(server)
        .await;
}
