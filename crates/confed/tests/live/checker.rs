use crate::failure::{Failure, Result};
use crate::site::Site;
use reqwest::Method;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

static NOTICES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static REQUESTS: AtomicUsize = AtomicUsize::new(0);

pub fn report() {
    eprintln!("checker requests: {}", REQUESTS.load(Ordering::Relaxed));
    let notices = NOTICES.lock().unwrap_or_else(PoisonError::into_inner);
    for notice in notices.iter() {
        eprintln!("notice: {notice}");
    }
}

// Plain HTTP, so a bug confed both writes and reads back cannot pass (ADR-0021#d174)
pub struct Raw {
    site: Site,
    http: reqwest::Client,
}

impl Raw {
    pub fn new(site: &Site) -> Result<Self> {
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(confed_api::http::tls_config())
            .build()?;
        Ok(Self {
            site: site.clone(),
            http,
        })
    }

    async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<(u16, Value)> {
        let url = format!("{}/{}", self.site.base_url, path.trim_start_matches('/'));
        let mut request = self
            .http
            .request(method.clone(), &url)
            .basic_auth(&self.site.user, Some(&self.site.token))
            .header("Accept", "application/json")
            .header("X-Atlassian-Token", "no-check");
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|e| Failure::new(format!("{method} {path}: {e}")))?;
        REQUESTS.fetch_add(1, Ordering::Relaxed);
        let route = path.split('?').next().unwrap_or(path);
        for header in ["deprecation", "sunset", "warning"] {
            if let Some(value) = response.headers().get(header).and_then(|v| v.to_str().ok()) {
                let notice = format!("{method} {route}: {header}: {value}");
                let mut notices = NOTICES.lock().unwrap_or_else(PoisonError::into_inner);
                if !notices.contains(&notice) {
                    notices.push(notice);
                }
            }
        }
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        let answer = serde_json::from_str(&text).unwrap_or(Value::String(text));
        Ok((status, answer))
    }

    pub async fn get(&self, path: &str) -> Result<(u16, Value)> {
        self.send(Method::GET, path, None).await
    }

    pub async fn delete(&self, path: &str) -> Result<(u16, Value)> {
        self.send(Method::DELETE, path, None).await
    }

    pub async fn post(&self, path: &str, body: Value) -> Result<(u16, Value)> {
        self.send(Method::POST, path, Some(body)).await
    }

    pub async fn put(&self, path: &str, body: Value) -> Result<(u16, Value)> {
        self.send(Method::PUT, path, Some(body)).await
    }

    pub async fn read(&self, path: &str) -> Result<Value> {
        match self.get(path).await? {
            (200, body) => Ok(body),
            (status, body) => Err(Failure::new(format!("GET {path}: {status} {body}"))),
        }
    }

    pub async fn read_space_id(&self, key: &str) -> Result<String> {
        let found = self.read(&format!("api/v2/spaces?keys={key}")).await?;
        Ok(id_text(&found["results"][0]["id"]))
    }

    pub async fn read_page(&self, id: &str) -> Result<Value> {
        self.read(&format!("api/v2/pages/{id}?body-format=storage"))
            .await
    }

    pub async fn read_storage(&self, id: &str) -> Result<String> {
        let page = self.read_page(id).await?;
        let storage = page["body"]["storage"]["value"].as_str();
        Ok(storage.unwrap_or_default().to_string())
    }

    pub async fn read_page_adf(&self, id: &str) -> Result<Value> {
        let page = self
            .read(&format!("api/v2/pages/{id}?body-format=atlas_doc_format"))
            .await?;
        let text = page["body"]["atlas_doc_format"]["value"]
            .as_str()
            .unwrap_or("null");
        Ok(serde_json::from_str(text).unwrap_or(Value::Null))
    }

    pub async fn read_version(&self, id: &str) -> Result<u64> {
        let page = self.read(&format!("api/v2/pages/{id}")).await?;
        Ok(page["version"]["number"].as_u64().unwrap_or(0))
    }

    pub async fn read_account_id(&self) -> Result<String> {
        let me = self.read("rest/api/user/current").await?;
        Ok(me["accountId"].as_str().unwrap_or_default().to_string())
    }

    pub async fn find_page(&self, space_id: &str, title: &str) -> Result<Option<Value>> {
        let path = format!("api/v2/spaces/{space_id}/pages?title={}", encode(title));
        Ok(self.read(&path).await?["results"].get(0).cloned())
    }

    pub async fn create_page(
        &self,
        space_id: &str,
        parent: Option<&str>,
        title: &str,
        representation: &str,
        value: &str,
    ) -> Result<String> {
        let mut body = json!({
            "spaceId": space_id,
            "status": "current",
            "title": title,
            "body": { "representation": representation, "value": value },
        });
        if let Some(parent) = parent {
            body["parentId"] = json!(parent);
        }
        let (status, made) = self.post("api/v2/pages", body).await?;
        match made["id"].as_str() {
            Some(id) if status < 300 => Ok(id.to_string()),
            _ => Err(Failure::new(format!("creating {title}: {status} {made}"))),
        }
    }

    pub async fn update_page(
        &self,
        id: &str,
        title: &str,
        representation: &str,
        value: &str,
    ) -> Result {
        let page = self.read_page(id).await?;
        let Some(version) = page["version"]["number"].as_u64() else {
            return Err(Failure::new(format!("page {id} has no version: {page}")));
        };
        let (status, body) = self
            .put(
                &format!("api/v2/pages/{id}"),
                json!({
                    "id": id,
                    "status": "current",
                    "title": title,
                    "body": { "representation": representation, "value": value },
                    "version": { "number": version + 1, "message": "edited by the live test" },
                }),
            )
            .await?;
        if status < 300 {
            return Ok(());
        }
        Err(Failure::new(format!("updating {id}: {status} {body}")))
    }

    pub async fn wait_space_gone(&self, key: &str) -> Result<bool> {
        for _ in 0..30 {
            // The v2 listing shows a deleted space for minutes, v1 does not (SPEC-0002#s50)
            if self.get(&format!("rest/api/space/{key}")).await?.0 == 404 {
                return Ok(true);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Ok(false)
    }
}

pub fn next_page(page: &Value) -> Option<String> {
    let next = page["_links"]["next"].as_str()?;
    // The link starts at the site's root, so it repeats the base URL's /wiki (SPEC-0002#s51)
    Some(next.trim_start_matches("/wiki/").to_string())
}

pub fn id_text(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_string)
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}
