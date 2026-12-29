//! The HTTP client both flavors are built on. It knows nothing of Confluence beyond the site's
//! address.

use crate::error::{ApiError, ApiResult};
use crate::secret::Secret;
use base64::Engine;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Semaphore;
use tracing::{debug, warn};
use url::Url;

/// The TLS setup of every client confed makes. It trusts the bundled Mozilla roots and the system's
/// certificate store, or the one that `SSL_CERT_FILE` or `SSL_CERT_DIR` names.
#[expect(deprecated, reason = "ADR-0021#d28: ring until the move to aws-lc-rs")]
#[expect(
    clippy::missing_panics_doc,
    reason = "ring supports the default versions"
)]
pub fn tls_config() -> rustls::ClientConfig {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let native = rustls_native_certs::load_native_certs();
    for e in &native.errors {
        debug!("system certificate store: {e}");
    }
    let (added, ignored) = roots.add_parsable_certificates(native.certs);
    debug!("system certificate store: {added} roots added, {ignored} unreadable");
    rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("ring supports rustls's default protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth()
}

/// The credential a client sends with its requests.
#[derive(Clone, Debug)]
pub enum Auth {
    /// An email and API token on Cloud, a username and password on Data Center.
    Basic {
        /// The email address or the username.
        user: String,
        /// The API token or the password.
        secret: Secret,
    },
    /// A personal access token on Data Center.
    Bearer(Secret),
    /// No credential, for public spaces and tests.
    None,
}

impl Auth {
    fn apply(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match self {
            // Built in strings that are wiped afterwards (ADR-0021#d29)
            Auth::Basic { user, secret } => {
                let raw = zeroize::Zeroizing::new(format!("{}:{}", user, secret.expose()));
                let encoded = zeroize::Zeroizing::new(
                    base64::engine::general_purpose::STANDARD.encode(&*raw),
                );
                rb.header(
                    reqwest::header::AUTHORIZATION,
                    sensitive(&zeroize::Zeroizing::new(format!("Basic {}", *encoded))),
                )
            }
            Auth::Bearer(secret) => rb.header(
                reqwest::header::AUTHORIZATION,
                sensitive(&zeroize::Zeroizing::new(format!(
                    "Bearer {}",
                    secret.expose()
                ))),
            ),
            Auth::None => rb,
        }
    }
}

fn sensitive(value: &zeroize::Zeroizing<String>) -> reqwest::header::HeaderValue {
    let mut header = reqwest::header::HeaderValue::from_str(value)
        .unwrap_or_else(|_| reqwest::header::HeaderValue::from_static(""));
    header.set_sensitive(true);
    header
}

/// How often a failed request is sent again, and how long to wait in between.
#[derive(Clone, Debug)]
pub struct RetryPolicy {
    /// How many times a request is sent in all, the first included.
    pub max_attempts: u32,
    /// The wait before the second attempt; each later wait is twice as long.
    pub base_delay: Duration,
    /// The longest wait between two attempts.
    pub max_delay: Duration,
    /// Whether each wait is a random part of its length, so that clients do not retry in step.
    pub jitter: bool,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 6,
            base_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(30),
            jitter: true,
        }
    }
}

impl RetryPolicy {
    /// Three attempts with next to no waiting, for tests.
    #[must_use]
    pub fn immediate() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
            jitter: false,
        }
    }

    fn delay_for(&self, attempt: u32) -> Duration {
        let exp = self.base_delay.saturating_mul(1u32 << attempt.min(10));
        let capped = exp.min(self.max_delay);
        if !self.jitter {
            return capped;
        }
        let nanos = u64::try_from(capped.as_nanos()).unwrap_or(u64::MAX).max(1);
        Duration::from_nanos(next_random() % nanos)
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

// Jitter needs no more than a xorshift, and no dependency (ADR-0021#d30)
fn next_random() -> u64 {
    static STATE: AtomicU64 = AtomicU64::new(0);
    let mut x = STATE.load(Ordering::Relaxed);
    if x == 0 {
        x = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0x2545_F491_4F6C_DD1D, |d| {
                d.as_secs() ^ u64::from(d.subsec_nanos()) | 1
            });
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    STATE.store(x, Ordering::Relaxed);
    x
}

const FIRST_RATE_LIMIT_GAP: Duration = Duration::from_millis(100);

#[derive(Debug)]
struct Pacer {
    min_interval: Duration,
    floor: Duration,
    last: Option<Instant>,
    hold_until: Option<Instant>,
}

impl Pacer {
    fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            floor: min_interval,
            last: None,
            hold_until: None,
        }
    }

    fn take(&mut self) -> Option<Duration> {
        let now = Instant::now();
        let mut at = match self.last {
            Some(prev) => prev + self.min_interval,
            None => now,
        };
        if let Some(hold) = self.hold_until {
            at = at.max(hold);
        }
        let at = at.max(now);
        self.last = Some(at);
        (at > now).then(|| at - now)
    }

    fn hold(&mut self, pause: Duration) {
        let until = Instant::now() + pause;
        self.hold_until = Some(self.hold_until.map_or(until, |h| h.max(until)));
    }

    // Doubling a gap of zero would leave it at zero (ADR-0021#d31)
    fn on_rate_limit(&mut self) {
        self.min_interval = (self.min_interval * 2)
            .max(FIRST_RATE_LIMIT_GAP)
            .min(Duration::from_secs(2));
    }

    fn on_success(&mut self) {
        if self.min_interval > self.floor {
            let tenth = self.min_interval.saturating_sub(self.floor) / 10;
            self.min_interval = self
                .min_interval
                .saturating_sub(tenth.max(Duration::from_millis(1)));
        }
    }
}

