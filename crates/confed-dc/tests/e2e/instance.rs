use confed_api::{ApiResult, Auth, Http, RetryPolicy, Secret};
use confed_dc::DcClient;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub fn client_with(server: &MockServer, auth: Auth) -> ApiResult<DcClient> {
    let base = format!("{}/confluence", server.uri());
    let http = Http::new(&base, auth, 8)?.with_policy(RetryPolicy::immediate());
    Ok(DcClient::new(&base, Auth::None, 8)?.with_http(http))
}

pub fn client(server: &MockServer) -> ApiResult<DcClient> {
    client_with(server, Auth::Bearer(Secret::new("pat-token")))
}

pub async fn mount_manifest(server: &MockServer, version: &str) {
    Mock::given(method("GET"))
        .and(path("/confluence/rest/applinks/1.0/manifest"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            "<manifest><id>abc</id><name>Confluence</name><typeId>confluence</typeId>\
             <version>{version}</version><buildNumber>10000</buildNumber></manifest>"
        )))
        .mount(server)
        .await;
}
