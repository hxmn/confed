use confed_api::{ApiError, ApiResult, Auth, ConfluenceClient, Http, NewSpace, Secret, SpaceId};
use confed_cloud::CloudClient;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Site {
    pub base_url: String,
    user: String,
    token: String,
}

pub fn from_env() -> Option<Site> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    if let (Some(url), Some(user), Some(token)) = (
        var("CONFED_LIVE_CLOUD_URL"),
        var("CONFED_LIVE_CLOUD_USER"),
        var("CONFED_LIVE_CLOUD_TOKEN"),
    ) {
        Some(Site {
            base_url: url.trim_end_matches('/').to_string(),
            user,
            token,
        })
    } else {
        eprintln!(
            "skipped: set CONFED_LIVE_CLOUD_URL, CONFED_LIVE_CLOUD_USER and \
             CONFED_LIVE_CLOUD_TOKEN to run the live Cloud tests (docs/scenarios/SCENARIO-0001-live-cloud.md)"
        );
        None
    }
}

pub fn auth(site: &Site, token: &str) -> Auth {
    Auth::Basic {
        user: site.user.clone(),
        secret: Secret::new(token),
    }
}

pub fn client(site: &Site) -> ApiResult<CloudClient> {
    CloudClient::new(&site.base_url, auth(site, &site.token), 4)
}

pub fn plain_http(site: &Site) -> ApiResult<Http> {
    Http::new(&site.base_url, auth(site, &site.token), 1)
}

pub struct TestSpace {
    pub space: SpaceId,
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
        let done = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            Ok::<_, std::io::Error>(runtime.block_on(async move {
                plain_http(&site)?
                    .delete(&format!("rest/api/space/{key}"))
                    .await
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

pub fn new_space_key() -> String {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("CFT{}", stamp % 100_000_000)
}

pub async fn make_space(site: &Site, c: &CloudClient, key: &str) -> ApiResult<TestSpace> {
    let made = c
        .create_space(&NewSpace {
            key: key.to_string(),
            name: format!("confed live test {key}"),
            description: Some("Made by the confed test suite; deleted when the test ends.".into()),
            private: false,
        })
        .await?;
    Ok(TestSpace {
        space: made.id,
        base_url: site.base_url.clone(),
        user: site.user.clone(),
        token: site.token.clone(),
    })
}