/// How long confed waits on the network before it gives a request up.
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    /// The limit for a whole API call, answer included.
    pub request: Duration,
    /// How long an upload or a download may go without moving a byte.
    pub stall: Duration,
    /// How long the server may take to answer an upload that is fully sent.
    pub after_upload: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            request: Duration::from_secs(120),
            stall: Duration::from_secs(120),
            after_upload: Duration::from_secs(600),
        }
    }
}

#[derive(Clone)]
enum Wait {
    Request,
    Download,
    Upload(Arc<UploadProgress>),
}

#[derive(Debug)]
struct UploadProgress {
    started: Instant,
    last: AtomicU64,
    sent: AtomicU64,
    len: u64,
}

impl UploadProgress {
    fn new(len: u64) -> Self {
        Self {
            started: Instant::now(),
            last: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            len,
        }
    }

    fn restart(&self) {
        self.sent.store(0, Ordering::Relaxed);
        self.touch();
    }

    fn touch(&self) {
        self.last
            .store(millis(self.started.elapsed()), Ordering::Relaxed);
    }

    fn advance(&self, bytes: usize) {
        self.sent.fetch_add(bytes as u64, Ordering::Relaxed);
        self.touch();
    }

    fn idle(&self) -> Duration {
        let last = Duration::from_millis(self.last.load(Ordering::Relaxed));
        self.started.elapsed().saturating_sub(last)
    }

    fn finished(&self) -> bool {
        self.sent.load(Ordering::Relaxed) >= self.len
    }
}

enum Unanswered {
    Http(reqwest::Error),
    Stalled(String),
}

/// A web page's answer, whatever its status, for the caller to judge.
#[derive(Clone, Debug)]
pub struct WebAnswer {
    /// The HTTP status.
    pub status: u16,
    /// Where the redirects ended.
    pub final_url: String,
    /// `name=value` of every cookie the answer set.
    pub cookies: Vec<String>,
    /// The page itself.
    pub body: String,
}

impl WebAnswer {
    /// Whether Confluence refused a form for want of a valid XSRF token.
    #[must_use]
    pub fn is_xsrf_refusal(&self) -> bool {
        let body = self.body.to_ascii_lowercase();
        self.status == 403
            && (body.contains("xsrf")
                || body.contains("security token")
                || body.contains("atl_token")
                || body.contains("session expired"))
    }

    /// Whether the request ended at the login page: the credential is not accepted here.
    #[must_use]
    pub fn is_login_page(&self) -> bool {
        self.final_url.contains("login.action")
    }
}

/// The HTTP client both flavors are built on. It sends the credential to one server only, retries
/// what is safe to repeat, and keeps to a request rate and a number of requests in flight.
///
/// # Errors
///
/// Every request can fail with [`ApiError::Url`] for a path that leaves the server,
/// [`ApiError::Network`] when no answer comes, and the error of [`ApiError::from_status`] for a
/// failure status. A request that reads JSON can also fail with [`ApiError::Decode`], or with
/// [`ApiError::Auth`] when a sign-in page answers instead.
#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
    base: Url,
    auth: Auth,
    policy: RetryPolicy,
    sem: Arc<Semaphore>,
    pacer: Arc<Mutex<Pacer>>,
    timeouts: Timeouts,
}

impl Http {
    /// A client for the site at `base_url`, with at most `concurrency` requests in flight.
    ///
    /// # Errors
    ///
    /// [`ApiError::Url`] when the address is malformed, or is a Cloud address without `https` or
    /// `/wiki`; the message says what to use.
    pub fn new(base_url: &str, auth: Auth, concurrency: usize) -> ApiResult<Self> {
        let normalized = if base_url.ends_with('/') {
            base_url.to_string()
        } else {
            format!("{base_url}/")
        };
        let base = Url::parse(&normalized)?;
        check_cloud_address(base_url, &base)?;
        // No deadline for the whole client: it would cut long transfers off (ADR-0021#d32)
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls_config())
            .user_agent(concat!("confed/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .tcp_keepalive(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            client,
            base,
            auth,
            policy: RetryPolicy::default(),
            sem: Arc::new(Semaphore::new(concurrency.max(1))),
            pacer: Arc::new(Mutex::new(Pacer::new(Duration::ZERO))),
            timeouts: Timeouts::default(),
        })
    }

    /// The same client with other time limits.
    #[must_use]
    pub fn with_timeouts(mut self, timeouts: Timeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    /// The same client drawing its request permits from `limit`, so that several clients, one per
    /// credential, share one ceiling.
    #[must_use]
    pub fn with_limit(mut self, limit: Arc<Semaphore>) -> Self {
        self.sem = limit;
        self
    }

    /// The semaphore that caps the requests in flight, to share with [`Self::with_limit`].
    #[must_use]
    pub fn limit(&self) -> Arc<Semaphore> {
        self.sem.clone()
    }

    /// The same client with another retry policy.
    #[must_use]
    pub fn with_policy(mut self, policy: RetryPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// The same client with at least `min_interval` between requests; zero for no pacing.
    #[must_use]
    pub fn with_pacing(self, min_interval: Duration) -> Self {
        *self.pacer() = Pacer::new(min_interval);
        self
    }

    /// The site's address, always with a trailing slash.
    #[must_use]
    pub fn base_url(&self) -> &Url {
        &self.base
    }

    /// The credential the client was made with.
    #[must_use]
    pub fn auth(&self) -> &Auth {
        &self.auth
    }

    /// The full address of a path on the site.
    ///
    /// # Errors
    ///
    /// [`ApiError::Url`] when the path is malformed, climbs out of its route, or names another
    /// server.
    pub fn url(&self, path: &str) -> ApiResult<Url> {
        // An id in a path must not name another endpoint (ADR-0021#d33)
        let route = path.split(['?', '#']).next().unwrap_or("");
        // `Url::join` also splits at `\` and drops tabs and line breaks (SPEC-0005#s6)
        if route.contains(|c: char| c == '\\' || c.is_control()) {
            return Err(ApiError::Url(format!(
                "{path:?}: a path with a backslash or a control character"
            )));
        }
        if route.split('/').any(|segment| {
            let segment = segment.to_ascii_lowercase().replace("%2e", ".");
            segment == "." || segment == ".."
        }) {
            return Err(ApiError::Url(format!(
                "{path}: a path with `.` or `..` segments"
            )));
        }
        let trimmed = path.trim_start_matches('/');
        let url = self.base.join(trimmed)?;
        if !self.same_origin(&url) {
            return Err(ApiError::Url(format!(
                "{url} is not on {}; confed sends its credentials nowhere else",
                origin_of(&self.base)
            )));
        }
        Ok(url)
    }

    /// Whether `url` is on the server the client was made for, the only one its credential may go
    /// to. An upgrade from `http` to `https` counts as the same server.
    #[must_use]
    pub fn same_origin(&self, url: &Url) -> bool {
        let base = &self.base;
        let host = |u: &Url| u.host_str().map(str::to_ascii_lowercase);
        if host(url) != host(base) {
            return false;
        }
        match (base.scheme(), url.scheme()) {
            (a, b) if a == b => url.port_or_known_default() == base.port_or_known_default(),
            ("http", "https") => url.port_or_known_default() == Some(443),
            _ => false,
        }
    }

    fn pacer(&self) -> MutexGuard<'_, Pacer> {
        self.pacer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // The credential goes to the base's origin only (ADR-0021#d34)
    fn request(&self, method: reqwest::Method, url: Url) -> reqwest::RequestBuilder {
        let same = self.same_origin(&url);
        let rb = self.client.request(method, url);
        if same {
            self.auth.apply(rb)
        } else {
            rb
        }
    }

    /// Sends the request that `build` makes, again when that is safe and may help. `context` names
    /// it in messages. `idempotent` says whether it may be repeated after it could have reached the
    /// server.
    ///
    /// # Errors
    ///
    /// [`ApiError::RateLimited`] or [`ApiError::Network`] when the attempts run out, and the error
    /// of [`ApiError::from_status`] for a failure status.
    pub async fn send_with_retry<F>(
        &self,
        context: &str,
        idempotent: bool,
        build: F,
    ) -> ApiResult<reqwest::Response>
    where
        F: Fn() -> reqwest::RequestBuilder,
    {
        self.send_waiting(context, idempotent, Wait::Request, build)
            .await
    }

    async fn send_waiting<F>(
        &self,
        context: &str,
        idempotent: bool,
        wait: Wait,
        build: F,
    ) -> ApiResult<reqwest::Response>
    where
        F: Fn() -> reqwest::RequestBuilder,
    {
        let _permit = self
            .sem
            .acquire()
            .await
            .expect("the request semaphore is never closed");
        let mut attempt = 0u32;
        let mut gateway_failed = false;
        loop {
            // Bound first, so that the lock is not held across the await (ADR-0021#d35)
            let pace = self.pacer().take();
            if let Some(wait) = pace {
                tokio::time::sleep(wait).await;
            }

            let started = Instant::now();
            let result = self.send_once(&wait, build()).await;
            match result {
                Ok(resp) => {
                    let status = resp.status();
                    debug!(
                        target: "confed::http",
                        %status, ms = millis(started.elapsed()), context, "response"
                    );
                    if status.is_success() {
                        self.pacer().on_success();
                        return Ok(resp);
                    }
                    let code = status.as_u16();
                    let retry_after = parse_retry_after(&resp);
                    if code == 429 {
                        let mut pacer = self.pacer();
                        pacer.on_rate_limit();
                        if let Some(pause) = retry_after {
                            pacer.hold(pause);
                        }
                    }
                    // A gateway may give up on work that Confluence does (ADR-0021#d36)
                    let from_gateway = matches!(code, 502..=504);
                    let retriable = code == 429 || (idempotent && from_gateway);
                    gateway_failed |= from_gateway;
                    if code == 404 && gateway_failed && context.starts_with("DELETE ") {
                        debug!(target: "confed::http", context, "already deleted by the earlier attempt");
                        return Ok(resp);
                    }
                    if !retriable || attempt + 1 >= self.policy.max_attempts {
                        return Err(refusal(resp, context, attempt + 1).await);
                    }
                    // The pacer holds every request for the pause of a 429 (ADR-0021#d31)
                    let delay = match (code, retry_after) {
                        (429, Some(_)) => Duration::ZERO,
                        (_, Some(pause)) => pause,
                        _ => self.policy.delay_for(attempt),
                    };
                    warn!(
                        target: "confed::http",
                        context, status = code, attempt = attempt + 1,
                        delay_ms = millis(retry_after.unwrap_or(delay)), "retrying"
                    );
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                }
                Err(Unanswered::Stalled(message)) => {
                    let message = format!("{context}: {message}");
                    if !idempotent || attempt + 1 >= self.policy.max_attempts {
                        return Err(ApiError::network(message));
                    }
                    let delay = self.policy.delay_for(attempt);
                    warn!(
                        target: "confed::http",
                        context, attempt = attempt + 1, error = %message,
                        delay_ms = millis(delay), "retrying after a stall"
                    );
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                }
                Err(Unanswered::Http(e)) => {
                    let retriable =
                        e.is_connect() || (idempotent && (e.is_timeout() || e.is_request()));
                    if !retriable || attempt + 1 >= self.policy.max_attempts {
                        return Err(ApiError::from(e));
                    }
                    let delay = self.policy.delay_for(attempt);
                    warn!(
                        target: "confed::http",
                        context, attempt = attempt + 1, error = %e,
                        delay_ms = millis(delay), "retrying after transport error"
                    );
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                }
            }
        }
    }

    async fn send_once(
        &self,
        wait: &Wait,
        rb: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, Unanswered> {
        match wait {
            Wait::Request => rb
                .timeout(self.timeouts.request)
                .send()
                .await
                .map_err(Unanswered::Http),
            Wait::Download => match tokio::time::timeout(self.timeouts.stall, rb.send()).await {
                Ok(result) => result.map_err(Unanswered::Http),
                Err(_) => Err(Unanswered::Stalled(format!(
                    "no answer after {}s",
                    self.timeouts.stall.as_secs()
                ))),
            },
            Wait::Upload(progress) => watch_upload(rb.send(), progress, &self.timeouts).await,
        }
    }

    /// Reads JSON.
    ///
    /// # Errors
    ///
    /// As [`Http`] says.
    pub async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> ApiResult<T> {
        let url = self.url(path)?;
        let ctx = format!("GET {path}");
        let resp = self
            .send_with_retry(&ctx, true, || {
                self.request(reqwest::Method::GET, url.clone()).query(query)
            })
            .await?;
        decode(resp, &ctx).await
    }

    /// Reads an answer as text.
    ///
    /// # Errors
    ///
    /// As [`Http`] says.
    pub async fn get_text(&self, path: &str, query: &[(&str, String)]) -> ApiResult<String> {
        let url = self.url(path)?;
        let ctx = format!("GET {path}");
        let resp = self
            .send_with_retry(&ctx, true, || {
                self.request(reqwest::Method::GET, url.clone()).query(query)
            })
            .await?;
        Ok(resp.text().await?)
    }

    /// Reads a page of the web UI rather than the REST API, once, with the session's `cookie` if
    /// there is one. Errors come back as pages too, so the caller judges the answer.
    ///
    /// # Errors
    ///
    /// [`ApiError::Url`] and [`ApiError::Network`]; a failure status is not an error here.
    pub async fn get_web(
        &self,
        path: &str,
        query: &[(&str, String)],
        cookie: Option<&str>,
    ) -> ApiResult<WebAnswer> {
        let url = self.url(path)?;
        self.send_web(|| {
            let rb = self.request(reqwest::Method::GET, url.clone()).query(query);
            match cookie {
                Some(cookie) => rb.header(reqwest::header::COOKIE, cookie),
                None => rb,
            }
        })
        .await
    }

    /// Posts JSON and reads JSON. Not repeated once it may have reached the server.
    ///
    /// # Errors
    ///
    /// As [`Http`] says.
    pub async fn post_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> ApiResult<T> {
        self.body_json(reqwest::Method::POST, path, body).await
    }

    /// Puts JSON and reads JSON. Not repeated once it may have reached the server.
    ///
    /// # Errors
    ///
    /// As [`Http`] says.
    pub async fn put_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> ApiResult<T> {
        self.body_json(reqwest::Method::PUT, path, body).await
    }

    /// [`Self::post_json`] for a body with a secret in it, such as a new user's password, which is
    /// never logged.
    ///
    /// # Errors
    ///
    /// As [`Http`] says.
    pub async fn post_json_sensitive<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> ApiResult<T> {
        self.send_json(reqwest::Method::POST, path, body, false)
            .await
    }

    /// Posts JSON once and returns whatever came back, for a write that must not be repeated and
    /// whose refusals the caller reads.
    ///
    /// # Errors
    ///
    /// [`ApiError::Url`] and [`ApiError::Network`]; a failure status is not an error here.
    pub async fn post_json_answer<B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> ApiResult<WebAnswer> {
        let url = self.url(path)?;
        let ctx = format!("POST {path}");
        let payload = serde_json::to_vec(body).map_err(|e| ApiError::Decode {
            context: ctx.clone(),
            source: e,
        })?;
        tracing::trace!(target: "confed::http", context = %ctx,
            body = %String::from_utf8_lossy(&payload), "request");
        self.send_web(|| {
            self.request(reqwest::Method::POST, url.clone())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(reqwest::header::ACCEPT, "application/json")
                .header("X-Atlassian-Token", "no-check")
                .body(payload.clone())
        })
        .await
    }

    /// Puts nothing, as some of Data Center's admin endpoints want.
    ///
    /// # Errors
    ///
    /// As [`Http`] says.
    pub async fn put_empty(&self, path: &str) -> ApiResult<()> {
        let url = self.url(path)?;
        let ctx = format!("PUT {path}");
        self.send_with_retry(&ctx, true, || {
            self.request(reqwest::Method::PUT, url.clone())
                .header("X-Atlassian-Token", "no-check")
        })
        .await?;
        Ok(())
    }

    async fn body_json<B: Serialize, T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &B,
    ) -> ApiResult<T> {
        self.send_json(method, path, body, true).await
    }

    async fn send_json<B: Serialize, T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &B,
        traced: bool,
    ) -> ApiResult<T> {
        let url = self.url(path)?;
        let ctx = format!("{method} {path}");
        // This copy of a body that may hold a password is wiped (ADR-0021#d29)
        let payload =
            zeroize::Zeroizing::new(serde_json::to_vec(body).map_err(|e| ApiError::Decode {
                context: ctx.clone(),
                source: e,
            })?);
        let shown = if traced {
            String::from_utf8_lossy(&payload).into_owned()
        } else {
            "<redacted>".to_string()
        };
        tracing::trace!(target: "confed::http", context = %ctx, body = %shown, "request");
        let resp = self
            .send_with_retry(&ctx, false, || {
                self.request(method.clone(), url.clone())
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    // Without it, plugin endpoints refuse a JSON write (SPEC-0003#s3)
                    .header("X-Atlassian-Token", "no-check")
                    .body(payload.to_vec())
            })
            .await?;
        decode(resp, &ctx).await
    }

    /// Posts a form as a browser does, once, for what Data Center does only in its web UI. `cookie`
    /// carries the session when the server wants its own XSRF token.
    ///
    /// # Errors
    ///
    /// [`ApiError::Url`] and [`ApiError::Network`]; a failure status is not an error here.
    pub async fn post_form(
        &self,
        path: &str,
        form: &[(&str, String)],
        cookie: Option<&str>,
    ) -> ApiResult<WebAnswer> {
        let url = self.url(path)?;
        let fields: Vec<String> = form
            .iter()
            .map(|(name, value)| match *name {
                "atl_token" => format!("{name}=<redacted>"),
                _ => format!("{name}={value}"),
            })
            .collect();
        debug!(target: "confed::http", path, form = %fields.join("&"), session = cookie.is_some(), "web form");
        self.send_web(|| {
            // Sent as the browser's XHR, which the action answers in JSON (SPEC-0003#s3)
            let rb = self
                .request(reqwest::Method::POST, url.clone())
                .header("X-Atlassian-Token", "no-check")
                .header("X-Requested-With", "XMLHttpRequest")
                .form(form);
            match cookie {
                Some(cookie) => rb.header(reqwest::header::COOKIE, cookie),
                None => rb,
            }
        })
        .await
    }

    async fn send_web<F>(&self, build: F) -> ApiResult<WebAnswer>
    where
        F: Fn() -> reqwest::RequestBuilder,
    {
        let _permit = self
            .sem
            .acquire()
            .await
            .expect("the request semaphore is never closed");
        let resp = build().timeout(self.timeouts.request).send().await?;
        let status = resp.status().as_u16();
        let final_url = resp.url().to_string();
        let cookies = resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|v| v.split(';').next())
            .map(|v| v.trim().to_string())
            .filter(|v| v.contains('='))
            .collect();
        debug!(target: "confed::http", status, final_url = %final_url, "web page");
        Ok(WebAnswer {
            status,
            final_url,
            cookies,
            body: resp.text().await?,
        })
    }

    /// Deletes something. Finding it gone after a gateway failure counts as done.
    ///
    /// # Errors
    ///
    /// As [`Http`] says.
    pub async fn delete(&self, path: &str) -> ApiResult<()> {
        let url = self.url(path)?;
        let ctx = format!("DELETE {path}");
        self.send_with_retry(&ctx, true, || {
            self.request(reqwest::Method::DELETE, url.clone())
        })
        .await?;
        Ok(())
    }

    /// Deletes something and reads what the server answers, such as a background task.
    ///
    /// # Errors
    ///
    /// As [`Http`] says.
    pub async fn delete_json<T: DeserializeOwned>(&self, path: &str) -> ApiResult<T> {
        let url = self.url(path)?;
        let ctx = format!("DELETE {path}");
        let resp = self
            .send_with_retry(&ctx, true, || {
                self.request(reqwest::Method::DELETE, url.clone())
            })
            .await?;
        decode(resp, &ctx).await
    }

    /// Downloads a file to `dest`, and returns its size in bytes. `dest` appears only once the file
    /// is whole. A link to another host is fetched without the credential.
    ///
    /// # Errors
    ///
    /// As [`Http`] says, and [`ApiError::Io`] when the file cannot be written.
    pub async fn download_to(&self, path_or_url: &str, dest: &Path) -> ApiResult<u64> {
        let url = if path_or_url.starts_with("http://") || path_or_url.starts_with("https://") {
            let url = Url::parse(path_or_url)?;
            if !self.same_origin(&url) {
                debug!(target: "confed::http", url = %url, "download from another host, sent without credentials");
            }
            url
        } else {
            self.url(path_or_url)?
        };
        let ctx = format!("GET {}", url.path());
        let resp = self
            .send_waiting(&ctx, true, Wait::Download, || {
                self.request(reqwest::Method::GET, url.clone())
            })
            .await?;

        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let tmp = partial_path(dest);
        let mut file = tokio::fs::File::create(&tmp).await?;
        let mut written = stream_to_file(resp, &mut file, self.timeouts.stall, &ctx).await;
        // On disk before it takes the attachment's name (ADR-0021#d37)
        if written.is_ok() {
            if let Err(e) = file.sync_all().await {
                written = Err(e.into());
            }
        }
        drop(file);

        let written = match written {
            Ok(written) => written,
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(e);
            }
        };
        if let Err(e) = tokio::fs::rename(&tmp, dest).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e.into());
        }
        sync_dir(dest.parent());
        Ok(written)
    }

    /// Uploads a file as the form field `field`, with the `extra` fields beside it, and reads JSON.
    /// Never repeated.
    ///
    /// # Errors
    ///
    /// As [`Http`] says, and [`ApiError::Io`] when the file cannot be read.
    pub async fn upload_multipart<T: DeserializeOwned>(
        &self,
        path: &str,
        file: &Path,
        field: &str,
        extra: &[(&str, String)],
    ) -> ApiResult<T> {
        let url = self.url(path)?;
        let ctx = format!("POST {path}");
        let len = tokio::fs::metadata(file).await?.len();
        let filename = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_string();
        let progress = Arc::new(UploadProgress::new(len));

        let resp = self
            .send_waiting(&ctx, false, Wait::Upload(progress.clone()), || {
                progress.restart();
                let part = || {
                    let body = file_body(file, progress.clone());
                    reqwest::multipart::Part::stream_with_length(body, len)
                        .file_name(filename.clone())
                };
                // Cloud refuses a new version of a file without a type (SPEC-0002#s5)
                let part = part()
                    .mime_str(media_type_for(&filename))
                    .unwrap_or_else(|_| part());
                let mut form = reqwest::multipart::Form::new().part(field.to_string(), part);
                for (k, v) in extra {
                    form = form.text(k.to_string(), v.clone());
                }
                self.request(reqwest::Method::POST, url.clone())
                    .header("X-Atlassian-Token", "no-check")
                    .multipart(form)
            })
            .await?;
        decode(resp, &ctx).await
    }
}

/// The media type to upload a file with, from its name. An unknown extension is
/// `application/octet-stream`.
#[must_use]
pub fn media_type_for(filename: &str) -> &'static str {
    let ext = filename
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "tif" | "tiff" => "image/tiff",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "xml" => "application/xml",
        "json" => "application/json",
        "yaml" | "yml" => "application/yaml",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "tar" => "application/x-tar",
        "7z" => "application/x-7z-compressed",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        _ => "application/octet-stream",
    }
}

fn check_cloud_address(given: &str, base: &Url) -> ApiResult<()> {
    let cloud = base.host_str().is_some_and(|h| {
        let h = h.to_ascii_lowercase();
        h.ends_with(".atlassian.net") || h.ends_with(".jira.com")
    });
    let http = base.scheme() == "http";
    let no_wiki = base.path() == "/";
    if !cloud || !(http || no_wiki) {
        return Ok(());
    }
    let mut fixed = base.clone();
    let _ = fixed.set_scheme("https");
    if no_wiki {
        fixed.set_path("/wiki");
    }
    // Both mistakes would show later, as errors that name no cause (SPEC-0002#s6)
    let why = match (http, no_wiki) {
        (true, false) => {
            "Confluence Cloud answers only over https, and an http address loses the \
             credential on the redirect"
        }
        (false, _) => "Confluence on a Cloud site is at /wiki",
        (true, true) => "Confluence on a Cloud site is at /wiki, over https",
    };
    Err(ApiError::Url(format!(
        "{given}: {why}; use {}",
        fixed.as_str().trim_end_matches('/')
    )))
}

fn origin_of(url: &Url) -> String {
    url.origin().ascii_serialization()
}

// Best effort; Windows cannot open a directory to sync it (SPEC-0005#s7)
fn sync_dir(dir: Option<&Path>) {
    #[cfg(unix)]
    if let Some(dir) = dir.filter(|d| !d.as_os_str().is_empty()) {
        if let Ok(handle) = std::fs::File::open(dir) {
            let _ = handle.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Where a download is kept until it is complete: beside its destination, under a hidden name.
#[must_use]
pub fn partial_path(dest: &Path) -> std::path::PathBuf {
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download");
    dest.with_file_name(format!(".{name}{PARTIAL_SUFFIX}"))
}

/// The suffix of confed's own unfinished downloads, which no scan may take for content.
pub const PARTIAL_SUFFIX: &str = ".confed-part";

async fn stream_to_file(
    resp: reqwest::Response,
    file: &mut tokio::fs::File,
    stall: Duration,
    context: &str,
) -> ApiResult<u64> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;

    let mut written = 0u64;
    let mut stream = resp.bytes_stream();
    loop {
        let next = tokio::time::timeout(stall, stream.next())
            .await
            .map_err(|_| {
                ApiError::network(format!(
                    "{context}: the download stopped: no data for {}s after {written} bytes",
                    stall.as_secs()
                ))
            })?;
        let Some(chunk) = next else { break };
        let chunk = chunk?;
        written += chunk.len() as u64;
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(written)
}

fn file_body(path: &Path, progress: Arc<UploadProgress>) -> reqwest::Body {
    use futures::StreamExt;

    match std::fs::File::open(path) {
        Ok(file) => {
            let stream = tokio_util::io::ReaderStream::new(tokio::fs::File::from_std(file)).map(
                move |chunk| {
                    if let Ok(bytes) = &chunk {
                        progress.advance(bytes.len());
                    }
                    chunk
                },
            );
            reqwest::Body::wrap_stream(stream)
        }
        Err(e) => {
            reqwest::Body::wrap_stream(futures::stream::once(async move { Err::<Vec<u8>, _>(e) }))
        }
    }
}

async fn watch_upload(
    send: impl std::future::Future<Output = reqwest::Result<reqwest::Response>>,
    progress: &UploadProgress,
    timeouts: &Timeouts,
) -> Result<reqwest::Response, Unanswered> {
    let tick = (timeouts.stall / 8).clamp(Duration::from_millis(10), Duration::from_secs(5));
    tokio::pin!(send);
    loop {
        tokio::select! {
            result = &mut send => return result.map_err(Unanswered::Http),
            () = tokio::time::sleep(tick) => {
                let idle = progress.idle();
                if progress.finished() {
                    if idle > timeouts.after_upload {
                        return Err(Unanswered::Stalled(format!(
                            "the upload was sent, but no answer came for {}s",
                            idle.as_secs()
                        )));
                    }
                } else if idle > timeouts.stall {
                    return Err(Unanswered::Stalled(format!(
                        "the upload stopped: nothing sent for {}s after {} of {} bytes",
                        idle.as_secs(),
                        progress.sent.load(Ordering::Relaxed),
                        progress.len
                    )));
                }
            }
        }
    }
}

async fn refusal(resp: reqwest::Response, context: &str, attempts: u32) -> ApiError {
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    debug!(target: "confed::http", context, status, body = %body, "error response");
    if status == 429 {
        return ApiError::RateLimited(format!(
            "{context}: still rate limited after {attempts} attempts"
        ));
    }
    ApiError::from_status(status, body, context)
}

async fn decode<T: DeserializeOwned>(resp: reqwest::Response, context: &str) -> ApiResult<T> {
    let html = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("text/html"));
    let text = resp.text().await?;
    if text.trim().is_empty() {
        // Some writes are answered with no body, which `()` accepts (SPEC-0003#s4)
        return serde_json::from_str("null").map_err(|e| ApiError::Decode {
            context: context.to_string(),
            source: e,
        });
    }
    serde_json::from_str(&text).map_err(|e| {
        if html || text.trim_start().starts_with('<') {
            ApiError::Auth(format!(
                "{context}: a web page came back instead of the API's answer — usually a \
                 sign-in page in front of Confluence, which this credential does not get past"
            ))
        } else {
            ApiError::Decode {
                context: context.to_string(),
                source: e,
            }
        }
    })
}

fn parse_retry_after(resp: &reqwest::Response) -> Option<Duration> {
    let value = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?;
    if let Ok(secs) = value.trim().parse::<u64>() {
        return Some(Duration::from_secs(secs.min(300)));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value.trim()).ok()?;
    let secs = u64::try_from(date.timestamp() - chrono::Utc::now().timestamp()).ok()?;
    (secs > 0).then(|| Duration::from_secs(secs.min(300)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_http_cloud_address_is_refused_with_the_https_one() {
        let auth = || Auth::Basic {
            user: "a@b.c".into(),
            secret: Secret::new("tok"),
        };
        let err = Http::new("http://example.atlassian.net/wiki", auth(), 1)
            .err()
            .unwrap();
        let said = err.to_string();
        assert!(
            said.contains("https://example.atlassian.net/wiki"),
            "{said}"
        );
        assert!(Http::new("https://example.atlassian.net/wiki", auth(), 1).is_ok());
        assert!(
            Http::new("http://wiki.corp", auth(), 1).is_ok(),
            "Data Center may use http"
        );
    }

    #[test]
    fn a_cloud_address_without_wiki_is_refused_with_the_right_one() {
        let auth = || Auth::Basic {
            user: "a@b.c".into(),
            secret: Secret::new("tok"),
        };
        for given in [
            "https://example.atlassian.net",
            "https://example.atlassian.net/",
        ] {
            let said = Http::new(given, auth(), 1).err().unwrap().to_string();
            assert!(
                said.contains("use https://example.atlassian.net/wiki"),
                "{said}"
            );
        }
        let said = Http::new("http://example.atlassian.net", auth(), 1)
            .err()
            .unwrap()
            .to_string();
        assert!(
            said.contains("use https://example.atlassian.net/wiki"),
            "both at once: {said}"
        );
        assert!(Http::new("https://example.atlassian.net/wiki/", auth(), 1).is_ok());
        assert!(
            Http::new("https://wiki.corp", auth(), 1).is_ok(),
            "Data Center may be at /"
        );
    }

    #[test]
    fn basic_auth_header_is_encoded_and_secret_stays_hidden() {
        let auth = Auth::Basic {
            user: "a@b.c".into(),
            secret: Secret::new("tok"),
        };
        assert!(format!("{auth:?}").contains("***"));
        assert!(!format!("{auth:?}").contains("tok"));
    }

    #[test]
    fn partial_downloads_are_named_so_no_scanner_takes_them_for_content() {
        let tmp = partial_path(Path::new("/space/.Page/Целевой образ схемы.webm"));
        assert_eq!(
            tmp,
            Path::new("/space/.Page/.Целевой образ схемы.webm.confed-part"),
            "hidden and suffixed, next to the file it will become"
        );

        let name = tmp.file_name().and_then(|n| n.to_str()).unwrap();
        assert!(name.starts_with('.'), "hidden, so a dotfile rule skips it");
        assert!(
            name.ends_with(PARTIAL_SUFFIX),
            "suffixed, so a suffix rule skips it"
        );

        assert_eq!(
            partial_path(Path::new("/space/.Page/notes")),
            Path::new("/space/.Page/.notes.confed-part")
        );
    }

    #[test]
    fn backoff_grows_and_caps() {
        let p = RetryPolicy {
            jitter: false,
            ..Default::default()
        };
        assert_eq!(p.delay_for(0), Duration::from_millis(250));
        assert_eq!(p.delay_for(1), Duration::from_millis(500));
        assert_eq!(p.delay_for(2), Duration::from_secs(1));
        assert_eq!(
            p.delay_for(20),
            Duration::from_secs(30),
            "capped at max_delay"
        );
    }

    #[test]
    fn jittered_backoff_stays_within_the_cap() {
        let p = RetryPolicy::default();
        for attempt in 0..8 {
            let d = p.delay_for(attempt);
            assert!(d <= p.max_delay);
        }
    }

    #[test]
    fn pacer_tightens_on_rate_limit_and_recovers() {
        let mut pacer = Pacer::new(Duration::from_millis(100));
        pacer.on_rate_limit();
        assert_eq!(pacer.min_interval, Duration::from_millis(200));
        pacer.on_success();
        assert!(pacer.min_interval < Duration::from_millis(200));
        assert!(pacer.min_interval >= Duration::from_millis(100));
    }

    #[tokio::test]
    async fn a_paced_client_spaces_its_requests() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        let http = Http::new(&server.uri(), Auth::None, 4)
            .unwrap()
            .with_pacing(Duration::from_millis(100));
        let started = Instant::now();
        let calls = (0..4).map(|_| http.get_json::<serde_json::Value>("x", &[]));
        futures::future::join_all(calls).await;
        assert!(
            started.elapsed() >= Duration::from_millis(300),
            "{:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn retry_after_delays_every_request_not_only_the_refused_one() {
        use wiremock::{
            matchers::{method, path},
            Mock, MockServer, ResponseTemplate,
        };
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/limited"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        let http = Http::new(&server.uri(), Auth::None, 4).unwrap();
        let started = Instant::now();
        let limited = http.get_json::<serde_json::Value>("limited", &[]);
        let other = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            http.get_json::<serde_json::Value>("other", &[])
                .await
                .unwrap();
            started.elapsed()
        };
        let (first, other_done) = tokio::join!(limited, other);
        first.unwrap();
        assert!(other_done >= Duration::from_millis(900), "{other_done:?}");
    }

    #[test]
    fn a_hold_delays_the_next_request_whatever_the_interval() {
        let mut pacer = Pacer::new(Duration::ZERO);
        pacer.hold(Duration::from_millis(500));
        let wait = pacer.take().expect("held back");
        assert!(wait > Duration::from_millis(400), "{wait:?}");
    }

    #[test]
    fn an_unpaced_client_slows_down_after_a_429_and_recovers() {
        let mut pacer = Pacer::new(Duration::ZERO);
        pacer.on_rate_limit();
        assert_eq!(pacer.min_interval, FIRST_RATE_LIMIT_GAP);
        pacer.on_rate_limit();
        assert_eq!(pacer.min_interval, FIRST_RATE_LIMIT_GAP * 2);
        for _ in 0..1000 {
            pacer.on_success();
        }
        assert_eq!(pacer.min_interval, Duration::ZERO, "back to the floor");
    }

    #[test]
    fn a_path_that_climbs_is_refused() {
        let http = Http::new("https://wiki.example.test/confluence", Auth::None, 4).unwrap();
        for bad in [
            "rest/api/content/1/../../admin",
            "rest/api/content/%2E%2E/x",
            "./rest",
            "a/./b",
        ] {
            assert!(matches!(http.url(bad), Err(ApiError::Url(_))), "{bad}");
        }
        assert!(
            http.url("rest/api/content/1001?expand=a..b").is_ok(),
            "dots in a query are fine"
        );
        assert!(http.url("download/attachments/1001/v1.2.png").is_ok());
    }

    #[test]
    fn a_backslash_or_a_control_character_cannot_climb_out_of_a_route() {
        let http = Http::new("https://wiki.example.test/confluence", Auth::None, 4).unwrap();
        for path in [
            "rest/api/content/1001\\..\\..\\..\\admin/users",
            "rest/api/content/.\t./.\t./x",
        ] {
            assert!(http.url(path).is_err(), "{path:?} was accepted");
        }
        assert!(http.url("rest/api/content/1001").is_ok());
    }

    #[test]
    fn url_join_keeps_base_path_segments() {
        let http = Http::new("https://wiki.example.com/confluence", Auth::None, 4).unwrap();
        assert_eq!(
            http.url("rest/api/space").unwrap().as_str(),
            "https://wiki.example.com/confluence/rest/api/space"
        );
        assert_eq!(
            http.url("/rest/api/space").unwrap().as_str(),
            "https://wiki.example.com/confluence/rest/api/space"
        );
    }
}
